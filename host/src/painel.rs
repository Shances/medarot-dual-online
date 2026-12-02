//! Fase A da tela única: a tela de baixo como painel flutuante sobre a tela de cima.
//! Tudo aqui é cálculo puro (posição, toque, arquivo de layout), para ser testado sem janela.

use std::path::PathBuf;

/// retângulo em pixels da janela (ou da imagem composta), a partir do canto superior esquerdo
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Retangulo {
    pub x: f32,
    pub y: f32,
    pub largura: f32,
    pub altura: f32,
}

impl Retangulo {
    pub fn contem(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.largura && py < self.y + self.altura
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Canto {
    InferiorDireito,
    InferiorEsquerdo,
    SuperiorEsquerdo,
    SuperiorDireito,
}

impl Canto {
    pub fn proximo(self) -> Canto {
        match self {
            Canto::InferiorDireito => Canto::InferiorEsquerdo,
            Canto::InferiorEsquerdo => Canto::SuperiorEsquerdo,
            Canto::SuperiorEsquerdo => Canto::SuperiorDireito,
            Canto::SuperiorDireito => Canto::InferiorDireito,
        }
    }
    fn nome(self) -> &'static str {
        match self {
            Canto::InferiorDireito => "inferior-direito",
            Canto::InferiorEsquerdo => "inferior-esquerdo",
            Canto::SuperiorEsquerdo => "superior-esquerdo",
            Canto::SuperiorDireito => "superior-direito",
        }
    }
    fn de_nome(nome: &str) -> Option<Canto> {
        [Canto::InferiorDireito, Canto::InferiorEsquerdo, Canto::SuperiorEsquerdo, Canto::SuperiorDireito]
            .into_iter()
            .find(|c| c.nome() == nome)
    }
}

pub const ESCALA_MIN: f32 = 0.2;
pub const ESCALA_MAX: f32 = 1.0;

/// estado do painel; é o que fica salvo no arquivo de layout
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Painel {
    pub visivel: bool,
    pub canto: Canto,
    /// altura do painel em fração da altura da tela de cima (0,2 a 1,0)
    pub escala: f32,
    /// opacidade do painel (0,3 a 1,0)
    pub opacidade: f32,
    /// posição livre depois de arrastar: canto superior esquerdo em fração do espaço livre (0..1); None = no canto
    pub posicao: Option<(f32, f32)>,
    /// fase B: quanto escurecer a tela de cima atrás do painel (0 = nada, 0,6 = máximo); usado no modal do menu
    pub escurecer: f32,
}

impl Default for Painel {
    fn default() -> Self {
        Painel { visivel: true, canto: Canto::InferiorDireito, escala: 0.6, opacidade: 0.92, posicao: None, escurecer: 0.0 }
    }
}

impl Painel {
    /// onde o painel fica dentro da imagem da tela de cima (`topo`), mantendo 4:3 (320x240)
    pub fn retangulo(&self, topo: Retangulo) -> Retangulo {
        let altura = (topo.altura * self.escala.clamp(ESCALA_MIN, ESCALA_MAX)).min(topo.largura * 0.75);
        let largura = altura * 4.0 / 3.0;
        let margem = (topo.altura * 0.02).round();
        let livre_x = (topo.largura - largura - 2.0 * margem).max(0.0);
        let livre_y = (topo.altura - altura - 2.0 * margem).max(0.0);
        let (fx, fy) = self.posicao.unwrap_or(match self.canto {
            Canto::InferiorDireito => (1.0, 1.0),
            Canto::InferiorEsquerdo => (0.0, 1.0),
            Canto::SuperiorEsquerdo => (0.0, 0.0),
            Canto::SuperiorDireito => (1.0, 0.0),
        });
        Retangulo {
            x: (topo.x + margem + livre_x * fx.clamp(0.0, 1.0)).round(),
            y: (topo.y + margem + livre_y * fy.clamp(0.0, 1.0)).round(),
            largura: largura.round(),
            altura: altura.round(),
        }
    }

    /// move o painel para que o seu canto superior esquerdo fique em (x, y), preso dentro da tela de cima
    pub fn arrastar_para(&mut self, topo: Retangulo, x: f32, y: f32) {
        let r = self.retangulo(topo);
        let margem = (topo.altura * 0.02).round();
        let livre_x = (topo.largura - r.largura - 2.0 * margem).max(1.0);
        let livre_y = (topo.altura - r.altura - 2.0 * margem).max(1.0);
        let fx = ((x - topo.x - margem) / livre_x).clamp(0.0, 1.0);
        let fy = ((y - topo.y - margem) / livre_y).clamp(0.0, 1.0);
        self.posicao = Some((fx, fy));
    }

