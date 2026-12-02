//! Fase D: HUD de batalha próprio da tela única (nível 3). Só barras e cores (sem fonte de texto ainda).
//!
//! A geometria sai de uma função pura (`montar`) usada pelos dois caminhos: a janela GPU (triângulos do `Overlay`
//! do zakuro-gpu com uma textura branca 1x1) e a captura interna (`desenhar_rgba`, mistura alfa na CPU).
//! Cores no tema do Dual: inimigo em laranja, jogador em azul/ciano, peça travada com contorno branco.

use crate::estado_jogo::EstadoBatalha;
use crate::painel::Retangulo;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ret {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// RGBA não pré-multiplicado
    pub cor: [u8; 4],
}

const FUNDO: [u8; 4] = [8, 20, 40, 170];
const TRILHO: [u8; 4] = [30, 50, 70, 220];
const LARANJA: [u8; 4] = [255, 140, 20, 255];
const CIANO: [u8; 4] = [40, 200, 255, 255];
const VERMELHO: [u8; 4] = [255, 50, 40, 255];
const BRANCO: [u8; 4] = [255, 255, 255, 255];
const AMARELO: [u8; 4] = [255, 220, 40, 255];

/// ícone da peça: retângulo pequeno com proporção diferente por peça (cabeça, braço dir., braço esq., pernas)
const ICONE: [(f32, f32); 4] = [(0.6, 0.6), (0.35, 1.0), (0.35, 1.0), (1.0, 0.8)];

fn bloco(out: &mut Vec<Ret>, x: f32, y: f32, u: f32, fr: [f32; 4], cor: [u8; 4], travada: Option<usize>, carga: Option<[f32; 4]>) {
    // u = unidade (altura de uma barra); bloco com 4 barras de 10u de largura
    let (larg, alt, gap) = (10.0 * u, u, 0.5 * u);
    out.push(Ret { x: x - 0.6 * u, y: y - 0.6 * u, w: larg + 2.6 * u, h: 4.0 * alt + 3.0 * gap + 1.2 * u, cor: FUNDO });
    for i in 0..4 {
        let yy = y + i as f32 * (alt + gap);
        let (iw, ih) = ICONE[i];
        let c_icone = if fr[i] <= 0.0 { VERMELHO } else { cor };
        out.push(Ret { x: x + (0.8 - iw * 0.8) / 2.0 * u, y: yy + (1.0 - ih) / 2.0 * u, w: iw * 0.8 * u, h: ih * u, cor: c_icone });
        let bx = x + 1.2 * u;
        if travada == Some(i) {
            out.push(Ret { x: bx - 0.15 * u, y: yy - 0.15 * u, w: larg + 0.3 * u, h: alt + 0.3 * u, cor: BRANCO });
        }
        out.push(Ret { x: bx, y: yy, w: larg, h: alt, cor: TRILHO });
        let f = fr[i].clamp(0.0, 1.0);
        let c = if f < 0.25 { VERMELHO } else { cor };
        if f > 0.0 {
            out.push(Ret { x: bx, y: yy, w: larg * f, h: alt, cor: c });
        }
        // carga (充填) da peça: filete amarelo na base da barra enquanto recarrega (< 100 %)
        if let Some(cg) = carga {
            let g = cg[i].clamp(0.0, 1.0);
            if g < 1.0 {
                out.push(Ret { x: bx, y: yy + alt * 0.7, w: larg, h: alt * 0.3, cor: TRILHO });
                if g > 0.0 {
                    out.push(Ret { x: bx, y: yy + alt * 0.7, w: larg * g, h: alt * 0.3, cor: AMARELO });
                }
            }
        }
    }
}

