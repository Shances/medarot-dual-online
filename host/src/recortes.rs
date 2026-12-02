//! Fase E da tela única: recomposição por recortes.
//!
//! Em vez do painel inteiro (320x240), regiões da tela de baixo (que o próprio jogo desenha, com o texto dele) são
//! levadas a lugares novos da tela de cima 16:9. Cada recorte guarda a origem em pixels da tela de baixo e o destino
//! como posição (fração do espaço livre, como o painel da fase A) e escala única: o destino mantém a proporção da
//! origem, então nunca estica. O clique dentro de um recorte vira o toque no ponto correspondente da origem; fora de
//! todos os recortes o mouse não toca. Tudo aqui é cálculo puro, testado sem janela.

use crate::painel::Retangulo;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recorte {
    /// região da tela de baixo, em pixels de 320x240
    pub origem: Retangulo,
    /// canto superior esquerdo do destino em fração do espaço livre da tela de cima (0 = esquerda/topo, 1 = direita/base)
    pub x: f32,
    pub y: f32,
    /// pixels de destino por pixel de origem, na unidade "altura da tela de cima / 240" (1 = o tamanho da tela do 3DS)
    pub escala: f32,
    pub opacidade: f32,
}

/// recorte já resolvido em pixels da janela (ou da imagem composta); é o que a apresentação e o toque usam
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Resolvido {
    pub origem: Retangulo,
    pub destino: Retangulo,
    pub opacidade: f32,
}

const fn r(x: f32, y: f32, largura: f32, altura: f32) -> Retangulo {
    Retangulo { x, y, largura, altura }
}

impl Recorte {
    /// destino em pixels dentro da tela de cima `topo` (margem de 2% da altura, como o painel)
    pub fn destino(&self, topo: Retangulo) -> Retangulo {
        let k = self.escala.clamp(0.2, 3.0) * topo.altura / 240.0;
        let (w, h) = ((self.origem.largura * k).round(), (self.origem.altura * k).round());
        let m = (topo.altura * 0.02).round();
        let livre_x = (topo.largura - w - 2.0 * m).max(0.0);
        let livre_y = (topo.altura - h - 2.0 * m).max(0.0);
        Retangulo {
            x: (topo.x + m + livre_x * self.x.clamp(0.0, 1.0)).round(),
            y: (topo.y + m + livre_y * self.y.clamp(0.0, 1.0)).round(),
            largura: w,
            altura: h,
        }
    }

    /// modo de edição: move o recorte para que o canto superior esquerdo do destino fique em (x, y), preso à tela de cima
    pub fn arrastar_para(&mut self, topo: Retangulo, x: f32, y: f32) {
        let d = self.destino(topo);
        let m = (topo.altura * 0.02).round();
        let livre_x = (topo.largura - d.largura - 2.0 * m).max(1.0);
        let livre_y = (topo.altura - d.altura - 2.0 * m).max(1.0);
        self.x = ((x - topo.x - m) / livre_x).clamp(0.0, 1.0);
        self.y = ((y - topo.y - m) / livre_y).clamp(0.0, 1.0);
    }

    /// modo de edição: redimensiona arrastando uma alça de canto; `ancora` é o canto oposto (fixo, em px da janela).
    /// A escala vem da dimensão maior da origem (mais precisa); a proporção da origem nunca muda.
    pub fn redimensionar_por_alca(&mut self, topo: Retangulo, ancora: (f32, f32), alca: (bool, bool), cursor: (f32, f32)) {
        let k = topo.altura / 240.0;
        let (w_c, h_c) = ((cursor.0 - ancora.0).abs(), (cursor.1 - ancora.1).abs());
        let escala = if self.origem.largura >= self.origem.altura { w_c / (self.origem.largura * k) } else { h_c / (self.origem.altura * k) };
        self.escala = escala.clamp(0.2, 3.0);
        let d = self.destino(topo);
        let x = if alca.0 { ancora.0 } else { ancora.0 - d.largura };
        let y = if alca.1 { ancora.1 } else { ancora.1 - d.altura };
        self.arrastar_para(topo, x, y);
    }

    pub fn resolver(&self, topo: Retangulo, fator: f32) -> Resolvido {
        Resolvido { origem: self.origem, destino: self.destino(topo), opacidade: self.opacidade * fator.clamp(0.0, 1.0) }
    }

    /// linha do arquivo de layout: `recorte = "ox oy ow oh x y escala opacidade"`
    pub fn para_texto(&self) -> String {
        let o = self.origem;
        format!("recorte = \"{} {} {} {} {:.4} {:.4} {:.3} {:.2}\"", o.x, o.y, o.largura, o.altura, self.x, self.y, self.escala, self.opacidade)
    }

