//! y2r:u: hardware de conversão de quadros de vídeo YUV para imagens RGB (ref/y2r_zakuro.rs:1-574).
//! Títulos executam vídeos através deste serviço (ex: MedarotOpening.moflex).
//! A conversão ocorre assim que solicitada e sinaliza o evento de conclusão.
//! A aritmética de conversão e parâmetros foram derivados das especificações do hardware do 3DS / Citra.

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::{ObjectId, ResetType};

/// Coeficientes das quatro conversões padrão: ITU-R BT.601 e ITU-R BT.709, full range e scaled (ref/y2r_zakuro.rs:9-15)
pub const STANDARD: [[i32; 8]; 4] = [
    [0x100, 0x166, 0xB6, 0x58, 0x1C5, -0x166F, 0x10EE, -0x1C5B],
    [0x100, 0x193, 0x77, 0x2F, 0x1DB, -0x1933, 0xA7C, -0x1D51],
    [0x12A, 0x198, 0xD0, 0x64, 0x204, -0x1BDE, 0x10F2, -0x229B],
    [0x12A, 0x1CA, 0x88, 0x36, 0x21C, -0x1F04, 0x99C, -0x2421],
];

/// Buffer de entrada/saída: lido ou escrito em blocos de `transfer` bytes pulando `gap` bytes após cada bloco
#[derive(Debug, Clone, Copy, Default)]
pub struct Buffer {
    pub address: u32,
    pub transfer: u16,
    pub gap: u16,
}

pub struct Y2rState {
    pub input_format: u32,
    pub output_format: u32,
    pub rotation: u32,
    /// Saída em blocos 8x8 (tiled), formato nativo de texturas da PICA200
    pub tiled: bool,
    pub line_width: u32,
    pub lines: u32,
    pub coefficients: [i32; 8],
    pub standard: u32,
    pub alpha: u32,
    pub dithering: [u32; 3],
    pub end_interrupt: bool,
    pub y: Buffer,
    pub u: Buffer,
    pub v: Buffer,
    pub yuyv: Buffer,
    pub output: Buffer,
    /// Evento sinalizado ao término de cada conversão
    pub event: Option<ObjectId>,
    pub scratch: Scratch,
}

/// Buffers temporários reutilizados entre conversões de quadros para evitar alocações constantes
#[derive(Default)]
pub struct Scratch {
    /// Amostras reunidas (Y, U, V ou fluxo intercalado YUYV no primeiro elemento)
    pub planes: [Vec<u8>; 3],
    /// Amostras de uma unidade de transferência
    pub piece: Vec<u8>,
    /// Linha YUYV separada em componentes Y, U e V
    pub line: [Vec<u8>; 3],
    /// Termos de croma da linha (vermelho, verde e azul), um por pixel
    pub chroma: [Vec<i32>; 3],
    /// Oito linhas de pixels no formato de saída
    pub pixels: Vec<u32>,
    /// Imagem convertida pronta para gravação no buffer de saída
    pub out: Vec<u8>,
}

