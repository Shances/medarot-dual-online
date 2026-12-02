//! Fase B da tela única (nível 2): reconhecer a cena do jogo pela memória e aplicar uma regra de painel por cena.
//!
//! A cena vem do descritor da sequência atual em 0x4EF8CC (5 ponteiros de função por tela; `services::SEQUENCIA`).
//! A tabela `TABELA` liga o 1º ponteiro do descritor à cena; os valores foram medidos nas rotas do port
//! (MEDAROT_VIGIA_CENA=1 imprime quadro → descritor → cena). Descritor fora da tabela = cena desconhecida, que usa o
//! painel da fase A (canto padrão, chaves soltas do layout.toml).

use crate::emu::Emu;
use crate::painel::{Painel, Quadro, Retangulo};
use crate::recortes::{Recorte, Resolvido};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cena {
    Desconhecida,
    Titulo,
    Menu,
    Oficina,
    Mapa,
    Dialogo,
    Batalha,
    Lobby,
    /// fase F: sala do 通信ロボトル (descritor 0x3C16BC), com subestados que usam a faixa de baixo como conteúdo
    Sala,
    Resultado,
    Loja,
}

pub const TODAS: [Cena; 11] = [
    Cena::Desconhecida, Cena::Titulo, Cena::Menu, Cena::Oficina, Cena::Mapa, Cena::Dialogo, Cena::Batalha, Cena::Lobby, Cena::Sala,
    Cena::Resultado, Cena::Loja,
];

impl Cena {
    pub fn nome(self) -> &'static str {
        match self {
            Cena::Desconhecida => "desconhecida",
            Cena::Titulo => "titulo",
            Cena::Menu => "menu",
            Cena::Oficina => "oficina",
            Cena::Mapa => "mapa",
            Cena::Dialogo => "dialogo",
            Cena::Batalha => "batalha",
            Cena::Lobby => "lobby",
            Cena::Sala => "sala",
            Cena::Resultado => "resultado",
            Cena::Loja => "loja",
        }
    }
    pub fn de_nome(n: &str) -> Option<Cena> {
        TODAS.into_iter().find(|c| c.nome() == n)
    }
    fn indice(self) -> usize {
        TODAS.iter().position(|&c| c == self).unwrap_or(0)
    }
}

/// 1º ponteiro do descritor de sequência → cena (valores medidos nas rotas do port em 01/12/2026; ver a nota do plano, "Fase B")
pub const TABELA: &[(u32, Cena)] = &[
    (0x003B_CBAC, Cena::Titulo),  // abertura (vídeo/logotipos), q≈187-563 em t2
    (0x003B_CF94, Cena::Titulo),  // título "タッチしてください" (q3 e de novo em q≈563, palavra 6 = 1)
    (0x003B_988C, Cena::Menu),    // データロード (arquivo) e menu ストーリー/通信プレイ/ARカード, q≈1368-2052
    (0x003B_E510, Cena::Mapa),    // jogo principal no mapa/recepção (menu da recepção na tela de baixo), q≈2052-2773
    (0x003B_FCCC, Cena::Oficina), // ロクショウ: seleção de peças do Medabot, q≈2773 em diante
    (0x003C_5338, Cena::Lobby),   // 通信ロボトル: sequência do lobby (Handoff, 4 cópias em 0x4527a4..)
    (0x003C_4DFC, Cena::Lobby),   // Seq_InWireless (通信対戦, descritor em 0x45292c), q≈2344 em rota_batalha
    (0x003C_16BC, Cena::Sala),    // sala do 通信ロボトル (PLAYER 1/2), q≈6101 em rota_batalha; família 0x455790..0x455810.
                                  // Fase F: o objeto do lobby ([0x4B10B8]) zera em q6120 nos dois lados; a sala tem o menu
                                  // (barra de baixo vazia) e a フィールドセレクト (a faixa de baixo é a última linha de campos)
    (0x003C_1954, Cena::Lobby),   // mesma família de descritores (não vista ao vivo; HIPÓTESE: outros estados da sala)
    (0x003C_1668, Cena::Lobby),   // idem (HIPÓTESE)
    (0x003C_1750, Cena::Lobby),   // idem (HIPÓTESE)
    (0x003C_41E8, Cena::Batalha), // ロボトル de rede: "Loading..." em q≈9333 e batalha (TARGET/LOCK ON) em q 12000
    // fase F: saída da luta de rede. Depois do TIME UP (relógio zera em q≈22012, faixa TIME UP em q22101), a tela de cima
    // fica preta por 28 quadros (q22739-22766 no host, 22742-22769 no convidado) e volta ao lobby 0x3C5338 (lista PLAYER 1/2
    // com もどる/けってい). Fica como batalha para não piscar o painel da fase A; a luta de rede não tem tela de prêmio.
    (0x003C_3920, Cena::Batalha),
];

