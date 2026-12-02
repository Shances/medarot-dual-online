//! Experimento W (Arena Medarot, 01/12/2026): 16:9 na tela de cima sem esticar o 3D.
//!
//! Ideia (a mesma do "widescreen hack" do Dolphin): o alvo de render continua 400x240 (vezes a escala),
//! mas cada desenho da tela de cima é comprimido no eixo horizontal da tela por `s = (5/3) / (16/9) = 0,9375`
//! e a apresentação estica a imagem de volta para 16:9. Resultado:
//! - 3D (perspectiva, w != 1): comprimir em torno do centro = campo de visão horizontal maior, proporção certa.
//!   O PICA não recorta em x/y (só w e z), então o que o jogo mandou desenhar fora da tela antiga aparece.
//! - 2D (ortográfico, w == 1): comprimido em torno de uma âncora (esquerda, centro ou direita, pelo centro do
//!   desenho), então depois de esticar fica no tamanho original, colado à borda.
//! - 2D que cobre a largura toda (fundo, faixa): fica como está (preenche; esticado 6,7%).
//!
//! A tela de cima tem o buffer girado (240 de largura, 400 de altura): o eixo horizontal da tela é o y da janela.
//! Só se mexe em desenhos com viewport 240x400 (a tela de cima); o resto (tela de baixo, render-to-texture) fica igual.
//! Desligado (fator 0), nada muda.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::Vertex;

/// centro do desenho 2D (em NDC) além do qual ele gruda na borda daquele lado; 1/3 partia a roda de ações da batalha
/// (rótulo "ハンマー" ficava no centro e o botão Y ia para a direita), 0,15 mantém a roda inteira na direita
const LIMIAR_CENTRO: f32 = 0.15;

static FATOR: AtomicU32 = AtomicU32::new(0);
static DIAG: AtomicUsize = AtomicUsize::new(0);
/// regra de 2D: 0 = âncora pelo centro do desenho, 1 = não mexe no 2D (só o 3D muda)
static REGRA_2D: AtomicU32 = AtomicU32::new(0);

/// liga com a proporção pedida (ex.: 16.0 / 9.0); 0 ou menos desliga
pub fn set_aspect(aspect: f32) {
    let s = if aspect > 0.0 { (400.0 / 240.0) / aspect } else { 0.0 };
    FATOR.store(if s > 0.0 && s < 1.0 { s.to_bits() } else { 0 }, Ordering::Relaxed);
}

/// o fator de compressão horizontal, none quando desligado
pub fn factor() -> Option<f32> {
    match FATOR.load(Ordering::Relaxed) {
        0 => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// regra para o 2D, ver REGRA_2D
pub fn set_rule_2d(rule: u32) {
    REGRA_2D.store(rule, Ordering::Relaxed);
}

/// imprime no stderr os próximos n desenhos da tela de cima (diagnóstico)
pub fn diagnose(n: usize) {
    DIAG.store(n, Ordering::Relaxed);
}

/// a transformação de um desenho, no eixo y do clip: y' = s*y + deslocamento*w
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Squeeze {
    pub scale: f32,
    pub offset: f32,
}

/// é a tela de cima girada (viewport 240 x 400)
fn top_screen(viewport: (f32, f32, f32, f32)) -> bool {
    (viewport.2 - 240.0).abs() < 0.5 && (viewport.3 - 400.0).abs() < 0.5
}

/// como comprimir este desenho, none para deixar como está
pub(super) fn squeeze(shaded: &[Vertex], viewport: (f32, f32, f32, f32)) -> Option<Squeeze> {
    let s = factor()?;
    if shaded.is_empty() || !top_screen(viewport) {
        return None;
    }
    let ortho = shaded.iter().all(|v| (v.clip[3] - 1.0).abs() < 1e-4);
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    let (mut xlo, mut xhi) = (f32::MAX, f32::MIN);
    for v in shaded {
        if v.clip[3].abs() > 1e-8 {
            let y = v.clip[1] / v.clip[3];
            let x = v.clip[0] / v.clip[3];
            lo = lo.min(y);
            hi = hi.max(y);
            xlo = xlo.min(x);
            xhi = xhi.max(x);
        }
    }
    let rule = REGRA_2D.load(Ordering::Relaxed);
    let (anchor, kind) = if !ortho {
        (Some(0.0), "3d")
    } else if rule == 1 {
        (None, "2d-intocado")
    } else if lo <= -0.97 && hi >= 0.97 {
        (None, "2d-largura-toda")
    } else {
        let c = (lo + hi) * 0.5;
        (Some(if c < -LIMIAR_CENTRO { -1.0 } else if c > LIMIAR_CENTRO { 1.0 } else { 0.0 }), "2d")
    };
    if DIAG.load(Ordering::Relaxed) > 0 {
        DIAG.fetch_sub(1, Ordering::Relaxed);
        eprintln!(
            "[W] {kind} vertices={} y(horiz)=[{lo:.3},{hi:.3}] x(vert)=[{xlo:.3},{xhi:.3}] w0={:.3} ancora={anchor:?}",
            shaded.len(),
            shaded[0].clip[3]
        );
    }
    anchor.map(|a| Squeeze { scale: s, offset: a * (1.0 - s) })
}

/// aplica a compressão a uma cópia dos vértices
pub(super) fn apply(shaded: &[Vertex], sq: Squeeze) -> Vec<Vertex> {
    shaded
        .iter()
        .map(|v| {
            let mut v = *v;
            v.clip[1] = sq.scale * v.clip[1] + sq.offset * v.clip[3];
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ancora_leva_a_borda_para_a_borda() {
        let s = 0.9375f32;
        let sq = Squeeze { scale: s, offset: 1.0 * (1.0 - s) };
        // a borda direita (1) continua em 1, o centro anda para a direita
        assert!((sq.scale * 1.0 + sq.offset - 1.0).abs() < 1e-6);
        assert!((sq.scale * 0.0 + sq.offset - 0.0625).abs() < 1e-6);
    }
}