impl Default for Y2rState {
    fn default() -> Self {
        Y2rState {
            input_format: 0,
            output_format: 0,
            rotation: 0,
            tiled: false,
            line_width: 0,
            lines: 0,
            coefficients: STANDARD[0],
            standard: 0,
            alpha: 0xFF,
            dithering: [0; 3],
            end_interrupt: false,
            y: Buffer::default(),
            u: Buffer::default(),
            v: Buffer::default(),
            yuyv: Buffer::default(),
            output: Buffer::default(),
            event: None,
            scratch: Scratch::default(),
        }
    }
}

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    let word = |emu: &mut Emu, index: u32| buffer.get(&mut emu.mem, index);
    let reply = |emu: &mut Emu, values: &[u32]| buffer.reply(&mut emu.mem, command, values);

    match command {
        // SetInputFormat / GetInputFormat
        0x0001 => {
            state(emu).input_format = word(emu, 1) & 0xFF;
            reply(emu, &[]);
        }
        0x0002 => {
            let value = state(emu).input_format;
            reply(emu, &[value]);
        }
        // SetOutputFormat / GetOutputFormat
        0x0003 => {
            state(emu).output_format = word(emu, 1) & 0xFF;
            reply(emu, &[]);
        }
        0x0004 => {
            let value = state(emu).output_format;
            reply(emu, &[value]);
        }
        // SetRotation / GetRotation
        0x0005 => {
            state(emu).rotation = word(emu, 1) & 0xFF;
            reply(emu, &[]);
        }
        0x0006 => {
            let value = state(emu).rotation;
            reply(emu, &[value]);
        }
        // SetBlockAlignment / GetBlockAlignment
        0x0007 => {
            state(emu).tiled = word(emu, 1) & 0xFF != 0;
            reply(emu, &[]);
        }
        0x0008 => {
            let value = state(emu).tiled as u32;
            reply(emu, &[value]);
        }
        // SetSpacialDithering / SetTemporalDithering and getters
        0x0009 | 0x000B => {
            let idx = (command as usize - 0x0009) / 2;
            state(emu).dithering[idx] = word(emu, 1) & 0xFF;
            reply(emu, &[]);
        }
        0x000A | 0x000C => {
            let idx = (command as usize - 0x000A) / 2;
            let value = state(emu).dithering[idx];
            reply(emu, &[value]);
        }
        // SetTransferEndInterrupt / GetTransferEndInterrupt
        0x000D => {
            state(emu).end_interrupt = word(emu, 1) & 0xFF != 0;
            reply(emu, &[]);
        }
        0x000E => {
            let value = state(emu).end_interrupt as u32;
            reply(emu, &[value]);
        }
        // GetTransferEndEvent
        0x000F => {
            let object = event(emu);
            let handle = emu.kernel.handles.create(&mut emu.kernel.objects, object, "y2r:u end event");
            for (i, value) in [Header::new(command, 1, 2).0, 0, Descriptor::handles(1), handle].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // SetSendingY / U / V / YUYV (addr, image size, transfer unit, gap, process), SetReceiving
        0x0010..=0x0013 | 0x0018 => {
            let target = Buffer {
                address: word(emu, 1),
                transfer: word(emu, 3) as u16,
                gap: word(emu, 4) as u16,
            };
            let y2r = state(emu);
            match command {
                0x0010 => y2r.y = target,
                0x0011 => y2r.u = target,
                0x0012 => y2r.v = target,
                0x0013 => y2r.yuyv = target,
                _ => y2r.output = target,
            }
            reply(emu, &[]);
        }
        // IsFinishedSendingYuv / Y / U / V, IsFinishedReceiving (concluído imediatamente)
        0x0014..=0x0017 | 0x0019 => reply(emu, &[1]),
        // SetInputLineWidth / GetInputLineWidth
        0x001A => {
            state(emu).line_width = word(emu, 1) & 0xFFFF;
            reply(emu, &[]);
        }
        0x001B => {
            let value = state(emu).line_width;
            reply(emu, &[value]);
        }
        // SetInputLines / GetInputLines
        0x001C => {
            state(emu).lines = word(emu, 1) & 0xFFFF;
            reply(emu, &[]);
        }
        0x001D => {
            let value = state(emu).lines;
            reply(emu, &[value]);
        }
        // SetCoefficient (oito halfwords) / GetCoefficient
        0x001E => {
            let words = [word(emu, 1), word(emu, 2), word(emu, 3), word(emu, 4)];
            let halves: [i32; 8] = std::array::from_fn(|i| (words[i / 2] >> (16 * (i % 2))) as u16 as i16 as i32);
            state(emu).coefficients = halves;
            reply(emu, &[]);
        }
        0x001F => {
            let c = state(emu).coefficients.map(|c| c as u16 as u32);
            reply(emu, &[c[0] | (c[1] << 16), c[2] | (c[3] << 16), c[4] | (c[5] << 16), c[6] | (c[7] << 16)]);
        }
        // SetStandardCoefficient / GetStandardCoefficient(index)
        0x0020 => {
            let index = word(emu, 1) & 0xFF;
            let y2r = state(emu);
            y2r.standard = index;
            y2r.coefficients = STANDARD[index as usize % 4];
            reply(emu, &[]);
        }
        0x0021 => {
            let c = STANDARD[(word(emu, 1) & 3) as usize].map(|c| c as u16 as u32);
            reply(emu, &[c[0] | (c[1] << 16), c[2] | (c[3] << 16), c[4] | (c[5] << 16), c[6] | (c[7] << 16)]);
        }
        // SetAlpha / GetAlpha
        0x0022 => {
            state(emu).alpha = word(emu, 1) & 0xFFFF;
            reply(emu, &[]);
        }
        0x0023 => {
            let value = state(emu).alpha;
            reply(emu, &[value]);
        }
        // SetDitheringWeightParams / GetDitheringWeightParams
        0x0024 => reply(emu, &[]),
        0x0025 => reply(emu, &[0; 8]),
        // StartConversion
        0x0026 => {
            convert(emu);
            let object = event(emu);
            emu.kernel.signal_event(object);
            reply(emu, &[]);
        }
        // StopConversion, IsBusyConversion, PingProcess
        0x0027 => reply(emu, &[]),
        0x0028 => reply(emu, &[0]),
        0x002A => reply(emu, &[0]),
        // SetPackageParameter (formatos, rotação e alinhamento, largura de linha e linhas, coeficiente e alfa)
        0x0029 => {
            let (first, second, third) = (word(emu, 1), word(emu, 2), word(emu, 3));
            let y2r = state(emu);
            y2r.input_format = first & 0xFF;
            y2r.output_format = (first >> 8) & 0xFF;
            y2r.rotation = (first >> 16) & 0xFF;
            y2r.tiled = (first >> 24) & 0xFF != 0;
            y2r.line_width = second & 0xFFFF;
            y2r.lines = second >> 16;
            y2r.standard = third & 0xFF;
            y2r.coefficients = STANDARD[(third & 3) as usize];
            y2r.alpha = third >> 16;
            reply(emu, &[]);
        }
        // DriverInitialize / DriverFinalize
        0x002B | 0x002C => {
            let event = state(emu).event;
            emu.services.y2r = Y2rState { event, ..Y2rState::default() };
            reply(emu, &[]);
        }
        // GetPackageParameter
        0x002D => {
            let y2r = state(emu);
            let first = y2r.input_format | (y2r.output_format << 8) | (y2r.rotation << 16) | ((y2r.tiled as u32) << 24);
            let second = y2r.line_width | (y2r.lines << 16);
            let third = y2r.standard | (y2r.alpha << 16);
            reply(emu, &[first, second, third]);
        }
        _ => return false,
    }
    true
}