/// classifica pelo descritor (8 palavras de 0x4EF8CC); fora da tabela = desconhecida
pub fn classificar(descritor: &[u32; 8]) -> Cena {
    TABELA.iter().find(|(d, _)| *d == descritor[0]).map(|(_, c)| *c).unwrap_or(Cena::Desconhecida)
}

/// histerese: a cena só troca depois de `QUADROS_HISTERESE` quadros seguidos com a mesma leitura
pub const QUADROS_HISTERESE: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detector {
    pub cena: Cena,
    candidata: Cena,
    contagem: u32,
}

impl Default for Detector {
    fn default() -> Self {
        Detector { cena: Cena::Desconhecida, candidata: Cena::Desconhecida, contagem: 0 }
    }
}

impl Detector {
    /// recebe a leitura do quadro e devolve a cena estável
    pub fn observar(&mut self, lida: Cena) -> Cena {
        if lida == self.cena {
            self.contagem = 0;
        } else if lida == self.candidata {
            self.contagem += 1;
            if self.contagem >= QUADROS_HISTERESE {
                self.cena = lida;
                self.contagem = 0;
            }
        } else {
            self.candidata = lida;
            self.contagem = 1;
        }
        self.cena
    }
}

/// regra padrão de cada cena (o usuário ajusta com Tab/F5/F6/F7/arrastar e o ajuste fica salvo por cena)
pub fn regra_padrao(cena: Cena) -> Painel {
    let base = Painel::default();
    match cena {
        // fase A: canto inferior direito, 0,6
        Cena::Desconhecida => base,
        // a tela de baixo é o conteúdo principal: janela central grande, topo levemente escurecido
        Cena::Titulo | Cena::Menu => Painel { escala: 0.75, opacidade: 0.97, posicao: Some((0.5, 0.5)), escurecer: 0.35, ..base },
        // ficha à direita e robô no centro-esquerdo: painel à esquerda, colado na borda, centro vertical, 0,5
        Cena::Oficina => Painel { escala: 0.5, opacidade: 0.92, posicao: Some((0.0, 0.5)), ..base },
        // menu da recepção: canto inferior esquerdo médio (Start/menu modal fica para depois)
        Cena::Mapa => Painel { canto: crate::painel::Canto::InferiorEsquerdo, escala: 0.45, opacidade: 0.85, ..base },
        // diálogo: oculto (a tela de baixo só tem botões); volta com Tab ou clique
        Cena::Dialogo => Painel { visivel: false, ..base },
        // roda de ações no inferior direito e relógio no superior direito: canto superior esquerdo, pequeno e transparente
        // 02/12/2026: o HUD próprio da batalha foi retirado (o dono achou feio); o painel fica visível e editável (F8)
        Cena::Batalha => Painel { visivel: true, canto: crate::painel::Canto::SuperiorEsquerdo, escala: 0.35, opacidade: 0.7, ..base },
        // precisa tocar: central médio
        Cena::Lobby | Cena::Sala | Cena::Resultado | Cena::Loja => Painel { escala: 0.65, opacidade: 0.95, posicao: Some((0.5, 0.5)), escurecer: 0.2, ..base },
    }
}

/// layout de todas as cenas; só as ajustadas pelo usuário são gravadas (as outras seguem a regra padrão).
/// Compatível com a fase A: as chaves soltas no início do arquivo são a cena desconhecida.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutCenas {
    ajustes: [Option<Painel>; TODAS.len()],
    /// fase E: recortes por cena gravados pelo usuário (None = regra padrão de `recortes::regra_padrao`)
    recortes: [Option<Vec<Recorte>>; TODAS.len()],
}

