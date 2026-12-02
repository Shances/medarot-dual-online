//! Fonte bitmap 8x16 própria com suporte completo ao português (acentos, cedilha e símbolos de UI).
//! Gera um atlas RGBA único (com 1 px de folga transparente por célula) usado tanto pelo `Overlay`
//! Vulkan quanto pela composição RGBA em CPU (`--dump-apresentado` e `--capturas`).

use std::sync::OnceLock;

pub const LARGURA_GLIFO: u32 = 8;
pub const ALTURA_GLIFO: u32 = 16;
pub const AVANCO_GLIFO: f32 = 8.0;

const CELULA_W: u32 = LARGURA_GLIFO + 2; // 10 px (1 px de margem em cada lado)
const CELULA_H: u32 = ALTURA_GLIFO + 2; // 18 px
const COLUNAS_ATLAS: u32 = 16;
const LINHAS_ATLAS: u32 = 12; // 192 slots suficientes para ASCII + português + ícones
pub const ATLAS_W: u32 = COLUNAS_ATLAS * CELULA_W; // 160
pub const ATLAS_H: u32 = LINHAS_ATLAS * CELULA_H; // 216

/// Símbolos especiais para setas e marcadores na interface.
pub const CHAR_SETA_ESQ: char = '◄';
pub const CHAR_SETA_DIR: char = '►';
pub const CHAR_PONTO: char = '•';

pub struct AtlasFonte {
    /// RGBA pré-multiplicado (branco opaco = [255,255,255,255], transparente = [0,0,0,0]).
    pub pixels: Vec<u8>,
}

static ATLAS: OnceLock<AtlasFonte> = OnceLock::new();

pub fn atlas() -> &'static AtlasFonte {
    ATLAS.get_or_init(construir_atlas)
}

/// Coordenadas UV `[u0, v0, u1, v1]` do caractere no atlas.
pub fn uv_char(ch: char) -> [f32; 4] {
    let idx = indice_glifo(ch) as u32;
    let col = idx % COLUNAS_ATLAS;
    let lin = idx / COLUNAS_ATLAS;
    let x0 = (col * CELULA_W + 1) as f32 / ATLAS_W as f32;
    let y0 = (lin * CELULA_H + 1) as f32 / ATLAS_H as f32;
    let x1 = (col * CELULA_W + 1 + LARGURA_GLIFO) as f32 / ATLAS_W as f32;
    let y1 = (lin * CELULA_H + 1 + ALTURA_GLIFO) as f32 / ATLAS_H as f32;
    [x0, y0, x1, y1]
}

/// Largura em pixels de uma linha de texto na escala dada.
pub fn largura_texto(texto: &str, escala: f32) -> f32 {
    texto.chars().count() as f32 * AVANCO_GLIFO * escala
}