fn state(emu: &mut Emu) -> &mut Y2rState {
    &mut emu.services.y2r
}

/// Cria o evento de término na primeira requisição e retém sua referência
fn event(emu: &mut Emu) -> ObjectId {
    if let Some(object) = emu.services.y2r.event {
        return object;
    }
    let (object, _) = emu.kernel.create_event(ResetType::OneShot, "y2r:u end");
    emu.kernel.objects.add_ref(object);
    emu.services.y2r.event = Some(object);
    object
}

/// Lê `count` bytes de um buffer de entrada do guest, respeitando tamanho de transferência e vão (gap)
fn gather(emu: &mut Emu, from: Buffer, count: usize, width: usize, out: &mut Vec<u8>, piece: &mut Vec<u8>) {
    let transfer = (from.transfer as usize).max(width);
    let step = transfer as u32 + from.gap as u32;
    let mut address = from.address;
    if width == 1 {
        out.resize(count.div_ceil(transfer) * transfer, 0);
        for piece in out.chunks_exact_mut(transfer) {
            emu.mem.read_bytes(address, piece);
            address = address.wrapping_add(step);
        }
        out.truncate(count);
    } else {
        out.clear();
        piece.resize(transfer, 0);
        while out.len() < count {
            emu.mem.read_bytes(address, piece);
            out.extend(piece.iter().step_by(width).take(count - out.len()));
            address = address.wrapping_add(step);
        }
    }
}

/// Grava bytes no buffer de saída do guest, respeitando tamanho de transferência e vão (gap)
fn scatter(emu: &mut Emu, to: Buffer, bytes: &[u8]) {
    let transfer = (to.transfer as usize).max(1);
    let mut address = to.address;
    for piece in bytes.chunks(transfer) {
        emu.mem.write_bytes(address, piece);
        address = address.wrapping_add(transfer as u32 + to.gap as u32);
    }
}

/// Coeficientes e offsets da conversão matemática do hardware 3DS
#[derive(Debug, Clone, Copy)]
pub struct Terms {
    pub luma: i16,
    pub red_v: i16,
    pub green_v: i16,
    pub green_u: i16,
    pub blue_u: i16,
    pub red: i32,
    pub green: i32,
    pub blue: i32,
}