/// monta o HUD sobre a tela de cima (`topo` em pixels da janela/captura).
/// `jogador`/`inimigo` = índices em `e.robos`; `travada` = peça do inimigo sob lock; `medaforce` 0..1 se conhecido
pub fn montar(e: &EstadoBatalha, jogador: usize, inimigo: usize, travada: Option<usize>, medaforce: Option<f32>, topo: Retangulo) -> Vec<Ret> {
    let mut out = Vec::new();
    // TIME UP: com o relógio zerado o jogo mostra o placar; o HUD some
    if e.tempo.is_some_and(|t| t <= 0.0) {
        return out;
    }
    let u = (topo.altura * 0.028).max(3.0);
    let fr = |i: usize| -> [f32; 4] { e.robos.get(i).map(|r| [r.fracao(0), r.fracao(1), r.fracao(2), r.fracao(3)]).unwrap_or([0.0; 4]) };
    if e.robos.get(inimigo).is_some() {
        bloco(&mut out, topo.x + 1.2 * u, topo.y + 1.2 * u, u, fr(inimigo), LARANJA, travada, None);
    }
    if e.robos.get(jogador).is_some() {
        let y = topo.y + topo.altura - 1.2 * u - 4.0 * u - 1.5 * u - if medaforce.is_some() { 1.6 * u } else { 0.0 };
        bloco(&mut out, topo.x + 1.2 * u, y, u, fr(jogador), CIANO, None, e.robos[jogador].carga);
        if let Some(m) = medaforce {
            let yy = y + 4.0 * u + 1.5 * u + 0.4 * u;
            out.push(Ret { x: topo.x + 1.2 * u, y: yy, w: 11.2 * u, h: 0.7 * u, cor: TRILHO });
            out.push(Ret { x: topo.x + 1.2 * u, y: yy, w: 11.2 * u * m.clamp(0.0, 1.0), h: 0.7 * u, cor: BRANCO });
        }
    }
    out
}

/// mistura alfa dos retângulos numa imagem RGBA (captura interna)
pub fn desenhar_rgba(img: &mut [u8], w: u32, h: u32, rets: &[Ret]) {
    for r in rets {
        let (x0, y0) = (r.x.round().max(0.0) as u32, r.y.round().max(0.0) as u32);
        let (x1, y1) = (((r.x + r.w).round().max(0.0) as u32).min(w), ((r.y + r.h).round().max(0.0) as u32).min(h));
        let a = r.cor[3] as f32 / 255.0;
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((y * w + x) * 4) as usize;
                for c in 0..3 {
                    img[d + c] = (img[d + c] as f32 * (1.0 - a) + r.cor[c] as f32 * a).round() as u8;
                }
            }
        }
    }
}

/// o HUD próprio da batalha está desligado
pub const HUD_LIGADO: bool = false;

/// HUD da cena atual: só na tela única, na batalha, com o painel oculto e o estado lido da memória
pub fn da_vista(v: &crate::painel::VistaPainel, topo: Retangulo) -> Vec<Ret> {
    // 02/12/2026: HUD próprio desligado a pedido do dono (achou feio); o código fica para reuso
    if !HUD_LIGADO || !v.unica || v.tela.cena != crate::cenas::Cena::Batalha || v.retangulo.is_some() {
        return Vec::new();
    }
    let Some(e) = crate::estado_jogo::ULTIMO.lock().unwrap().clone() else { return Vec::new() };
    let p = crate::estado_jogo::papeis(&e);
    montar(&e, p.jogador, p.inimigo, p.travada, p.medaforce, topo)
}

/// overlay da janela a partir da vista (cria a textura branca na primeira vez)
pub fn overlay_da_vista(v: &crate::painel::VistaPainel) -> zakuro_gpu::Overlay {
    use std::sync::atomic::{AtomicBool, Ordering};
    static CRIADA: AtomicBool = AtomicBool::new(false);
    let rets = da_vista(v, v.topo);
    if rets.is_empty() {
        return zakuro_gpu::Overlay::default();
    }
    let t = v.topo;
    let clip = [t.x.max(0.0) as u32, t.y.max(0.0) as u32, (t.x + t.largura).max(0.0) as u32, (t.y + t.altura).max(0.0) as u32];
    para_overlay(&rets, clip, !CRIADA.swap(true, Ordering::Relaxed))
}

pub const TEXTURA_HUD: u64 = 0x4855_4400;