/// Amostra a cobertura alfa (0.0..=1.0) de um ponto normalizado `(u, v)` em `0..1` dentro de um glifo.
pub fn amostrar_glifo(ch: char, u: f32, v: f32, suave: bool) -> f32 {
    let bits = bitmap_glifo(indice_glifo(ch));
    if !suave {
        let gx = ((u * LARGURA_GLIFO as f32).floor() as i32).clamp(0, LARGURA_GLIFO as i32 - 1) as usize;
        let gy = ((v * ALTURA_GLIFO as f32).floor() as i32).clamp(0, ALTURA_GLIFO as i32 - 1) as usize;
        return if (bits[gy] >> (7 - gx)) & 1 != 0 { 1.0 } else { 0.0 };
    }
    // Amostragem bilinear para escalas reduzidas (< 1.0) em capturas pequenas
    let fx = (u * LARGURA_GLIFO as f32 - 0.5).clamp(0.0, (LARGURA_GLIFO - 1) as f32);
    let fy = (v * ALTURA_GLIFO as f32 - 0.5).clamp(0.0, (ALTURA_GLIFO - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(LARGURA_GLIFO as usize - 1);
    let y1 = (y0 + 1).min(ALTURA_GLIFO as usize - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let px = |x: usize, y: usize| -> f32 {
        if (bits[y] >> (7 - x)) & 1 != 0 { 1.0 } else { 0.0 }
    };
    let a = px(x0, y0) * (1.0 - tx) + px(x1, y0) * tx;
    let b = px(x0, y1) * (1.0 - tx) + px(x1, y1) * tx;
    a * (1.0 - ty) + b * ty
}

const EXTRAS: &[char] = &[
    'Á', 'À', 'Â', 'Ã', 'Ä', 'É', 'È', 'Ê', 'Ë', 'Í', 'Ì', 'Î', 'Ï',
    'Ó', 'Ò', 'Ô', 'Õ', 'Ö', 'Ú', 'Ù', 'Û', 'Ü', 'Ç', 'Ñ',
    'á', 'à', 'â', 'ã', 'ä', 'é', 'è', 'ê', 'ë', 'í', 'ì', 'î', 'ï',
    'ó', 'ò', 'ô', 'õ', 'ö', 'ú', 'ù', 'û', 'ü', 'ç', 'ñ',
    'º', 'ª', '°', '•', '◄', '►', '▲', '▼', '—', '–',
];

fn indice_glifo(ch: char) -> usize {
    let c = ch as u32;
    if (0x20..=0x7E).contains(&c) {
        return (c - 0x20) as usize;
    }
    if let Some(pos) = EXTRAS.iter().position(|&x| x == ch) {
        return 95 + pos;
    }
    // Caractere desconhecido cai em '?'
    (b'?' - 0x20) as usize
}

fn construir_atlas() -> AtlasFonte {
    let mut pixels = vec![0u8; (ATLAS_W * ATLAS_H * 4) as usize];
    let total = 95 + EXTRAS.len();
    for idx in 0..total {
        let bits = bitmap_glifo(idx);
        let col = (idx as u32) % COLUNAS_ATLAS;
        let lin = (idx as u32) / COLUNAS_ATLAS;
        let ox = col * CELULA_W + 1;
        let oy = lin * CELULA_H + 1;
        for (ry, &linha) in bits.iter().enumerate() {
            for rx in 0..8u32 {
                if (linha >> (7 - rx)) & 1 != 0 {
                    let p = (((oy + ry as u32) * ATLAS_W + (ox + rx)) * 4) as usize;
                    pixels[p..p + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
    }
    AtlasFonte { pixels }
}

#[derive(Clone, Copy)]
enum Acento {
    Agudo,
    Grave,
    Circunflexo,
    Til,
    Trema,
    Cedilha,
}

fn aplicar_acento(mut base: [u8; 16], acento: Acento, maiuscula: bool) -> [u8; 16] {
    match acento {
        Acento::Cedilha => {
            base[13] |= 0b0001_1000;
            base[14] |= 0b0000_1100;
            base[15] |= 0b0011_1000;
        }
        _ => {
            let topo = if maiuscula { 0 } else { 3 };
            let (r0, r1) = match acento {
                Acento::Agudo => (0b0000_1100, 0b0001_1000),
                Acento::Grave => (0b0011_0000, 0b0001_1000),
                Acento::Circunflexo => (0b0001_1000, 0b0011_1100 & 0b0110_0110),
                Acento::Til => (0b0011_0010, 0b0100_1100),
                Acento::Trema => (0b0000_0000, 0b0010_0100),
                Acento::Cedilha => unreachable!(),
            };
            base[topo] |= r0;
            base[topo + 1] |= r1;
        }
    }
    base
}

fn bitmap_glifo(idx: usize) -> [u8; 16] {
    if idx < 95 {
        return bitmap_ascii((idx as u8) + 0x20);
    }
    let ch = EXTRAS[idx - 95];
    let i_sem_ponto: [u8; 16] = [
        0, 0, 0, 0, 0, 0,
        0b0011_1000,
        0b0001_1000,
        0b0001_1000,
        0b0001_1000,
        0b0001_1000,
        0b0001_1000,
        0b0011_1100,
        0, 0, 0,
    ];
    match ch {
        'Á' => aplicar_acento(bitmap_ascii(b'A'), Acento::Agudo, true),
        'À' => aplicar_acento(bitmap_ascii(b'A'), Acento::Grave, true),
        'Â' => aplicar_acento(bitmap_ascii(b'A'), Acento::Circunflexo, true),
        'Ã' => aplicar_acento(bitmap_ascii(b'A'), Acento::Til, true),
        'Ä' => aplicar_acento(bitmap_ascii(b'A'), Acento::Trema, true),
        'É' => aplicar_acento(bitmap_ascii(b'E'), Acento::Agudo, true),
        'È' => aplicar_acento(bitmap_ascii(b'E'), Acento::Grave, true),
        'Ê' => aplicar_acento(bitmap_ascii(b'E'), Acento::Circunflexo, true),
        'Ë' => aplicar_acento(bitmap_ascii(b'E'), Acento::Trema, true),
        'Í' => aplicar_acento(bitmap_ascii(b'I'), Acento::Agudo, true),
        'Ì' => aplicar_acento(bitmap_ascii(b'I'), Acento::Grave, true),
        'Î' => aplicar_acento(bitmap_ascii(b'I'), Acento::Circunflexo, true),
        'Ï' => aplicar_acento(bitmap_ascii(b'I'), Acento::Trema, true),
        'Ó' => aplicar_acento(bitmap_ascii(b'O'), Acento::Agudo, true),
        'Ò' => aplicar_acento(bitmap_ascii(b'O'), Acento::Grave, true),
        'Ô' => aplicar_acento(bitmap_ascii(b'O'), Acento::Circunflexo, true),
        'Õ' => aplicar_acento(bitmap_ascii(b'O'), Acento::Til, true),
        'Ö' => aplicar_acento(bitmap_ascii(b'O'), Acento::Trema, true),
        'Ú' => aplicar_acento(bitmap_ascii(b'U'), Acento::Agudo, true),
        'Ù' => aplicar_acento(bitmap_ascii(b'U'), Acento::Grave, true),
        'Û' => aplicar_acento(bitmap_ascii(b'U'), Acento::Circunflexo, true),
        'Ü' => aplicar_acento(bitmap_ascii(b'U'), Acento::Trema, true),
        'Ç' => aplicar_acento(bitmap_ascii(b'C'), Acento::Cedilha, true),
        'Ñ' => aplicar_acento(bitmap_ascii(b'N'), Acento::Til, true),

        'á' => aplicar_acento(bitmap_ascii(b'a'), Acento::Agudo, false),
        'à' => aplicar_acento(bitmap_ascii(b'a'), Acento::Grave, false),
        'â' => aplicar_acento(bitmap_ascii(b'a'), Acento::Circunflexo, false),
        'ã' => aplicar_acento(bitmap_ascii(b'a'), Acento::Til, false),
        'ä' => aplicar_acento(bitmap_ascii(b'a'), Acento::Trema, false),
        'é' => aplicar_acento(bitmap_ascii(b'e'), Acento::Agudo, false),
        'è' => aplicar_acento(bitmap_ascii(b'e'), Acento::Grave, false),
        'ê' => aplicar_acento(bitmap_ascii(b'e'), Acento::Circunflexo, false),
        'ë' => aplicar_acento(bitmap_ascii(b'e'), Acento::Trema, false),
        'í' => aplicar_acento(i_sem_ponto, Acento::Agudo, false),
        'ì' => aplicar_acento(i_sem_ponto, Acento::Grave, false),
        'î' => aplicar_acento(i_sem_ponto, Acento::Circunflexo, false),
        'ï' => aplicar_acento(i_sem_ponto, Acento::Trema, false),
        'ó' => aplicar_acento(bitmap_ascii(b'o'), Acento::Agudo, false),
        'ò' => aplicar_acento(bitmap_ascii(b'o'), Acento::Grave, false),
        'ô' => aplicar_acento(bitmap_ascii(b'o'), Acento::Circunflexo, false),
        'õ' => aplicar_acento(bitmap_ascii(b'o'), Acento::Til, false),
        'ö' => aplicar_acento(bitmap_ascii(b'o'), Acento::Trema, false),
        'ú' => aplicar_acento(bitmap_ascii(b'u'), Acento::Agudo, false),
        'ù' => aplicar_acento(bitmap_ascii(b'u'), Acento::Grave, false),
        'û' => aplicar_acento(bitmap_ascii(b'u'), Acento::Circunflexo, false),
        'ü' => aplicar_acento(bitmap_ascii(b'u'), Acento::Trema, false),
        'ç' => aplicar_acento(bitmap_ascii(b'c'), Acento::Cedilha, false),
        'ñ' => aplicar_acento(bitmap_ascii(b'n'), Acento::Til, false),

        '°' => [0, 0, 0x38, 0x44, 0x44, 0x38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        'º' => [0, 0, 0x38, 0x44, 0x38, 0, 0x7C, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        'ª' => [0, 0, 0x38, 0x4C, 0x3C, 0, 0x7C, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        '•' => [0, 0, 0, 0, 0, 0, 0x18, 0x3C, 0x3C, 0x18, 0, 0, 0, 0, 0, 0],
        '◄' => [0, 0, 0, 0, 0x08, 0x18, 0x38, 0x78, 0x78, 0x38, 0x18, 0x08, 0, 0, 0, 0],
        '►' => [0, 0, 0, 0, 0x20, 0x30, 0x38, 0x3C, 0x3C, 0x38, 0x30, 0x20, 0, 0, 0, 0],
        '▲' => [0, 0, 0, 0, 0, 0x18, 0x3C, 0x7E, 0xFF, 0, 0, 0, 0, 0, 0, 0],
        '▼' => [0, 0, 0, 0, 0, 0, 0xFF, 0x7E, 0x3C, 0x18, 0, 0, 0, 0, 0, 0],
        '—' | '–' => [0, 0, 0, 0, 0, 0, 0, 0, 0x7E, 0x7E, 0, 0, 0, 0, 0, 0],
        _ => bitmap_ascii(b'?'),
    }
}

/// Glifos ASCII 8x16 com maiúsculas nas linhas 3..=12 e minúsculas nas linhas 6..=12.
fn bitmap_ascii(b: u8) -> [u8; 16] {
    match b {
        b' ' => [0; 16],
        b'!' => [0, 0, 0, 0x18, 0x3C, 0x3C, 0x3C, 0x18, 0x18, 0, 0x18, 0x18, 0, 0, 0, 0],
        b'"' => [0, 0, 0x66, 0x66, 0x24, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        b'#' => [0, 0, 0, 0x24, 0x24, 0x7E, 0x24, 0x24, 0x7E, 0x24, 0x24, 0, 0, 0, 0, 0],
        b'$' => [0, 0, 0x18, 0x3E, 0x60, 0x60, 0x3C, 0x06, 0x06, 0x7C, 0x18, 0, 0, 0, 0, 0],
        b'%' => [0, 0, 0, 0x62, 0x66, 0x0C, 0x18, 0x30, 0x66, 0x46, 0, 0, 0, 0, 0, 0],
        b'&' => [0, 0, 0, 0x38, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0x76, 0, 0, 0, 0, 0, 0],
        b'\'' => [0, 0, 0x18, 0x18, 0x30, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        b'(' => [0, 0, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x18, 0x0C, 0, 0, 0, 0],
        b')' => [0, 0, 0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0, 0, 0, 0],
        b'*' => [0, 0, 0, 0, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0, 0, 0, 0, 0, 0, 0],
        b'+' => [0, 0, 0, 0, 0, 0x18, 0x18, 0x7E, 0x18, 0x18, 0, 0, 0, 0, 0, 0],
        b',' => [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x18, 0x18, 0x18, 0x30, 0, 0],
        b'-' => [0, 0, 0, 0, 0, 0, 0, 0, 0x7E, 0, 0, 0, 0, 0, 0, 0],
        b'.' => [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x18, 0x18, 0, 0, 0],
        b'/' => [0, 0, 0, 0x06, 0x0C, 0x0C, 0x18, 0x30, 0x30, 0x60, 0x60, 0xC0, 0, 0, 0, 0],
        b'0' => [0, 0, 0, 0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x66, 0x66, 0x3C, 0, 0, 0, 0],
        b'1' => [0, 0, 0, 0x18, 0x38, 0x78, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0, 0, 0, 0],
        b'2' => [0, 0, 0, 0x3C, 0x66, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x66, 0x7E, 0, 0, 0, 0],
        b'3' => [0, 0, 0, 0x3C, 0x66, 0x06, 0x06, 0x1C, 0x06, 0x06, 0x66, 0x3C, 0, 0, 0, 0],
        b'4' => [0, 0, 0, 0x0C, 0x1C, 0x3C, 0x6C, 0xCC, 0xFE, 0x0C, 0x0C, 0x1E, 0, 0, 0, 0],
        b'5' => [0, 0, 0, 0x7E, 0x60, 0x60, 0x7C, 0x06, 0x06, 0x06, 0x66, 0x3C, 0, 0, 0, 0],
        b'6' => [0, 0, 0, 0x38, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x3C, 0, 0, 0, 0],
        b'7' => [0, 0, 0, 0x7E, 0x66, 0x06, 0x0C, 0x18, 0x18, 0x30, 0x30, 0x30, 0, 0, 0, 0],
        b'8' => [0, 0, 0, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0, 0, 0, 0],
        b'9' => [0, 0, 0, 0x3C, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x0C, 0x38, 0, 0, 0, 0],
        b':' => [0, 0, 0, 0, 0, 0, 0x18, 0x18, 0, 0, 0x18, 0x18, 0, 0, 0, 0],
        b';' => [0, 0, 0, 0, 0, 0, 0x18, 0x18, 0, 0, 0x18, 0x18, 0x18, 0x30, 0, 0],
        b'<' => [0, 0, 0, 0, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x06, 0, 0, 0],
        b'=' => [0, 0, 0, 0, 0, 0, 0x7E, 0, 0, 0x7E, 0, 0, 0, 0, 0, 0],
        b'>' => [0, 0, 0, 0, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x60, 0, 0, 0],
        b'?' => [0, 0, 0, 0x3C, 0x66, 0x06, 0x0C, 0x18, 0x18, 0, 0x18, 0x18, 0, 0, 0, 0],
        b'@' => [0, 0, 0, 0x3C, 0x66, 0x6E, 0x6E, 0x6E, 0x60, 0x62, 0x3C, 0, 0, 0, 0, 0],
        b'A' => [0, 0, 0, 0x18, 0x3C, 0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'B' => [0, 0, 0, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0, 0, 0, 0],
        b'C' => [0, 0, 0, 0x3C, 0x66, 0x60, 0x60, 0x60, 0x60, 0x60, 0x66, 0x3C, 0, 0, 0, 0],
        b'D' => [0, 0, 0, 0x78, 0x6C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x6C, 0x78, 0, 0, 0, 0],
        b'E' => [0, 0, 0, 0x7E, 0x60, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x7E, 0, 0, 0, 0],
        b'F' => [0, 0, 0, 0x7E, 0x60, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x60, 0, 0, 0, 0],
        b'G' => [0, 0, 0, 0x3C, 0x66, 0x60, 0x60, 0x6E, 0x66, 0x66, 0x66, 0x3E, 0, 0, 0, 0],
        b'H' => [0, 0, 0, 0x66, 0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'I' => [0, 0, 0, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0, 0, 0, 0],
        b'J' => [0, 0, 0, 0x1E, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0, 0, 0, 0],
        b'K' => [0, 0, 0, 0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'L' => [0, 0, 0, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0, 0, 0, 0],
        b'M' => [0, 0, 0, 0xC6, 0xEE, 0xFE, 0xD6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0, 0, 0, 0],
        b'N' => [0, 0, 0, 0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'O' => [0, 0, 0, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0, 0, 0, 0],
        b'P' => [0, 0, 0, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x60, 0, 0, 0, 0],
        b'Q' => [0, 0, 0, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0, 0, 0, 0],
        b'R' => [0, 0, 0, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'S' => [0, 0, 0, 0x3C, 0x66, 0x60, 0x38, 0x0C, 0x06, 0x06, 0x66, 0x3C, 0, 0, 0, 0],
        b'T' => [0, 0, 0, 0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0, 0, 0, 0],
        b'U' => [0, 0, 0, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0, 0, 0, 0],
        b'V' => [0, 0, 0, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x3C, 0x18, 0, 0, 0, 0],
        b'W' => [0, 0, 0, 0xC6, 0xC6, 0xC6, 0xC6, 0xD6, 0xFE, 0xEE, 0xC6, 0x82, 0, 0, 0, 0],
        b'X' => [0, 0, 0, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x3C, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'Y' => [0, 0, 0, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0, 0, 0, 0],
        b'Z' => [0, 0, 0, 0x7E, 0x06, 0x0C, 0x18, 0x18, 0x30, 0x60, 0x60, 0x7E, 0, 0, 0, 0],
        b'[' => [0, 0, 0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0, 0, 0, 0],
        b'\\' => [0, 0, 0, 0xC0, 0x60, 0x60, 0x30, 0x18, 0x18, 0x0C, 0x0C, 0x06, 0, 0, 0, 0],
        b']' => [0, 0, 0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0, 0, 0, 0],
        b'^' => [0, 0, 0x18, 0x3C, 0x66, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        b'_' => [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0, 0, 0],
        b'`' => [0, 0, 0x30, 0x18, 0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        b'a' => [0, 0, 0, 0, 0, 0, 0x3C, 0x06, 0x3E, 0x66, 0x66, 0x3E, 0, 0, 0, 0],
        b'b' => [0, 0, 0, 0x60, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0, 0, 0, 0],
        b'c' => [0, 0, 0, 0, 0, 0, 0x3C, 0x66, 0x60, 0x60, 0x66, 0x3C, 0, 0, 0, 0],
        b'd' => [0, 0, 0, 0x06, 0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x3E, 0, 0, 0, 0],
        b'e' => [0, 0, 0, 0, 0, 0, 0x3C, 0x66, 0x7E, 0x60, 0x66, 0x3C, 0, 0, 0, 0],
        b'f' => [0, 0, 0, 0x1C, 0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x30, 0, 0, 0, 0],
        b'g' => [0, 0, 0, 0, 0, 0, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x66, 0x3C, 0],
        b'h' => [0, 0, 0, 0x60, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'i' => [0, 0, 0, 0x18, 0x18, 0, 0x38, 0x18, 0x18, 0x18, 0x18, 0x3C, 0, 0, 0, 0],
        b'j' => [0, 0, 0, 0x0C, 0x0C, 0, 0x1C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0],
        b'k' => [0, 0, 0, 0x60, 0x60, 0x66, 0x6C, 0x78, 0x78, 0x6C, 0x66, 0x66, 0, 0, 0, 0],
        b'l' => [0, 0, 0, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0, 0, 0, 0],
        b'm' => [0, 0, 0, 0, 0, 0, 0xEC, 0xFE, 0xD6, 0xD6, 0xD6, 0xC6, 0, 0, 0, 0],
        b'n' => [0, 0, 0, 0, 0, 0, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0, 0, 0, 0],
        b'o' => [0, 0, 0, 0, 0, 0, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x3C, 0, 0, 0, 0],
        b'p' => [0, 0, 0, 0, 0, 0, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0],
        b'q' => [0, 0, 0, 0, 0, 0, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x06, 0],
        b'r' => [0, 0, 0, 0, 0, 0, 0x6E, 0x76, 0x60, 0x60, 0x60, 0x60, 0, 0, 0, 0],
        b's' => [0, 0, 0, 0, 0, 0, 0x3E, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0, 0, 0, 0],
        b't' => [0, 0, 0, 0x30, 0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x36, 0x1C, 0, 0, 0, 0],
        b'u' => [0, 0, 0, 0, 0, 0, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3E, 0, 0, 0, 0],
        b'v' => [0, 0, 0, 0, 0, 0, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0, 0, 0, 0],
        b'w' => [0, 0, 0, 0, 0, 0, 0xC6, 0xC6, 0xD6, 0xD6, 0xFE, 0x6C, 0, 0, 0, 0],
        b'x' => [0, 0, 0, 0, 0, 0, 0x66, 0x3C, 0x18, 0x18, 0x3C, 0x66, 0, 0, 0, 0],
        b'y' => [0, 0, 0, 0, 0, 0, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x66, 0x3C, 0],
        b'z' => [0, 0, 0, 0, 0, 0, 0x7E, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0, 0, 0, 0],
        b'{' => [0, 0, 0x0E, 0x18, 0x18, 0x18, 0x70, 0x18, 0x18, 0x18, 0x18, 0x0E, 0, 0, 0, 0],
        b'|' => [0, 0, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0, 0, 0, 0],
        b'}' => [0, 0, 0x70, 0x18, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x18, 0x18, 0x70, 0, 0, 0, 0],
        b'~' => [0, 0, 0, 0, 0, 0, 0x62, 0x9E, 0, 0, 0, 0, 0, 0, 0, 0],
        _ => [0, 0, 0, 0x3C, 0x66, 0x06, 0x0C, 0x18, 0x18, 0, 0x18, 0x18, 0, 0, 0, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glifos_portugues_tem_pixels_e_nao_colidem_com_interrogacao() {
        let q = indice_glifo('?');
        for ch in "OPÇÕES Resolução próxima nítido única Interpolação Não sessão será ◄►•".chars() {
            if ch == ' ' {
                continue;
            }
            let idx = indice_glifo(ch);
            assert_ne!(idx, q, "caractere '{ch}' caiu em '?'");
            let bits = bitmap_glifo(idx);
            assert!(bits.iter().any(|&b| b != 0), "glifo '{ch}' vazio");
        }
        let at = atlas();
        assert_eq!(at.pixels.len(), (ATLAS_W * ATLAS_H * 4) as usize);
    }
}