impl Terms {
    pub fn new(c: &[i32; 8]) -> Terms {
        Terms {
            luma: c[0] as i16,
            red_v: c[1] as i16,
            green_v: c[2] as i16,
            green_u: c[3] as i16,
            blue_u: c[4] as i16,
            red: (c[5] + 0x18) * 8,
            green: (c[6] + 0x18) * 8,
            blue: (c[7] + 0x18) * 8,
        }
    }

    #[inline(always)]
    pub fn luma(&self, y: u8) -> i32 {
        self.luma as i32 * y as i32
    }

    #[inline(always)]
    pub fn chroma(&self, u: u8, v: u8) -> [i32; 3] {
        let (u, v) = (u as i32, v as i32);
        [
            self.red_v as i32 * v + self.red,
            self.green - self.green_v as i32 * v - self.green_u as i32 * u,
            self.blue_u as i32 * u + self.blue,
        ]
    }
}

/// Saturação e clamp de 16 bits para canal de 8 bits
#[inline(always)]
pub fn channel(sum: i32) -> u32 {
    ((sum >> 8).clamp(i16::MIN as i32, i16::MAX as i32) as i16).clamp(0, 0xFF) as u32
}

/// Converte um pixel YUV para RGB segundo a tabela de coeficientes
pub fn rgb(c: &[i32; 8], y: u8, u: u8, v: u8) -> [u8; 3] {
    let terms = Terms::new(c);
    let luma = terms.luma(y);
    terms.chroma(u, v).map(|term| channel(luma + term) as u8)
}

/// Layout de empacotamento das amostras de entrada YUV
#[derive(Debug, Clone, Copy)]
enum Layout {
    Planar { lines_per_chroma: usize },
    Yuyv,
}

fn chroma_terms(terms: &Terms, u: &[u8], v: &[u8], chroma: &mut [Vec<i32>; 3]) {
    let [red, green, blue] = chroma;
    let pairs = u.len();
    let (v, red, green, blue) = (&v[..pairs], &mut red[..2 * pairs], &mut green[..2 * pairs], &mut blue[..2 * pairs]);
    for k in 0..pairs {
        let [r, g, b] = terms.chroma(u[k], v[k]);
        red[2 * k..2 * k + 2].fill(r);
        green[2 * k..2 * k + 2].fill(g);
        blue[2 * k..2 * k + 2].fill(b);
    }
}

#[inline(always)]
fn line_pixels(terms: &Terms, luma: &[u8], chroma: &[Vec<i32>; 3], pixels: &mut [u32], pack: impl Fn(u32, u32, u32) -> u32) {
    let width = pixels.len();
    let (luma, red, green, blue) = (&luma[..width], &chroma[0][..width], &chroma[1][..width], &chroma[2][..width]);
    for x in 0..width {
        let y = terms.luma(luma[x]);
        pixels[x] = pack(channel(y + red[x]), channel(y + green[x]), channel(y + blue[x]));
    }
}

#[inline(always)]
fn put<const BYTES: usize>(pair: &[u32; 2], out: &mut [u8]) {
    let both = pair[0] as u64 | ((pair[1] as u64) << (8 * BYTES));
    out.copy_from_slice(&both.to_le_bytes()[..2 * BYTES]);
}

fn place<const BYTES: usize>(pixels: &[u32], width: usize, rows: usize, tiled: bool, out: &mut [u8]) {
    use zakuro_gpu::format::morton_interleave;
    if !tiled {
        for (pair, out) in pixels[..rows * width].as_chunks::<2>().0.iter().zip(out[..rows * width * BYTES].chunks_exact_mut(2 * BYTES)) {
            put::<BYTES>(pair, out);
        }
    } else if rows == 8 {
        for (tile, out) in out[..8 * width * BYTES].chunks_exact_mut(64 * BYTES).enumerate() {
            for y in 0..8 {
                let pairs = pixels[y * width + tile * 8..][..8].as_chunks::<2>().0;
                for (x, pair) in (0..8).step_by(2).zip(pairs) {
                    let at = morton_interleave(x, y as u32) as usize * BYTES;
                    put::<BYTES>(pair, &mut out[at..at + 2 * BYTES]);
                }
            }
        }
    } else {
        // Último bloco incompleto com menos de 8 linhas
        for y in 0..rows {
            let pairs = pixels[y * width..][..width].as_chunks::<2>().0;
            for (x, pair) in (0..width).step_by(2).zip(pairs) {
                let at = (x / 8 * 64 + morton_interleave(x as u32, y as u32) as usize) * BYTES;
                put::<BYTES>(pair, &mut out[at..at + 2 * BYTES]);
            }
        }
    }
}