    pub fn de_texto(v: &str) -> Option<Recorte> {
        let n: Vec<f32> = v.split_whitespace().map(|p| p.parse::<f32>()).collect::<Result<_, _>>().ok()?;
        if n.len() != 8 {
            return None;
        }
        let (ox, oy) = (n[0].clamp(0.0, 319.0).round(), n[1].clamp(0.0, 239.0).round());
        let (ow, oh) = (n[2].round().clamp(1.0, 320.0 - ox), n[3].round().clamp(1.0, 240.0 - oy));
        Some(Recorte {
            origem: r(ox, oy, ow, oh),
            x: n[4].clamp(0.0, 1.0),
            y: n[5].clamp(0.0, 1.0),
            escala: n[6].clamp(0.2, 3.0),
            opacidade: n[7].clamp(0.3, 1.0),
        })
    }
}

/// regra padrão de recortes por cena (vazio = a cena usa o painel inteiro das fases A/B)
pub fn regra_padrao(cena: crate::cenas::Cena) -> Vec<Recorte> {
    use crate::cenas::Cena;
    let rc = |ox, oy, ow, oh, x, y, escala, opacidade| Recorte { origem: r(ox, oy, ow, oh), x, y, escala, opacidade };
    match cena {
        // oficina em 3 colunas (medidas em "Recortes da UI - Oficina e menus", 16:9 3x): coluna esquerda com abas e lista
        // na mesma escala, logo abaixo do L e acima da espada do robô; barra de botões embaixo, abaixo dos pés.
        // O robô (centro, x 260..520 de 1280) e a ficha (direita, x 692..1270, desenhada pelo jogo) ficam livres.
        Cena::Oficina => vec![
            rc(0.0, 0.0, 320.0, 36.0, 0.0, 0.1599, 0.27, 0.95),   // abas (cabeça, braços, pernas...) e títulos das colunas
            rc(0.0, 36.0, 320.0, 172.0, 0.0, 0.2495, 0.27, 0.95), // lista de peças e barra de rolagem
            rc(0.0, 208.0, 320.0, 32.0, 0.0, 1.0, 0.37, 0.95),    // botões B/Y/X/A
        ],
        // menu e lobby: os vários estados da mesma cena (arquivos, ストーリー, 通信対戦, sala PLAYER 1/2) têm o conteúdo em
        // y 0..205 e os botões B/Y/A em y 207..240; viram dois blocos centrais: conteúdo largo e a barra de botões embaixo
        Cena::Menu | Cena::Lobby => vec![
            rc(0.0, 0.0, 320.0, 205.0, 0.5, 0.6104, 0.72, 0.96), // conteúdo (lista de arquivos / opções da sala)
            rc(0.0, 207.0, 320.0, 33.0, 0.5, 1.0, 0.9, 0.96),    // barra de botões
        ],
        // fase F: na sala (0x3C16BC) a faixa y 207..240 é vazia (menu フィールドセレクト/セッティング/...) ou é a última linha
        // de campos (フィールドセレクト aberta, medido em 01/12/2026). Um bloco só, com a tela de baixo inteira na mesma escala,
        // serve aos dois subestados sem barra vazia nem linha cortada em escala diferente.
        Cena::Sala => vec![rc(0.0, 0.0, 320.0, 240.0, 0.5, 0.75, 0.72, 0.96)],
        _ => Vec::new(),
    }
}

/// converte o ponto da janela em toque: o recorte de cima (último desenhado) que contém o ponto decide;
/// fora de todos não toca
pub fn toque(recortes: &[Resolvido], px: f32, py: f32) -> Option<(u16, u16)> {
    let c = recortes.iter().rev().find(|c| c.opacidade > 0.02 && c.destino.contem(px, py))?;
    let (d, o) = (c.destino, c.origem);
    let u = ((px - d.x) / d.largura * o.largura).floor().clamp(0.0, o.largura - 1.0);
    let v = ((py - d.y) / d.altura * o.altura).floor().clamp(0.0, o.altura - 1.0);
    Some((((o.x + u) as u16).min(319), ((o.y + v) as u16).min(239)))
}