    pub fn trocar_canto(&mut self) {
        self.canto = self.canto.proximo();
        self.posicao = None;
    }

    pub fn redimensionar(&mut self, passo: f32) {
        self.escala = ((self.escala + passo) * 100.0).round() / 100.0;
        self.escala = self.escala.clamp(ESCALA_MIN, ESCALA_MAX);
    }

    /// texto do arquivo de layout (chave = valor, legível como TOML)
    pub fn para_texto(&self) -> String {
        let mut s = String::from("# layout da tela única do Medarot (gravado pelo host; pode editar)\n");
        s += &format!("visivel = {}\n", self.visivel);
        s += &format!("canto = \"{}\"\n", self.canto.nome());
        s += &format!("escala = {:.2}\n", self.escala);
        s += &format!("opacidade = {:.2}\n", self.opacidade);
        if let Some((x, y)) = self.posicao {
            s += &format!("posicao_x = {x:.4}\nposicao_y = {y:.4}\n");
        }
        if self.escurecer > 0.0 {
            s += &format!("escurecer = {:.2}\n", self.escurecer);
        }
        s
    }

    /// lê o arquivo de layout; chave ausente ou inválida fica no padrão
    pub fn de_texto(texto: &str) -> Painel {
        Painel::de_texto_sobre(texto, Painel::default())
    }

    /// lê as chaves do texto por cima de um painel de partida (as ausentes ficam como estão)
    pub fn de_texto_sobre(texto: &str, base: Painel) -> Painel {
        let mut p = base;
        let (mut px, mut py) = (None, None);
        // canto gravado sem posição = painel no canto (a posição livre da regra de partida deixa de valer)
        let mut viu_canto = false;
        for linha in texto.lines() {
            let linha = linha.trim();
            if linha.starts_with('#') {
                continue;
            }
            let Some((k, v)) = linha.split_once('=') else { continue };
            let v = v.trim().trim_matches('"');
            match k.trim() {
                "visivel" => p.visivel = v != "false",
                "canto" => {
                    p.canto = Canto::de_nome(v).unwrap_or(p.canto);
                    viu_canto = true;
                }
                "escala" => p.escala = v.parse::<f32>().map(|e| e.clamp(ESCALA_MIN, ESCALA_MAX)).unwrap_or(p.escala),
                "opacidade" => p.opacidade = v.parse::<f32>().map(|o| o.clamp(0.3, 1.0)).unwrap_or(p.opacidade),
                "posicao_x" => px = v.parse::<f32>().ok().map(|f| f.clamp(0.0, 1.0)),
                "posicao_y" => py = v.parse::<f32>().ok().map(|f| f.clamp(0.0, 1.0)),
                "escurecer" => p.escurecer = v.parse::<f32>().map(|e| e.clamp(0.0, 0.6)).unwrap_or(p.escurecer),
                _ => {}
            }
        }
        if let (Some(x), Some(y)) = (px, py) {
            p.posicao = Some((x, y));
        } else if viu_canto {
            p.posicao = None;
        }
        p
    }

    /// arquivo padrão: $MEDAROT_LAYOUT ou ~/.config/medarot-port/layout.toml
    pub fn caminho_padrao() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("MEDAROT_LAYOUT") {
            return Some(PathBuf::from(p));
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))?;
        Some(base.join("medarot-port").join("layout.toml"))
    }

    pub fn carregar() -> Painel {
        Self::caminho_padrao()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Painel::de_texto(&t))
            .unwrap_or_default()
    }

    /// grava só se o conteúdo mudou (idempotente)
    pub fn salvar(&self) {
        let Some(caminho) = Self::caminho_padrao() else { return };
        let texto = self.para_texto();
        if std::fs::read_to_string(&caminho).ok().as_deref() == Some(texto.as_str()) {
            return;
        }
        if let Some(dir) = caminho.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&caminho, texto);
    }
}

/// fase B: o painel já resolvido, em frações da tela de cima (independe do tamanho da janela); é o que se interpola
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quadro {
    pub x: f32,
    pub y: f32,
    pub largura: f32,
    pub altura: f32,
    /// 0 = oculto
    pub opacidade: f32,
    pub escurecer: f32,
}