fn convert_strips<const BYTES: usize>(
    scratch: &mut Scratch,
    layout: Layout,
    terms: &Terms,
    width: usize,
    lines: usize,
    tiled: bool,
    pack: impl Fn(u32, u32, u32) -> u32 + Copy,
) {
    let Scratch { planes: [luma, chroma_u, chroma_v], line, chroma, pixels, out, .. } = scratch;
    let half = width / 2;
    out.resize(width * lines * BYTES, 0);
    pixels.resize(width * 8, 0);
    for part in chroma.iter_mut() {
        part.resize(width, 0);
    }
    let mut shared = None;
    for strip in (0..lines).step_by(8) {
        let rows = (lines - strip).min(8);
        for y in 0..rows {
            let at = strip + y;
            let luma_line = match layout {
                Layout::Planar { lines_per_chroma } => {
                    let chroma_line = at / lines_per_chroma;
                    if shared != Some(chroma_line) {
                        let (u, v) = (&chroma_u[chroma_line * half..][..half], &chroma_v[chroma_line * half..][..half]);
                        chroma_terms(terms, u, v, chroma);
                        shared = Some(chroma_line);
                    }
                    &luma[at * width..][..width]
                }
                Layout::Yuyv => {
                    let [y_line, u_line, v_line] = line;
                    y_line.resize(width, 0);
                    u_line.resize(half, 0);
                    v_line.resize(half, 0);
                    for (k, &[first, u, second, v]) in luma[at * width * 2..][..width * 2].as_chunks::<4>().0.iter().enumerate() {
                        y_line[2 * k] = first;
                        u_line[k] = u;
                        y_line[2 * k + 1] = second;
                        v_line[k] = v;
                    }
                    chroma_terms(terms, u_line, v_line, chroma);
                    &y_line[..]
                }
            };
            line_pixels(terms, luma_line, chroma, &mut pixels[y * width..][..width], pack);
        }
        place::<BYTES>(pixels, width, rows, tiled, &mut out[strip * width * BYTES..]);
    }
}