impl Default for LayoutCenas {
    fn default() -> Self {
        LayoutCenas { ajustes: [None; TODAS.len()], recortes: std::array::from_fn(|_| None) }
    }
}

impl LayoutCenas {
    pub fn de(&self, cena: Cena) -> Painel {
        self.ajustes[cena.indice()].unwrap_or_else(|| regra_padrao(cena))
    }

    pub fn definir(&mut self, cena: Cena, p: Painel) {
        self.ajustes[cena.indice()] = Some(p);
    }

    /// fase E: recortes da cena (os do arquivo ou a regra padrão)
    pub fn recortes(&self, cena: Cena) -> Vec<Recorte> {
        self.recortes[cena.indice()].clone().unwrap_or_else(|| crate::recortes::regra_padrao(cena))
    }

    /// modo de edição: apaga o que o usuário gravou na cena (painel e recortes voltam à regra padrão)
    pub fn restaurar(&mut self, cena: Cena) {
        self.ajustes[cena.indice()] = None;
        self.recortes[cena.indice()] = None;
    }

    pub fn definir_recortes(&mut self, cena: Cena, r: Vec<Recorte>) {
        self.recortes[cena.indice()] = Some(r);
    }

    /// linhas de recorte de uma cena (vazia = nada gravado; lista vazia gravada = `recortes = "nenhum"`)
    fn texto_recortes(&self, cena: Cena) -> String {
        match &self.recortes[cena.indice()] {
            None => String::new(),
            Some(v) if v.is_empty() => "recortes = \"nenhum\"\n".into(),
            Some(v) => v.iter().map(|c| c.para_texto() + "\n").collect(),
        }
    }

    pub fn para_texto(&self) -> String {
        let mut s = self.de(Cena::Desconhecida).para_texto();
        s += &self.texto_recortes(Cena::Desconhecida);
        for cena in TODAS.into_iter().skip(1) {
            let rec = self.texto_recortes(cena);
            if self.ajustes[cena.indice()].is_none() && rec.is_empty() {
                continue;
            }
            s += &format!("\n[{}]\n", cena.nome());
            if let Some(p) = self.ajustes[cena.indice()] {
                let corpo = p.para_texto();
                let corpo = corpo.lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>().join("\n");
                s += &format!("{corpo}\n");
            }
            s += &rec;
        }
        s
    }

    pub fn de_texto(texto: &str) -> LayoutCenas {
        let mut l = LayoutCenas::default();
        let mut secao: Option<Cena> = Some(Cena::Desconhecida);
        let mut blocos: Vec<(Cena, String)> = vec![(Cena::Desconhecida, String::new())];
        for linha in texto.lines() {
            let t = linha.trim();
            if t.starts_with('[') && t.ends_with(']') {
                secao = Cena::de_nome(&t[1..t.len() - 1]);
                if let Some(c) = secao {
                    blocos.push((c, String::new()));
                }
                continue;
            }
            if secao.is_some() {
                let b = blocos.last_mut().unwrap();
                b.1 += linha;
                b.1.push('\n');
            }
        }
        for (cena, corpo) in blocos {
            // fase E: as linhas `recorte`/`recortes` são da lista de recortes; o resto é o painel (fases A/B)
            let chave = |x: &str| x.split_once('=').map(|(k, _)| k.trim().to_owned()).unwrap_or_default();
            let mut rec: Option<Vec<Recorte>> = None;
            let mut painel = String::new();
            for linha in corpo.lines() {
                let t = linha.trim();
                match chave(t).as_str() {
                    "recorte" => {
                        let v = t.split_once('=').unwrap().1.trim().trim_matches('"');
                        if let Some(c) = Recorte::de_texto(v) {
                            rec.get_or_insert_with(Vec::new).push(c);
                        }
                    }
                    "recortes" => {
                        rec.get_or_insert_with(Vec::new);
                    }
                    _ => {
                        painel += linha;
                        painel.push('\n');
                    }
                }
            }
            if let Some(r) = rec {
                l.definir_recortes(cena, r);
            }
            let tem_chave = painel.lines().any(|x| { let x = x.trim(); !x.is_empty() && !x.starts_with('#') });
            if tem_chave {
                l.definir(cena, Painel::de_texto_sobre(&painel, regra_padrao(cena)));
            }
        }
        l
    }