impl Painel {
    pub fn quadro(&self, topo: Retangulo) -> Quadro {
        let r = self.retangulo(topo);
        let (op, esc) = if self.visivel { (self.opacidade, self.escurecer) } else { (0.0, 0.0) };
        Quadro {
            x: (r.x - topo.x) / topo.largura,
            y: (r.y - topo.y) / topo.altura,
            largura: r.largura / topo.largura,
            altura: r.altura / topo.altura,
            opacidade: op,
            escurecer: esc,
        }
    }
}

impl Quadro {
    pub fn visivel(&self) -> bool {
        self.opacidade > 0.02
    }

    /// retângulo em pixels dentro da tela de cima `topo`
    pub fn em(&self, topo: Retangulo) -> Retangulo {
        Retangulo {
            x: (topo.x + self.x * topo.largura).round(),
            y: (topo.y + self.y * topo.altura).round(),
            largura: (self.largura * topo.largura).round(),
            altura: (self.altura * topo.altura).round(),
        }
    }

    /// mistura de `a` para `b` (t de 0 a 1); quem está oculto não tem lugar, então só a opacidade muda
    pub fn misturar(a: Quadro, b: Quadro, t: f32) -> Quadro {
        let t = t.clamp(0.0, 1.0);
        let l = |x: f32, y: f32| x + (y - x) * t;
        let (ra, rb) = match (a.visivel(), b.visivel()) {
            (false, true) => (b, b),
            (true, false) => (a, a),
            _ => (a, b),
        };
        Quadro {
            x: l(ra.x, rb.x),
            y: l(ra.y, rb.y),
            largura: l(ra.largura, rb.largura),
            altura: l(ra.altura, rb.altura),
            opacidade: l(a.opacidade, b.opacidade),
            escurecer: l(a.escurecer, b.escurecer),
        }
    }
}

/// modo de edição: alça de canto sob o cursor. `(direita, baixo)`: o canto é o inferior-direito = (true, true).
/// `tol` é a distância máxima (px) do canto; o canto mais próximo dentro do painel (ou da tolerância) vence.
pub fn alca_em(r: Retangulo, px: f32, py: f32, tol: f32) -> Option<(bool, bool)> {
    let mut melhor: Option<((bool, bool), f32)> = None;
    for dir in [false, true] {
        for baixo in [false, true] {
            let cx = if dir { r.x + r.largura } else { r.x };
            let cy = if baixo { r.y + r.altura } else { r.y };
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            if d <= tol && melhor.map_or(true, |(_, m)| d < m) {
                melhor = Some(((dir, baixo), d));
            }
        }
    }
    melhor.map(|(a, _)| a)
}

impl Painel {
    /// modo de edição: redimensiona arrastando uma alça. `ancora` é o canto oposto (fixo, em px da janela);
    /// a altura nova vem da média entre a altura e a largura (3/4) pedidas pelo cursor. Mantém 4:3 e o canto fixo.
    pub fn redimensionar_por_alca(&mut self, topo: Retangulo, ancora: (f32, f32), alca: (bool, bool), cursor: (f32, f32)) {
        let (dir, baixo) = alca;
        let w = (cursor.0 - ancora.0).abs();
        let h = (cursor.1 - ancora.1).abs();
        let altura = ((h + w * 0.75) / 2.0).max(1.0);
        self.escala = (altura / topo.altura).clamp(ESCALA_MIN, ESCALA_MAX);
        let novo = self.retangulo(topo);
        let x = if dir { ancora.0 } else { ancora.0 - novo.largura };
        let y = if baixo { ancora.1 } else { ancora.1 - novo.altura };
        self.arrastar_para(topo, x, y);
    }
}

/// converte o ponto da janela em toque da tela de baixo (320x240); fora do painel não toca
pub fn toque(painel: Retangulo, px: f32, py: f32) -> Option<(u16, u16)> {
    if !painel.contem(px, py) {
        return None;
    }
    let u = (px - painel.x) / painel.largura;
    let v = (py - painel.y) / painel.altura;
    Some((((u * 320.0) as u16).min(319), ((v * 240.0) as u16).min(239)))
}