/// Executa a conversão YUV -> RGB configurada no serviço
fn convert(emu: &mut Emu) {
    let state = &emu.services.y2r;
    let (width, lines) = (state.line_width as usize, state.lines as usize);
    if width == 0 || lines == 0 || width % 8 != 0 {
        warn!("y2r: nothing to convert, {width}x{lines}");
        return;
    }
    if state.rotation != 0 {
        warn!("y2r: rotation {} is not done, the image comes out upright", state.rotation);
    }
    let (format, output_format, tiled, alpha) = (state.input_format, state.output_format, state.tiled, state.alpha as u8);
    let terms = Terms::new(&state.coefficients);
    let (y_buffer, u_buffer, v_buffer, yuyv_buffer, output) = (state.y, state.u, state.v, state.yuyv, state.output);
    let pixels = width * lines;
    let mut scratch = std::mem::take(&mut emu.services.y2r.scratch);
    let Scratch { planes: [luma, chroma_u, chroma_v], piece, .. } = &mut scratch;
    // Amostras de 16 bits mantêm apenas o byte menos significativo
    let sample = if format == 2 || format == 3 { 2 } else { 1 };
    let layout = match format {
        // 4:2:2 e 4:2:0 planar
        0 | 2 => {
            gather(emu, y_buffer, pixels, sample, luma, piece);
            gather(emu, u_buffer, pixels / 2, sample, chroma_u, piece);
            gather(emu, v_buffer, pixels / 2, sample, chroma_v, piece);
            Layout::Planar { lines_per_chroma: 1 }
        }
        1 | 3 => {
            gather(emu, y_buffer, pixels, sample, luma, piece);
            gather(emu, u_buffer, pixels / 4, sample, chroma_u, piece);
            gather(emu, v_buffer, pixels / 4, sample, chroma_v, piece);
            Layout::Planar { lines_per_chroma: 2 }
        }
        _ => {
            gather(emu, yuyv_buffer, pixels * 2, 1, luma, piece);
            Layout::Yuyv
        }
    };
    match output_format {
        // 32-bit RGBA (A primeiro na memória Little Endian, depois B, G, R)
        0 => {
            let alpha = alpha as u32;
            convert_strips::<4>(&mut scratch, layout, &terms, width, lines, tiled, |r, g, b| alpha | (b << 8) | (g << 16) | (r << 24));
        }
        // 24-bit RGB
        1 => {
            convert_strips::<3>(&mut scratch, layout, &terms, width, lines, tiled, |r, g, b| b | (g << 8) | (r << 16));
        }
        // 16-bit RGBA 5551
        2 => {
            let alpha = (alpha >= 0x80) as u32;
            convert_strips::<2>(&mut scratch, layout, &terms, width, lines, tiled, |r, g, b| ((r >> 3) << 11) | ((g >> 3) << 6) | ((b >> 3) << 1) | alpha);
        }
        // 16-bit RGB 565
        _ => {
            convert_strips::<2>(&mut scratch, layout, &terms, width, lines, tiled, |r, g, b| ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3));
        }
    };
    scatter(emu, output, &scratch.out);
    emu.services.y2r.scratch = scratch;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Teste com valores conhecidos BT.601 (Full Range, STANDARD[0]): preto, branco, cinza e cores primárias
    #[test]
    fn bt601_conversao_cores_conhecidas() {
        let c = &STANDARD[0];

        // 1. Preto (Y=0, U=128, V=128)
        let black = rgb(c, 0, 128, 128);
        assert!(black.iter().all(|&v| v <= 1), "Preto fora do limite: {black:?}");

        // 2. Branco (Y=255, U=128, V=128)
        let white = rgb(c, 255, 128, 128);
        assert!(white.iter().all(|&v| v >= 254), "Branco fora do limite: {white:?}");

        // 3. Cinza médio (Y=128, U=128, V=128)
        let grey = rgb(c, 128, 128, 128);
        assert!(grey.iter().all(|&v| (127..=129).contains(&v)), "Cinza médio fora do limite: {grey:?}");

        // 4. Vermelho puro (R=255, G=0, B=0 => Y=76, U=85, V=255 em BT.601)
        let red = rgb(c, 76, 85, 255);
        assert!(red[0] >= 240, "Vermelho R baixo: {}", red[0]);
        assert!(red[1] <= 15, "Vermelho G alto: {}", red[1]);
        assert!(red[2] <= 15, "Vermelho B alto: {}", red[2]);

        // 5. Verde puro (R=0, G=255, B=0 => Y=150, U=44, V=21 em BT.601)
        let green = rgb(c, 150, 44, 21);
        assert!(green[0] <= 15, "Verde R alto: {}", green[0]);
        assert!(green[1] >= 240, "Verde G baixo: {}", green[1]);
        assert!(green[2] <= 15, "Verde B alto: {}", green[2]);

        // 6. Azul puro (R=0, G=0, B=255 => Y=29, U=255, V=107 em BT.601)
        let blue = rgb(c, 29, 255, 107);
        assert!(blue[0] <= 15, "Azul R alto: {}", blue[0]);
        assert!(blue[1] <= 15, "Azul G alto: {}", blue[1]);
        assert!(blue[2] >= 240, "Azul B baixo: {}", blue[2]);
    }

    #[test]
    fn termos_coeficientes_padrao() {
        for (i, c) in STANDARD.iter().enumerate() {
            let terms = Terms::new(c);
            let [r, g, b] = terms.chroma(128, 128);
            let y = terms.luma(128);
            let out_r = channel(y + r);
            let out_g = channel(y + g);
            let out_b = channel(y + b);
            // Em cinza médio (128, 128, 128), todos os padrões ITU devem se manter por volta de 128
            assert!((125..=131).contains(&out_r), "Padrão {i} R: {out_r}");
            assert!((125..=131).contains(&out_g), "Padrão {i} G: {out_g}");
            assert!((125..=131).contains(&out_b), "Padrão {i} B: {out_b}");
        }
    }
}