/// triângulos do HUD para o overlay do zakuro-gpu (cores pré-multiplicadas; textura branca 1x1)
pub fn para_overlay(rets: &[Ret], clip: [u32; 4], criar_textura: bool) -> zakuro_gpu::Overlay {
    let mut ov = zakuro_gpu::Overlay::default();
    if rets.is_empty() {
        return ov;
    }
    if criar_textura {
        ov.textures.push(zakuro_gpu::OverlayTexture { id: TEXTURA_HUD, offset: None, size: [1, 1], pixels: vec![255; 4], linear: false });
    }
    let mut vertices = Vec::with_capacity(rets.len() * 4);
    let mut indices = Vec::with_capacity(rets.len() * 6);
    for r in rets {
        let a = r.cor[3] as u32;
        let cor = [(r.cor[0] as u32 * a / 255) as u8, (r.cor[1] as u32 * a / 255) as u8, (r.cor[2] as u32 * a / 255) as u8, r.cor[3]];
        let b = vertices.len() as u32;
        for (x, y) in [(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)] {
            vertices.push(zakuro_gpu::OverlayVertex { position: [x, y], uv: [0.5, 0.5], color: cor });
        }
        indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    ov.meshes.push(zakuro_gpu::OverlayMesh { texture: TEXTURA_HUD, clip, vertices, indices });
    ov
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::estado_jogo::Robo;

    fn estado() -> EstadoBatalha {
        let r = |h: [f32; 4]| Robo { hp: h, hp_max: [100.0; 4], ..Default::default() };
        EstadoBatalha { robos: vec![r([100.0, 50.0, 0.0, 10.0]), r([100.0; 4])], ..Default::default() }
    }
    const TOPO: Retangulo = Retangulo { x: 0.0, y: 0.0, largura: 1280.0, altura: 720.0 };

    #[test]
    fn barras_proporcionais_ao_hp_e_dentro_da_tela() {
        let rets = montar(&estado(), 0, 1, Some(2), Some(0.5), TOPO);
        for r in &rets {
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= 1280.0 && r.y + r.h <= 720.0, "{r:?}");
        }
        // barra cheia do inimigo (laranja) e meia barra do jogador (ciano)
        let cheia = rets.iter().filter(|r| r.cor == LARANJA && r.w > 50.0).count();
        assert_eq!(cheia, 4);
        let larg = 10.0 * 720.0 * 0.028;
        assert!(rets.iter().any(|r| r.cor == CIANO && (r.w - larg * 0.5).abs() < 0.01));
        // peça a 10% fica vermelha; peça zerada não tem barra (só ícone vermelho)
        assert!(rets.iter().any(|r| r.cor == VERMELHO && (r.w - larg * 0.1).abs() < 0.01));
        // contorno branco da peça travada só no bloco do inimigo (em cima)
        assert!(rets.iter().any(|r| r.cor == BRANCO && r.y < 360.0));
    }

    #[test]
    fn mistura_na_cpu_e_overlay() {
        let mut img = vec![0u8; 4 * 4 * 4];
        desenhar_rgba(&mut img, 4, 4, &[Ret { x: 1.0, y: 1.0, w: 2.0, h: 2.0, cor: [255, 0, 0, 255] }]);
        assert_eq!(&img[(4 + 1) * 4..(4 + 1) * 4 + 3], &[255, 0, 0]);
        assert_eq!(&img[0..3], &[0, 0, 0]);
        let ov = para_overlay(&montar(&estado(), 0, 1, None, None, TOPO), [0, 0, 1280, 720], true);
        assert_eq!(ov.textures.len(), 1);
        assert_eq!(ov.meshes[0].indices.len() % 6, 0);
        assert!(para_overlay(&[], [0, 0, 1, 1], true).meshes.is_empty());
    }

    #[test]
    fn carga_amarela_e_hud_some_no_time_up() {
        let mut e = estado();
        e.robos[0].carga = Some([1.0, 1.0, 0.396, 1.0]);
        e.tempo = Some(183.2);
        let larg = 10.0 * 720.0 * 0.028;
        let rets = montar(&e, 0, 1, None, Some(0.284), TOPO);
        let amarelas: Vec<_> = rets.iter().filter(|r| r.cor == AMARELO).collect();
        assert_eq!(amarelas.len(), 1);
        assert!((amarelas[0].w - larg * 0.396).abs() < 0.01);
        e.tempo = Some(0.0);
        assert!(montar(&e, 0, 1, None, Some(0.284), TOPO).is_empty());
    }
}