/// o que a apresentação precisa saber do painel a cada quadro (compartilhado janela -> thread do jogo)
#[derive(Debug, Clone, PartialEq)]
pub struct VistaPainel {
    /// fase B: layouts por cena, cena atual e transição (a janela ajusta, a thread do jogo avança)
    pub tela: crate::cenas::EstadoTela,
    /// o layout atual é a tela única (a captura compõe com o painel só nesse caso)
    pub unica: bool,
    /// F3 (host_gpu): controla se a miniatura/recortes da tela de baixo aparecem na tela única
    pub miniatura: bool,
    /// onde a tela de cima está na janela (publicado pela janela)
    pub topo: Retangulo,
    /// retângulo na janela (None = painel oculto ou layout que não é tela única); recalculado a cada quadro
    pub retangulo: Option<Retangulo>,
    /// fase E: recortes visíveis em pixels da janela (vazio = sem recortes); recalculado a cada quadro
    pub recortes: Vec<crate::recortes::Resolvido>,
}

impl VistaPainel {
    /// ponto da janela → toque 320x240: o painel inteiro tem prioridade (está por cima na transição); depois os recortes;
    /// fora de tudo não toca
    pub fn toque(&self, px: f32, py: f32) -> Option<(u16, u16)> {
        self.retangulo.and_then(|r| toque(r, px, py)).or_else(|| crate::recortes::toque(&self.recortes, px, py))
    }
}