/// compõe os recortes sobre a imagem da tela de cima (captura interna): vizinho mais próximo, moldura clara de 2 px,
/// mistura pela opacidade (o mesmo que a janela desenha)
pub fn compor(img: &mut [u8], tw: u32, th: u32, baixo: &[u8], bw: u32, bh: u32, recortes: &[Resolvido]) {
    if bw == 0 || bh == 0 {
        return;
    }
    // a tela de baixo pode vir em escala (3x = 960x720): a origem em 320x240 é convertida
    let (kx, ky) = (bw as f32 / 320.0, bh as f32 / 240.0);
    for c in recortes.iter().filter(|c| c.opacidade > 0.02) {
        let d = c.destino;
        let (x0, y0, w, h) = (d.x as i64, d.y as i64, d.largura as i64, d.altura as i64);
        if w <= 0 || h <= 0 {
            continue;
        }
        let a = c.opacidade.clamp(0.0, 1.0);
        let borda = 2i64;
        for y in (y0 - borda)..(y0 + h + borda) {
            for x in (x0 - borda)..(x0 + w + borda) {
                if x < 0 || y < 0 || x >= tw as i64 || y >= th as i64 {
                    continue;
                }
                let i = ((y as u32 * tw + x as u32) * 4) as usize;
                let dentro = x >= x0 && y >= y0 && x < x0 + w && y < y0 + h;
                let cor = if dentro {
                    let ox = c.origem.x + (x - x0) as f32 * c.origem.largura / w as f32;
                    let oy = c.origem.y + (y - y0) as f32 * c.origem.altura / h as f32;
                    let sx = ((ox * kx) as u32).min(bw - 1);
                    let sy = ((oy * ky) as u32).min(bh - 1);
                    let s = ((sy * bw + sx) * 4) as usize;
                    [baixo[s], baixo[s + 1], baixo[s + 2]]
                } else {
                    [230, 230, 230]
                };
                for k in 0..3 {
                    img[i + k] = (cor[k] as f32 * a + img[i + k] as f32 * (1.0 - a)).round() as u8;
                }
                img[i + 3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cenas::Cena;

    const TOPO: Retangulo = Retangulo { x: 0.0, y: 0.0, largura: 1280.0, altura: 720.0 };

    fn um(origem: Retangulo, x: f32, y: f32, escala: f32) -> Resolvido {
        Recorte { origem, x, y, escala, opacidade: 1.0 }.resolver(TOPO, 1.0)
    }

    #[test]
    fn destino_mantem_a_proporcao_e_ancora() {
        // escala 1 em 720 de altura = 3 px por px de origem
        let c = um(r(10.0, 20.0, 100.0, 50.0), 0.0, 0.0, 1.0);
        assert_eq!(c.destino, r(14.0, 14.0, 300.0, 150.0));
        let c = um(r(10.0, 20.0, 100.0, 50.0), 1.0, 1.0, 0.5);
        assert_eq!((c.destino.largura, c.destino.altura), (150.0, 75.0));
        assert_eq!((c.destino.x + c.destino.largura + 14.0, c.destino.y + c.destino.altura + 14.0), (1280.0, 720.0));
        // proporção da origem preservada em qualquer escala (nunca estica)
        for e in [0.3, 0.62, 0.95, 1.4] {
            let d = um(r(0.0, 30.0, 320.0, 172.0), 0.0, 0.5, e).destino;
            assert!((d.largura / d.altura - 320.0 / 172.0).abs() < 0.02, "escala {e}");
        }
    }

    #[test]
    fn toque_inverte_a_regiao_com_bordas_e_escala() {
        let c = um(r(100.0, 40.0, 80.0, 60.0), 0.5, 0.5, 1.0); // 240x180 px
        let d = c.destino;
        let rs = [c];
        assert_eq!(toque(&rs, d.x, d.y), Some((100, 40)));
        assert_eq!(toque(&rs, d.x + d.largura - 0.01, d.y + d.altura - 0.01), Some((179, 99)));
        assert_eq!(toque(&rs, d.x + d.largura / 2.0, d.y + d.altura / 2.0), Some((140, 70)));
        // 3 px de destino = 1 px de origem
        assert_eq!(toque(&rs, d.x + 2.9, d.y + 3.0), Some((100, 41)));
        // fora (logo à esquerda, logo abaixo) não toca
        assert_eq!(toque(&rs, d.x - 0.5, d.y + 10.0), None);
        assert_eq!(toque(&rs, d.x + 10.0, d.y + d.altura), None);
        // outra escala: 0,5 → 1,5 px por px
        let c2 = um(r(0.0, 0.0, 320.0, 240.0), 0.0, 0.0, 0.5);
        assert_eq!(toque(&[c2], c2.destino.x + 3.0, c2.destino.y + 1.6), Some((2, 1)));
        // recorte invisível não toca
        let mut c3 = c;
        c3.opacidade = 0.0;
        assert_eq!(toque(&[c3], d.x + 5.0, d.y + 5.0), None);
    }

    #[test]
    fn toque_no_recorte_de_cima_quando_sobrepoe() {
        let a = um(r(0.0, 0.0, 100.0, 100.0), 0.0, 0.0, 1.0);
        let b = um(r(200.0, 200.0, 20.0, 20.0), 0.0, 0.0, 1.0);
        assert_eq!(toque(&[a, b], a.destino.x + 1.0, a.destino.y + 1.0), Some((200, 200)));
        assert_eq!(toque(&[b, a], a.destino.x + 1.0, a.destino.y + 1.0), Some((0, 0)));
    }

    #[test]
    fn oficina_toca_cada_regiao_na_origem_certa() {
        let rs: Vec<Resolvido> = regra_padrao(Cena::Oficina).iter().map(|c| c.resolver(TOPO, 1.0)).collect();
        for c in &rs {
            let d = c.destino;
            let t = toque(&rs, d.x + d.largura / 2.0, d.y + d.altura / 2.0).unwrap();
            assert!(c.origem.contem(t.0 as f32, t.1 as f32), "{t:?} fora de {:?}", c.origem);
            // medidas da captura 16:9 3x (q4600): ficha x 692..1270; corpo do robô x 280..520, y 150..655
            assert!(d.x + d.largura <= 690.0, "invade a ficha: {d:?}");
            let cobre_robo = d.x + d.largura > 280.0 && d.x < 520.0 && d.y + d.altura > 150.0 && d.y < 655.0;
            assert!(!cobre_robo, "cobre o robô: {d:?}");
        }
        // o centro da tela (robô) e a ficha não tocam
        assert_eq!(toque(&rs, 640.0, 360.0), None);
        assert_eq!(toque(&rs, 900.0, 300.0), None);
        // sem sobreposição entre os recortes da oficina
        for i in 0..rs.len() {
            for j in i + 1..rs.len() {
                let (p, q) = (rs[i].destino, rs[j].destino);
                assert!(p.y + p.altura <= q.y || q.y + q.altura <= p.y || p.x + p.largura <= q.x || q.x + q.largura <= p.x);
            }
        }
    }

    #[test]
    fn sala_um_bloco_inteiro_sem_barra_separada() {
        let v = regra_padrao(crate::cenas::Cena::Sala);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].origem.y, v[0].origem.altura), (0.0, 240.0));
        // o menu e a lobby de antes continuam com a barra separada
        assert_eq!(regra_padrao(crate::cenas::Cena::Lobby).len(), 2);
        // o bloco cabe na tela de cima 16:9 e mantém a proporção 4:3 da origem
        let topo = Retangulo { x: 0.0, y: 0.0, largura: 426.67, altura: 240.0 };
        let d = v[0].destino(topo);
        assert!(d.y >= 0.0 && d.y + d.altura <= 240.01 && d.x >= 0.0 && d.x + d.largura <= 426.68, "{d:?}");
        assert!((d.largura / d.altura - 320.0 / 240.0).abs() < 0.01);
    }

    #[test]
    fn texto_ida_e_volta() {
        for c in regra_padrao(Cena::Oficina) {
            let t = c.para_texto();
            let v = t.split_once('=').unwrap().1.trim().trim_matches('"');
            let d = Recorte::de_texto(v).unwrap();
            assert_eq!(d.para_texto(), t);
        }
        assert_eq!(Recorte::de_texto("1 2 3"), None);
        assert_eq!(Recorte::de_texto("a b c d e f g h"), None);
        // origem presa dentro de 320x240
        assert_eq!(Recorte::de_texto("300 230 100 100 0 0 1 1").unwrap().origem, r(300.0, 230.0, 20.0, 10.0));
    }

    #[test]
    fn compor_copia_a_regiao_e_respeita_a_escala_da_fonte() {
        // fonte 3x (960x720): metade esquerda 10, direita 200
        let (bw, bh) = (960u32, 720u32);
        let mut baixo = vec![0u8; (bw * bh * 4) as usize];
        for y in 0..bh {
            for x in 0..bw {
                let i = ((y * bw + x) * 4) as usize;
                baixo[i] = if x < 480 { 10 } else { 200 };
            }
        }
        let (tw, th) = (128u32, 72u32);
        let mut img = vec![0u8; (tw * th * 4) as usize];
        let topo = r(0.0, 0.0, tw as f32, th as f32);
        let c = Recorte { origem: r(160.0, 0.0, 160.0, 240.0), x: 0.0, y: 0.0, escala: 0.5, opacidade: 1.0 }.resolver(topo, 1.0);
        compor(&mut img, tw, th, &baixo, bw, bh, &[c]);
        let d = c.destino;
        let px = |x: f32, y: f32| img[(((y as u32) * tw + x as u32) * 4) as usize];
        assert_eq!(px(d.x + 1.0, d.y + 1.0), 200); // só a metade direita foi copiada
        assert_eq!(px(d.x - 1.0, d.y + 1.0), 230); // moldura
        assert_eq!(px(tw as f32 - 1.0, th as f32 - 1.0), 0); // fora intacto
    }
}

/// modo de edição: qual recorte (índice em `recortes`) e alça estão sob o cursor.
/// Alça de canto (a mais próxima, dentro de `tol` e de 40% do menor lado); senão o recorte de cima que contém o ponto.
pub fn alvo_de_edicao(recortes: &[Resolvido], px: f32, py: f32, tol: f32) -> Option<(usize, Option<(bool, bool)>)> {
    let mut melhor: Option<(usize, (bool, bool), f32)> = None;
    for (i, c) in recortes.iter().enumerate().rev() {
        let d = c.destino;
        let lim = tol.min(0.4 * d.largura.min(d.altura));
        for dir in [false, true] {
            for baixo in [false, true] {
                let cx = if dir { d.x + d.largura } else { d.x };
                let cy = if baixo { d.y + d.altura } else { d.y };
                let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                if dist <= lim && melhor.map_or(true, |(_, _, m)| dist < m) {
                    melhor = Some((i, (dir, baixo), dist));
                }
            }
        }
    }
    if let Some((i, a, _)) = melhor {
        return Some((i, Some(a)));
    }
    recortes.iter().enumerate().rev().find(|(_, c)| c.destino.contem(px, py)).map(|(i, _)| (i, None))
}

#[cfg(test)]
mod testes_edicao {
    use super::*;
    const TOPO: Retangulo = Retangulo { x: 0.0, y: 0.0, largura: 1280.0, altura: 720.0 };

    #[test]
    fn arrastar_recorte_e_ida_e_volta() {
        let mut c = Recorte { origem: r(0.0, 36.0, 320.0, 172.0), x: 0.0, y: 0.25, escala: 0.27, opacidade: 0.95 };
        let d0 = c.destino(TOPO);
        c.arrastar_para(TOPO, 500.0, 200.0);
        let d1 = c.destino(TOPO);
        assert!((d1.x - 500.0).abs() <= 1.5 && (d1.y - 200.0).abs() <= 1.5, "{d0:?} -> {d1:?}");
        assert_eq!((d1.largura, d1.altura), (d0.largura, d0.altura));
    }

    #[test]
    fn redimensionar_recorte_mantem_canto_e_proporcao() {
        let mut c = Recorte { origem: r(0.0, 0.0, 320.0, 36.0), x: 0.3, y: 0.3, escala: 0.27, opacidade: 0.95 };
        let d0 = c.destino(TOPO);
        let ancora = (d0.x, d0.y);
        c.redimensionar_por_alca(TOPO, ancora, (true, true), (d0.x + d0.largura * 1.5, d0.y + 100.0));
        let d1 = c.destino(TOPO);
        assert!((d1.x - d0.x).abs() <= 1.5 && (d1.y - d0.y).abs() <= 1.5);
        assert!(d1.largura > d0.largura);
        assert!((d1.largura / d1.altura - 320.0 / 36.0).abs() < 0.2);
    }

    #[test]
    fn alvo_prefere_a_alca_depois_o_corpo() {
        let rs = [
            Resolvido { origem: r(0.0, 0.0, 320.0, 36.0), destino: r(10.0, 10.0, 200.0, 40.0), opacidade: 1.0 },
            Resolvido { origem: r(0.0, 36.0, 320.0, 172.0), destino: r(10.0, 50.0, 200.0, 100.0), opacidade: 1.0 },
        ];
        // canto inferior-direito do 1º (210,50) e superior-direito do 2º (210,50): empate, vence o de cima (índice maior)
        assert_eq!(alvo_de_edicao(&rs, 209.0, 51.0, 28.0).map(|a| a.0), Some(1));
        assert_eq!(alvo_de_edicao(&rs, 100.0, 120.0, 28.0), Some((1, None)));
        assert_eq!(alvo_de_edicao(&rs, 900.0, 900.0, 28.0), None);
    }
}