    pub fn carregar() -> LayoutCenas {
        Painel::caminho_padrao().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| LayoutCenas::de_texto(&t)).unwrap_or_default()
    }

    /// grava só se o conteúdo mudou (idempotente)
    pub fn salvar(&self) {
        let Some(caminho) = Painel::caminho_padrao() else { return };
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

/// quadros da transição entre cenas (interpolação de posição, tamanho, opacidade e escurecimento)
pub const QUADROS_TRANSICAO: u32 = 12;

/// estado do painel na tela única: layouts, cena aplicada e transição
#[derive(Debug, Clone, PartialEq)]
pub struct EstadoTela {
    pub layouts: LayoutCenas,
    pub cena: Cena,
    /// diálogo: o clique com o painel oculto o mostra até a cena mudar (não é gravado)
    pub revelado: bool,
    de: Option<Quadro>,
    passo: u32,
    pub atual: Option<Quadro>,
    /// fase E: Tab numa cena com recortes volta ao painel inteiro (vale na sessão, para todas as cenas; não é gravado)
    pub inteiro: bool,
    /// fase E: quanto os recortes aparecem (0 a 1, sobe/desce em `QUADROS_TRANSICAO` quadros)
    pub fator_recortes: f32,
    /// modo de edição do painel (F8): mostra o painel inteiro, escurece o topo e não grava nada por si só
    pub edicao: bool,
}

impl EstadoTela {
    pub fn novo(layouts: LayoutCenas) -> EstadoTela {
        EstadoTela { layouts, cena: Cena::Desconhecida, revelado: false, de: None, passo: QUADROS_TRANSICAO, atual: None, inteiro: false, fator_recortes: 0.0, edicao: false }
    }

    pub fn painel(&self) -> Painel {
        let mut p = self.layouts.de(self.cena);
        if self.revelado {
            p.visivel = true;
        }
        p
    }

    /// fase E: a cena atual mostra recortes no lugar do painel
    pub fn recortes_ativos(&self) -> bool {
        !self.inteiro && !self.layouts.recortes(self.cena).is_empty()
    }

    /// fase E: recortes resolvidos em pixels de `topo`, já com o fator da transição (vazio = nenhum visível)
    pub fn recortes_visiveis(&self, topo: Retangulo) -> Vec<Resolvido> {
        if self.fator_recortes <= 0.02 {
            return Vec::new();
        }
        self.layouts.recortes(self.cena).iter().map(|c| c.resolver(topo, self.fator_recortes)).collect()
    }

    pub fn trocar_cena(&mut self, cena: Cena) {
        if cena != self.cena {
            self.de = self.atual;
            self.passo = 0;
            self.cena = cena;
            self.revelado = false;
        }
    }

    /// avança um quadro e devolve o quadro efetivo (frações da tela de cima)
    pub fn avancar(&mut self, topo: Retangulo) -> Quadro {
        // fase E: com recortes, o painel inteiro sai (some pela opacidade) e os recortes entram
        let ativos = self.recortes_ativos();
        let mut p = self.painel();
        if ativos {
            p.visivel = false;
        }
        if self.edicao && !ativos {
            // só para mostrar: o ajuste grava `self.painel()`, que não tem isto
            p.visivel = true;
            p.opacidade = 1.0;
            p.escurecer = p.escurecer.max(0.45);
        }
        let alvo = p.quadro(topo);
        let passo_fator = 1.0 / QUADROS_TRANSICAO as f32;
        self.fator_recortes = if ativos { (self.fator_recortes + passo_fator).min(1.0) } else { (self.fator_recortes - passo_fator).max(0.0) };
        self.passo = (self.passo + 1).min(QUADROS_TRANSICAO);
        let q = match self.de {
            Some(de) if self.passo < QUADROS_TRANSICAO => {
                let t = self.passo as f32 / QUADROS_TRANSICAO as f32;
                Quadro::misturar(de, alvo, t * t * (3.0 - 2.0 * t))
            }
            _ => alvo,
        };
        self.atual = Some(q);
        q
    }

    /// modo de edição: ajusta os recortes da cena atual (grava como ajuste do usuário)
    pub fn ajustar_recortes(&mut self, f: impl FnOnce(&mut Vec<Recorte>)) {
        let mut v = self.layouts.recortes(self.cena);
        f(&mut v);
        self.layouts.definir_recortes(self.cena, v);
    }

    /// modo de edição: devolve a cena atual à regra padrão (painel e recortes)
    pub fn restaurar_cena(&mut self) {
        self.layouts.restaurar(self.cena);
        self.revelado = false;
        self.passo = QUADROS_TRANSICAO;
    }

    /// ajuste do usuário na cena atual: aplica sem transição e devolve se precisa gravar
    pub fn ajustar(&mut self, f: impl FnOnce(&mut Painel)) {
        let mut p = self.painel();
        f(&mut p);
        self.revelado = false;
        self.layouts.definir(self.cena, p);
        self.passo = QUADROS_TRANSICAO;
    }
}

static CENA_ATUAL: std::sync::Mutex<Cena> = std::sync::Mutex::new(Cena::Desconhecida);

/// última cena detectada (com histerese) por `observar`
pub fn cena_atual() -> Cena {
    *CENA_ATUAL.lock().unwrap()
}

/// lê o descritor da sequência atual
fn ler_descritor(emu: &mut Emu) -> [u32; 8] {
    let b = emu.mem.read_vec(crate::services::SEQUENCIA, 0x20);
    let mut d = [0u32; 8];
    for (i, w) in b.chunks_exact(4).enumerate() {
        d[i] = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
    }
    d
}

/// chamado a cada VBlank: detecta a cena (com histerese) e avança o painel compartilhado
pub fn observar(emu: &mut Emu) {
    use std::sync::Mutex;
    static DETECTOR: Mutex<Option<Detector>> = Mutex::new(None);
    static LOG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let descritor = ler_descritor(emu);
    let lida = classificar(&descritor);
    let cena = {
        let mut d = DETECTOR.lock().unwrap();
        let d = d.get_or_insert_with(Detector::default);
        let antes = d.cena;
        let cena = d.observar(lida);
        if cena != antes && *LOG.get_or_init(|| std::env::var_os("MEDAROT_VIGIA_CENA").is_some()) {
            eprintln!("CENA quadro {} descritor {:08x} -> {}", emu.frames, descritor[0], cena.nome());
        }
        cena
    };
    *CENA_ATUAL.lock().unwrap() = cena;
    // sem janela, a tela única da captura também segue a cena
    if emu.gpu_painel.is_none() && emu.config.layout == zakuro_gpu::ScreenLayout::Single {
        let topo = Retangulo { x: 0.0, y: 0.0, largura: emu.config.top_width, altura: 240.0 };
        let mut tela = EstadoTela::novo(LayoutCenas::carregar());
        // fase E (prova sem janela): começa com o painel inteiro, como depois de um Tab
        tela.inteiro = std::env::var_os("MEDAROT_PAINEL_INTEIRO").is_some();
        emu.gpu_painel = Some(std::sync::Arc::new(Mutex::new(crate::painel::VistaPainel { tela, unica: true, miniatura: true, topo, retangulo: None, recortes: Vec::new() })));
    }
    if let Some(vista) = &emu.gpu_painel {
        let mut v = vista.lock().unwrap();
        v.tela.trocar_cena(cena);
        let topo = v.topo;
        let q = v.tela.avancar(topo);
        let mostrar_baixo = v.unica && v.miniatura;
        v.retangulo = (mostrar_baixo && q.visivel()).then(|| q.em(topo));
        v.recortes = if mostrar_baixo { v.tela.recortes_visiveis(topo) } else { Vec::new() };
    }
}

/// diagnóstico (MEDAROT_VIGIA_FAIXA=ini_hex:tam_hex): imprime palavras da faixa que mudam e parecem ponteiro de código
pub fn vigiar_faixa(emu: &mut Emu) {
    use std::sync::Mutex;
    static ANT: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    let Ok(v) = std::env::var("MEDAROT_VIGIA_FAIXA") else { return };
    let Some((a, t)) = v.split_once(':') else { return };
    let (Ok(ini), Ok(tam)) = (u32::from_str_radix(a.trim_start_matches("0x"), 16), usize::from_str_radix(t.trim_start_matches("0x"), 16)) else { return };
    let b = emu.mem.read_vec(ini, tam);
    let atual: Vec<u32> = b.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
    let mut ant = ANT.lock().unwrap();
    if ant.len() == atual.len() {
        let codigo = |x: u32| (0x0010_0000..0x0041_2000).contains(&x);
        for (i, (&n, &o)) in atual.iter().zip(ant.iter()).enumerate() {
            if n != o && (codigo(n) || codigo(o)) {
                eprintln!("FAIXA q{} 0x{:08X}: {o:08x} -> {n:08x}", emu.frames, ini + i as u32 * 4);
            }
        }
    }
    *ant = atual;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::painel::{toque, Canto};

    const TOPO: Retangulo = Retangulo { x: 0.0, y: 0.0, largura: 1920.0, altura: 1080.0 };

    fn desc(w0: u32) -> [u32; 8] {
        [w0, w0.wrapping_sub(0x3c), w0.wrapping_sub(0x1c), w0.wrapping_sub(0x2c), 0, 0, 0, 0]
    }

    #[test]
    fn descritores_medidos_dao_a_cena_certa() {
        assert_eq!(classificar(&desc(0x003B_CF94)), Cena::Titulo);
        assert_eq!(classificar(&desc(0x003B_988C)), Cena::Menu);
        assert_eq!(classificar(&desc(0x003B_E510)), Cena::Mapa);
        assert_eq!(classificar(&desc(0x003B_FCCC)), Cena::Oficina);
        assert_eq!(classificar(&desc(0x003C_5338)), Cena::Lobby);
        assert_eq!(classificar(&desc(0x003C_16BC)), Cena::Sala);
        assert_eq!(classificar(&desc(0x003C_41E8)), Cena::Batalha);
        assert_eq!(classificar(&desc(0x003C_3920)), Cena::Batalha);
        assert_eq!(classificar(&[0; 8]), Cena::Desconhecida);
        assert_eq!(classificar(&desc(0x0012_3456)), Cena::Desconhecida);
    }

    #[test]
    fn histerese_ignora_piscadas() {
        let mut d = Detector::default();
        for _ in 0..QUADROS_HISTERESE - 1 {
            assert_eq!(d.observar(Cena::Oficina), Cena::Desconhecida);
        }
        assert_eq!(d.observar(Cena::Oficina), Cena::Oficina);
        // uma leitura diferente por 3 quadros não troca
        for _ in 0..3 {
            assert_eq!(d.observar(Cena::Mapa), Cena::Oficina);
        }
        assert_eq!(d.observar(Cena::Oficina), Cena::Oficina);
        for _ in 0..QUADROS_HISTERESE {
            d.observar(Cena::Batalha);
        }
        assert_eq!(d.cena, Cena::Batalha);
    }

    #[test]
    fn regras_nao_cobrem_roda_nem_relogio_nem_ficha() {
        // batalha: painel no canto superior esquerdo e na metade esquerda (roda no inferior direito, relógio no superior direito)
        let r = regra_padrao(Cena::Batalha).retangulo(TOPO);
        assert!(r.x + r.largura < TOPO.largura / 2.0 && r.y + r.altura < TOPO.altura / 2.0, "{r:?}");
        // oficina: à esquerda, sem chegar à metade direita (ficha)
        let r = regra_padrao(Cena::Oficina).retangulo(TOPO);
        assert!(r.x < 30.0 && r.x + r.largura <= TOPO.largura * 0.42, "{r:?}");
        // menu: central
        let r = regra_padrao(Cena::Menu).retangulo(TOPO);
        assert!(((r.x + r.largura / 2.0) - 960.0).abs() <= 1.0 && ((r.y + r.altura / 2.0) - 540.0).abs() <= 1.0, "{r:?}");
        assert!(!regra_padrao(Cena::Dialogo).visivel);
        assert_eq!(regra_padrao(Cena::Desconhecida), Painel::default());
    }

    #[test]
    fn toque_segue_o_painel_de_cada_cena() {
        for cena in TODAS {
            let p = regra_padrao(cena);
            let q = p.quadro(TOPO);
            if !q.visivel() {
                continue;
            }
            let r = q.em(TOPO);
            assert_eq!(toque(r, r.x, r.y), Some((0, 0)), "{cena:?}");
            assert_eq!(toque(r, r.x + r.largura / 2.0, r.y + r.altura / 2.0), Some((160, 120)), "{cena:?}");
            assert_eq!(toque(r, r.x + r.largura - 0.5, r.y + r.altura - 0.5), Some((319, 239)), "{cena:?}");
            assert_eq!(toque(r, r.x - 1.0, r.y), None);
        }
    }

    #[test]
    fn transicao_suave_e_oculto_nao_toca() {
        let mut t = EstadoTela::novo(LayoutCenas::default());
        let a = t.avancar(TOPO);
        assert_eq!(a, Painel::default().quadro(TOPO));
        t.trocar_cena(Cena::Mapa);
        let meio: Vec<Quadro> = (0..QUADROS_TRANSICAO).map(|_| t.avancar(TOPO)).collect();
        let fim = regra_padrao(Cena::Mapa).quadro(TOPO);
        assert_eq!(*meio.last().unwrap(), fim);
        // posição anda sempre no mesmo sentido (sem salto)
        for w in meio.windows(2) {
            assert!(w[1].x <= w[0].x + 1e-6 && w[1].altura <= w[0].altura + 1e-6);
        }
        assert!(meio[QUADROS_TRANSICAO as usize / 2].x < a.x && meio[QUADROS_TRANSICAO as usize / 2].x > fim.x);
        // diálogo: some aos poucos, sem andar
        t.trocar_cena(Cena::Dialogo);
        let q1 = t.avancar(TOPO);
        assert!(q1.visivel() && q1.x == fim.x);
        for _ in 0..QUADROS_TRANSICAO {
            t.avancar(TOPO);
        }
        assert!(!t.atual.unwrap().visivel());
        t.revelado = true;
        assert!(t.avancar(TOPO).visivel());
        t.trocar_cena(Cena::Oficina);
        assert!(!t.revelado);
    }

    #[test]
    fn batalha_mostra_o_painel_sem_hud_proprio() {
        // 02/12/2026: o HUD próprio saiu; a batalha usa o painel (editável com F8)
        assert!(regra_padrao(Cena::Batalha).visivel);
        assert!(!crate::hud_batalha::HUD_LIGADO);
    }

    #[test]
    fn recorte_editado_fica_salvo_e_restaurar_volta_ao_padrao() {
        let mut t = EstadoTela::novo(LayoutCenas::default());
        t.trocar_cena(Cena::Oficina);
        let padrao = t.layouts.recortes(Cena::Oficina);
        t.ajustar_recortes(|v| v[1].x = 0.8);
        let texto = t.layouts.para_texto();
        assert!(texto.contains("[oficina]"));
        let l2 = LayoutCenas::de_texto(&texto);
        assert!((l2.recortes(Cena::Oficina)[1].x - 0.8).abs() < 1e-3);
        assert_eq!(l2.para_texto(), texto); // idempotente
        t.restaurar_cena();
        assert_eq!(t.layouts.recortes(Cena::Oficina), padrao);
        assert_eq!(t.layouts.para_texto(), LayoutCenas::default().para_texto());
    }

    #[test]
    fn ajuste_salvo_por_cena_e_arquivo_da_fase_a_compativel() {
        // arquivo da fase A (só chaves soltas) = cena desconhecida; as outras seguem a regra
        let fase_a = Painel { canto: Canto::SuperiorEsquerdo, escala: 0.45, ..Painel::default() }.para_texto();
        let l = LayoutCenas::de_texto(&fase_a);
        assert_eq!(l.de(Cena::Desconhecida).escala, 0.45);
        assert_eq!(l.de(Cena::Batalha), regra_padrao(Cena::Batalha));
        assert_eq!(l.para_texto(), fase_a);
        // ajuste só na batalha; ida e volta idempotente
        let mut t = EstadoTela::novo(l);
        t.trocar_cena(Cena::Batalha);
        t.ajustar(|p| p.trocar_canto());
        let texto = t.layouts.para_texto();
        assert!(texto.contains("[batalha]"));
        let l2 = LayoutCenas::de_texto(&texto);
        assert_eq!(l2, t.layouts);
        assert_eq!(l2.para_texto(), texto);
        assert_eq!(l2.de(Cena::Batalha).canto, Canto::SuperiorDireito);
        // menu ajustado de centro para canto: a posição da regra deixa de valer
        let mut t = EstadoTela::novo(LayoutCenas::default());
        t.trocar_cena(Cena::Menu);
        t.ajustar(|p| p.trocar_canto());
        assert_eq!(LayoutCenas::de_texto(&t.layouts.para_texto()).de(Cena::Menu).posicao, None);
    }

    #[test]
    fn fase_e_recortes_entram_suaves_e_tab_volta_ao_painel_inteiro() {
        let mut t = EstadoTela::novo(LayoutCenas::default());
        t.trocar_cena(Cena::Oficina);
        assert!(t.recortes_ativos());
        let q = t.avancar(TOPO);
        // primeiro quadro: recortes entrando (fator parcial) e painel saindo
        assert!(t.fator_recortes > 0.0 && t.fator_recortes < 1.0);
        assert!(t.recortes_visiveis(TOPO).iter().all(|c| c.opacidade < 0.95));
        let _ = q;
        for _ in 0..QUADROS_TRANSICAO {
            t.avancar(TOPO);
        }
        assert_eq!(t.fator_recortes, 1.0);
        assert!(!t.avancar(TOPO).visivel(), "painel inteiro some com os recortes");
        assert_eq!(t.recortes_visiveis(TOPO).len(), 3);
        // Tab: painel inteiro de volta, recortes somem pela transição
        t.inteiro = true;
        for _ in 0..=QUADROS_TRANSICAO {
            t.avancar(TOPO);
        }
        assert!(t.avancar(TOPO).visivel());
        assert!(t.recortes_visiveis(TOPO).is_empty());
        // cena sem recortes (batalha) não muda: HUD/painel da fase D
        let mut b = EstadoTela::novo(LayoutCenas::default());
        b.trocar_cena(Cena::Batalha);
        assert!(!b.recortes_ativos());
        b.avancar(TOPO);
        assert!(b.recortes_visiveis(TOPO).is_empty());
    }

    #[test]
    fn fase_e_layout_com_recortes_ida_e_volta_idempotente() {
        // arquivo da fase A/B sem recortes: lido igual e regravado igual
        let antigo = "# x\nvisivel = true\ncanto = \"inferior-direito\"\nescala = 0.60\nopacidade = 0.92\n\n[menu]\nvisivel = true\ncanto = \"inferior-direito\"\nescala = 0.40\nopacidade = 0.97\nposicao_x = 0.5000\nposicao_y = 0.5000\nescurecer = 0.35\n";
        let l = LayoutCenas::de_texto(antigo);
        assert_eq!(l.recortes(Cena::Oficina), crate::recortes::regra_padrao(Cena::Oficina));
        let t1 = l.para_texto();
        assert_eq!(LayoutCenas::de_texto(&t1).para_texto(), t1);
        // recortes próprios numa cena e "nenhum" em outra
        let mut l = LayoutCenas::default();
        let mut r = crate::recortes::regra_padrao(Cena::Oficina);
        r[0].escala = 0.5;
        l.definir_recortes(Cena::Oficina, r.clone());
        l.definir_recortes(Cena::Menu, Vec::new());
        let t = l.para_texto();
        assert!(t.contains("[oficina]\nrecorte = "), "{t}");
        assert!(t.contains("[menu]\nrecortes = \"nenhum\""), "{t}");
        let l2 = LayoutCenas::de_texto(&t);
        assert_eq!(l2.recortes(Cena::Oficina), r);
        assert!(l2.recortes(Cena::Menu).is_empty());
        assert_eq!(l2.de(Cena::Oficina), regra_padrao(Cena::Oficina), "recortes sozinhos não criam ajuste de painel");
        assert_eq!(l2.para_texto(), t);
    }
}