/// compõe a imagem apresentada da tela única: a tela de cima inteira e o painel por cima (vizinho mais próximo,
/// moldura clara de 2 px, mistura pela opacidade). Usado pela captura (--dump-apresentado / F12) para ser fiel ao layout.
pub fn compor(topo: &[u8], tw: u32, th: u32, baixo: &[u8], bw: u32, bh: u32, quadro: &Quadro) -> Vec<u8> {
    let mut img = topo.to_vec();
    if !quadro.visivel() || bw == 0 || bh == 0 {
        return img;
    }
    // fase B: o modal escurece a tela de cima atrás dele (como a janela, que desenha o topo com alfa sobre o preto)
    let k = 1.0 - quadro.escurecer.clamp(0.0, 1.0);
    if k < 1.0 {
        for px in img.chunks_exact_mut(4) {
            for c in 0..3 {
                px[c] = (px[c] as f32 * k).round() as u8;
            }
        }
    }
    let r = quadro.em(Retangulo { x: 0.0, y: 0.0, largura: tw as f32, altura: th as f32 });
    let (x0, y0, w, h) = (r.x as i64, r.y as i64, r.largura as i64, r.altura as i64);
    let a = quadro.opacidade.clamp(0.0, 1.0);
    let borda = 2i64;
    for y in (y0 - borda)..(y0 + h + borda) {
        for x in (x0 - borda)..(x0 + w + borda) {
            if x < 0 || y < 0 || x >= tw as i64 || y >= th as i64 {
                continue;
            }
            let d = ((y as u32 * tw + x as u32) * 4) as usize;
            let dentro = x >= x0 && y >= y0 && x < x0 + w && y < y0 + h;
            let cor = if dentro {
                let sx = (((x - x0) * bw as i64) / w).min(bw as i64 - 1) as u32;
                let sy = (((y - y0) * bh as i64) / h).min(bh as i64 - 1) as u32;
                let s = ((sy * bw + sx) * 4) as usize;
                [baixo[s], baixo[s + 1], baixo[s + 2]]
            } else {
                [230, 230, 230]
            };
            for c in 0..3 {
                img[d + c] = (cor[c] as f32 * a + img[d + c] as f32 * (1.0 - a)).round() as u8;
            }
            img[d + 3] = 255;
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOPO: Retangulo = Retangulo { x: 0.0, y: 0.0, largura: 1920.0, altura: 1080.0 };

    #[test]
    fn painel_padrao_no_canto_inferior_direito_4_3() {
        let r = Painel::default().retangulo(TOPO);
        assert_eq!((r.largura, r.altura), (864.0, 648.0));
        assert_eq!(r.x + r.largura + 22.0, 1920.0);
        assert_eq!(r.y + r.altura + 22.0, 1080.0);
    }

    #[test]
    fn alca_pega_o_canto_mais_proximo() {
        let r = Retangulo { x: 100.0, y: 100.0, largura: 400.0, altura: 300.0 };
        assert_eq!(alca_em(r, 495.0, 395.0, 20.0), Some((true, true)));
        assert_eq!(alca_em(r, 105.0, 98.0, 20.0), Some((false, false)));
        assert_eq!(alca_em(r, 300.0, 250.0, 20.0), None);
    }

    #[test]
    fn redimensionar_por_alca_mantem_o_canto_oposto() {
        let mut p = Painel::default();
        let topo = TOPO;
        let r0 = p.retangulo(topo);
        // arrasta a alça inferior-direita: o canto superior esquerdo fica onde estava
        let ancora = (r0.x, r0.y);
        p.redimensionar_por_alca(topo, ancora, (true, true), (r0.x + r0.largura * 0.5, r0.y + r0.altura * 0.5));
        let r1 = p.retangulo(topo);
        assert!((r1.x - r0.x).abs() <= 2.0 && (r1.y - r0.y).abs() <= 2.0, "{r0:?} -> {r1:?}");
        assert!(r1.largura < r0.largura);
        assert!((r1.largura / r1.altura - 4.0 / 3.0).abs() < 0.02);
        // muito grande ou muito pequeno fica nos limites
        p.redimensionar_por_alca(topo, ancora, (true, true), (ancora.0 + 1.0, ancora.1 + 1.0));
        assert!(p.escala >= ESCALA_MIN - 1e-6);
    }

    #[test]
    fn toque_mapeia_o_painel_em_320x240() {
        let r = Painel::default().retangulo(TOPO); // x 1034, y 410, 864x648
        assert_eq!(toque(r, r.x, r.y), Some((0, 0)));
        assert_eq!(toque(r, r.x + r.largura / 2.0, r.y + r.altura / 2.0), Some((160, 120)));
        assert_eq!(toque(r, r.x + r.largura - 0.5, r.y + r.altura - 0.5), Some((319, 239)));
        assert_eq!(toque(r, r.x + 270.0, r.y + 81.0), Some((100, 30)));
        // fora do painel (centro da tela de cima) não toca
        assert_eq!(toque(r, 960.0, 300.0), None);
        assert_eq!(toque(r, r.x - 1.0, r.y + 10.0), None);
    }

    #[test]
    fn canto_redimensionar_e_arrastar() {
        let mut p = Painel::default();
        p.trocar_canto();
        let r = p.retangulo(TOPO);
        assert_eq!((r.x, r.y + r.altura + 22.0), (22.0, 1080.0));
        p.redimensionar(10.0);
        assert_eq!(p.escala, ESCALA_MAX);
        p.redimensionar(-10.0);
        assert_eq!(p.escala, ESCALA_MIN);
        p.escala = 0.5;
        p.arrastar_para(TOPO, 500.0, 100.0);
        let r = p.retangulo(TOPO);
        assert_eq!((r.x, r.y), (500.0, 100.0));
        // arrastar para fora fica preso na tela
        p.arrastar_para(TOPO, 99999.0, -50.0);
        let r = p.retangulo(TOPO);
        assert_eq!((r.x + r.largura + 22.0, r.y), (1920.0, 22.0));
        p.trocar_canto();
        assert_eq!(p.posicao, None);
    }

    #[test]
    fn arquivo_de_layout_ida_e_volta_idempotente() {
        let mut p = Painel::default();
        p.visivel = false;
        p.canto = Canto::SuperiorEsquerdo;
        p.escala = 0.45;
        p.opacidade = 0.8;
        p.posicao = Some((0.25, 0.5));
        let t = p.para_texto();
        let q = Painel::de_texto(&t);
        assert_eq!(q, p);
        assert_eq!(q.para_texto(), t);
        // lixo e faltas ficam no padrão
        assert_eq!(Painel::de_texto("canto = \"nada\"\nescala = x\n"), Painel::default());
    }

    #[test]
    fn compor_respeita_o_painel() {
        let topo = vec![0u8; 40 * 30 * 4];
        let baixo = vec![255u8; 4 * 3 * 4];
        let mut p = Painel { opacidade: 1.0, ..Painel::default() };
        let img = compor(&topo, 40, 30, &baixo, 4, 3, &p.quadro(Retangulo { x: 0.0, y: 0.0, largura: 40.0, altura: 30.0 }));
        let px = |x: u32, y: u32| img[((y * 40 + x) * 4) as usize];
        assert_eq!(px(1, 1), 0); // canto superior esquerdo intacto
        assert_eq!(px(36, 26), 255); // dentro do painel
        p.visivel = false;
        assert_eq!(compor(&topo, 40, 30, &baixo, 4, 3, &p.quadro(Retangulo { x: 0.0, y: 0.0, largura: 40.0, altura: 30.0 })), topo);
    }
}
