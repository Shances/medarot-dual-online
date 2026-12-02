//! a GPU PICA200: o `zakuro-gpu` (MIT, em vendor/) desenha por software na memória do guest.
//! Esta cola é a do Zakuro (ref/zakuro/... `GuestMemory`, `submit_command_list`, `memory_fill`, `display_transfer`,
//! `texture_copy`, `read_screen_at`), adaptada à nossa `Memory`. A GPU fala em endereços físicos; `translate` os leva ao
//! virtual que a nossa memória entende.

use zakuro_gpu::{Gpu, GpuMemory, ScreenRef, SoftwareRenderer};

use crate::memory::{Memory, FCRAM_PADDR, VRAM_PADDR, VRAM_SIZE, VRAM_VADDR};

pub struct Pica {
    pub gpu: Gpu,
    pub renderer: SoftwareRenderer,
    pub lcd_black: bool,
    pub showing: [Option<ScreenRef>; 2],
    /// experimento W: proporção da tela de cima apresentada (none = 5:3)
    pub widescreen: Option<f32>,
}

struct Guest<'a> {
    mem: &'a mut Memory,
    linear_base: u32,
}

impl Guest<'_> {
    /// o físico de um endereço virtual da VRAM ou do heap linear (ref/zakuro/lib.rs:1382)
    fn physical(&self, addr: u32) -> Option<u32> {
        if (VRAM_VADDR..VRAM_VADDR + VRAM_SIZE).contains(&addr) {
            Some(VRAM_PADDR + (addr - VRAM_VADDR))
        } else if addr >= self.linear_base && addr - self.linear_base < 0x0800_0000 {
            Some(FCRAM_PADDR + (addr - self.linear_base))
        } else {
            None
        }
    }

    /// os bytes no host, quando estão juntos (ref/zakuro/lib.rs:1395)
    fn host(&mut self, addr: u32, len: usize) -> Option<&mut [u8]> {
        let physical = self.physical(addr)?;
        let len32 = u32::try_from(len).ok()?;
        let pointer = self.mem.phys_ptr(physical, len32)?;
        // seguro: phys_ptr garante len bytes contíguos na memória física do host, e o empréstimo segue o de self
        Some(unsafe { std::slice::from_raw_parts_mut(pointer, len) })
    }
}

impl GpuMemory for Guest<'_> {
    fn read(&mut self, addr: u32, out: &mut [u8]) {
        self.mem.read_bytes(addr, out);
    }
    fn write(&mut self, addr: u32, data: &[u8]) {
        self.mem.write_bytes(addr, data);
    }
    fn slice(&mut self, addr: u32, len: usize) -> Option<&[u8]> {
        self.host(addr, len).map(|s| &*s)
    }
    fn slice_mut(&mut self, addr: u32, len: usize) -> Option<&mut [u8]> {
        self.host(addr, len)
    }
    fn translate(&self, paddr: u32) -> u32 {
        if paddr >= FCRAM_PADDR {
            self.linear_base + (paddr - FCRAM_PADDR)
        } else if (VRAM_PADDR..VRAM_PADDR + VRAM_SIZE).contains(&paddr) {
            VRAM_VADDR + (paddr - VRAM_PADDR)
        } else {
            paddr
        }
    }
}

/// endereço virtual que o jogo passou (VRAM ou heap linear) para o físico que a GPU usa (ref/zakuro/services/gsp.rs:610)
pub fn virtual_to_physical(linear_base: u32, vaddr: u32) -> u32 {
    if (VRAM_VADDR..VRAM_VADDR + VRAM_SIZE).contains(&vaddr) {
        VRAM_PADDR + (vaddr - VRAM_VADDR)
    } else if vaddr >= linear_base && vaddr - linear_base < 0x0800_0000 {
        FCRAM_PADDR + (vaddr - linear_base)
    } else {
        vaddr
    }
}

/// o contrário (ref/zakuro/services/gsp.rs:624)
pub fn physical_to_virtual(linear_base: u32, paddr: u32) -> u32 {
    if paddr >= FCRAM_PADDR {
        linear_base + (paddr - FCRAM_PADDR)
    } else if (VRAM_PADDR..VRAM_PADDR + VRAM_SIZE).contains(&paddr) {
        VRAM_VADDR + (paddr - VRAM_PADDR)
    } else {
        paddr
    }
}

impl Pica {
    pub fn new() -> Pica {
        Pica { gpu: Gpu::new(), renderer: SoftwareRenderer::default(), lcd_black: false, showing: [None, None], widescreen: None }
    }

    /// passa a desenhar na GPU do computador (Vulkan) em vez do rasterizador por software; `scale` multiplica a resolução do 3DS
    pub fn enable_vulkan(&mut self, scale: u32, program_id: u64, device: Option<std::sync::Arc<zakuro_gpu::SharedDevice>>) -> Result<String, String> {
        self.gpu.enable_hardware_renderer(scale, device, Some(program_id))
    }

    /// troca a resolução interna da GPU com o jogo rodando (escreve o que a GPU desenhou na memória e recria o renderizador)
    pub fn trocar_resolucao_vulkan(&mut self, mem: &mut Memory, linear_base: u32, scale: u32, program_id: u64, device: Option<std::sync::Arc<zakuro_gpu::SharedDevice>>) -> Result<String, String> {
        self.gpu.rescale_hardware_renderer(&mut Guest { mem, linear_base }, scale, device, Some(program_id))
    }

    /// obtém a imagem da tela diretamente na GPU (GpuScreen), sem leitura pela CPU
    pub fn gpu_screen(&mut self, mem: &mut Memory, linear_base: u32, bottom: bool, step: Option<usize>) -> Option<zakuro_gpu::GpuScreen> {
        if !self.gpu.shows_directly() {
            return None;
        }
        let now = self.screen_ref(mem, linear_base, bottom)?;
        if let Some(s) = step {
            if let Some(between) = self.gpu.between_image(now, s) {
                return Some(between);
            }
        }
        self.gpu.screen_image(now)
    }

    pub fn set_interpolation(&mut self, on: bool) -> bool {
        self.gpu.set_interpolation(on)
    }

    pub fn set_twins(&mut self, twins: bool) {
        self.gpu.set_twins(twins);
    }

    pub fn set_stat_draws(&mut self, on: bool) {
        self.gpu.set_stat_draws(on);
    }

    pub fn drain_draw_records(&mut self) -> Vec<zakuro_gpu::DrawRecord> {
        self.gpu.drain_draw_records()
    }

    pub fn frame_done(&mut self) -> Option<zakuro_gpu::Matches> {
        self.gpu.frame_done()
    }

    pub fn sem_par_twinned(&self) -> u64 {
        self.gpu.sem_par_twinned()
    }

    pub fn upright_screen_rgba(&mut self, mem: &mut Memory, linear_base: u32, bottom: bool, step: Option<usize>) -> Option<(Vec<u8>, u32, u32)> {
        let now = self.screen_ref(mem, linear_base, bottom)?;
        let (arc_pixels, scale) = self.gpu.upright_picture(now, step)?;
        let (base_w, base_h) = if bottom { (320, 240) } else { (400, 240) };
        Some(self.widen(bottom, ((*arc_pixels).clone(), base_w * scale, base_h * scale)))
    }

    /// experimento W: liga a tela de cima em `aspect` (ex.: 16/9) no rasterizador e na apresentação
    pub fn set_widescreen(&mut self, aspect: Option<f32>) {
        self.widescreen = aspect;
        zakuro_gpu::raster::widescreen::set_aspect(aspect.unwrap_or(0.0));
        // MEDAROT_W_REGRA2D=1: não mexe no 2D (só para comparar no experimento)
        let rule = std::env::var("MEDAROT_W_REGRA2D").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        zakuro_gpu::raster::widescreen::set_rule_2d(rule);
    }

    /// estica a tela de cima (já comprimida no desenho) para a proporção do widescreen; nada quando desligado
    fn widen(&self, bottom: bool, image: (Vec<u8>, u32, u32)) -> (Vec<u8>, u32, u32) {
        match self.widescreen {
            Some(aspect) if !bottom => widen_rgba(&image.0, image.1, image.2, aspect),
            _ => image,
        }
    }

    pub fn submit_list(&mut self, mem: &mut Memory, linear_base: u32, paddr: u32, size: u32) {
        static LISTAS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = LISTAS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 3 && std::env::var_os("MEDAROT_DUMP_LISTA").is_some() {
            let virt = physical_to_virtual(linear_base, paddr);
            let mut bytes = vec![0u8; size as usize];
            mem.read_bytes(virt, &mut bytes);
            let words: Vec<String> = bytes.chunks(4).map(|c| format!("{:08X}", u32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect();
            eprintln!("[LISTA #{n}] paddr 0x{paddr:08X} virtual 0x{virt:08X} tamanho {size}: {}", words.join(" "));
        }
        let mut guest = Guest { mem, linear_base };
        self.gpu.process_command_list(&mut guest, &mut self.renderer, paddr, size);
    }

    pub fn memory_fill(&mut self, mem: &mut Memory, linear_base: u32, start: u32, end: u32, value: u32, width: u32) {
        let mut guest = Guest { mem, linear_base };
        self.gpu.memory_fill(&mut guest, start, end, value, width);
    }

    pub fn display_transfer(&mut self, mem: &mut Memory, linear_base: u32, input: u32, output: u32, input_dim: u32, output_dim: u32, flags: u32) {
        let mut guest = Guest { mem, linear_base };
        self.gpu.display_transfer(&mut guest, input, output, input_dim, output_dim, flags);
    }

    pub fn texture_copy(&mut self, mem: &mut Memory, linear_base: u32, input: u32, output: u32, size: u32, input_gap: u32, output_gap: u32) {
        let mut guest = Guest { mem, linear_base };
        self.gpu.texture_copy(&mut guest, input, output, size, input_gap, output_gap);
    }

    pub fn set_framebuffer(&mut self, screen: u32, active: u32, left: u32, right: u32, stride: u32, format: u32) {
        self.gpu.set_framebuffer(screen, active, left, right, stride, format);
    }

    /// fim do quadro: o renderizador termina o que tinha pendente
    pub fn end_frame(&mut self) {
        use zakuro_gpu::Renderer;
        self.renderer.end_frame();
    }

    pub fn screen_ref(&mut self, mem: &mut Memory, linear_base: u32, bottom: bool) -> Option<ScreenRef> {
        let (width, height) = if bottom { (320u32, 240u32) } else { (400u32, 240u32) };
        let index = bottom as usize;
        let config = self.gpu.framebuffers[index];
        let address = config.address_left();
        let format = config.color_format();
        let bpp = format.bytes_per_pixel() as u32;
        let stride = if config.stride == 0 { height * bpp } else { config.stride };
        if self.lcd_black || address == 0 || !stride.is_multiple_of(bpp) || stride < height * bpp {
            return None;
        }
        let base = physical_to_virtual(linear_base, address);
        let len = (width * stride) as usize;
        let mut guest = Guest { mem, linear_base };
        if let Some(bytes) = guest.slice(base, len) {
            return self.gpu.scaled_screen(base, (height, width), stride / bpp, format, bytes);
        }
        let mut bytes = vec![0u8; len];
        mem.read_bytes(base, &mut bytes);
        self.gpu.scaled_screen(base, (height, width), stride / bpp, format, &bytes)
    }

    fn scaled_screen(&mut self, mem: &mut Memory, linear_base: u32, bottom: bool) -> Option<(Vec<u8>, u32, u32)> {
        let (width, height) = if bottom { (320u32, 240u32) } else { (400u32, 240u32) };
        let index = bottom as usize;
        let Some(now) = self.screen_ref(mem, linear_base, bottom) else {
            self.showing[index] = None;
            return None;
        };
        let show = self.showing[index].replace(now).unwrap_or(now);
        let (image, scale) = self.gpu.scaled_picture(show).or_else(|| self.gpu.scaled_picture(now))?;
        Some(((*image).clone(), width * scale, height * scale))
    }

    fn native_screen_rgba(&mut self, mem: &mut Memory, linear_base: u32, bottom: bool) -> (Vec<u8>, u32, u32) {
        let (width, height) = if bottom { (320u32, 240u32) } else { (400u32, 240u32) };
        let config = self.gpu.framebuffers[bottom as usize];
        let mut out = vec![0u8; (width * height * 4) as usize];
        let address = config.address_left();
        if self.lcd_black || address == 0 {
            return (out, width, height);
        }
        let format = config.color_format();
        let bpp = format.bytes_per_pixel() as u32;
        let stride = if config.stride == 0 { height * bpp } else { config.stride };
        let base = physical_to_virtual(linear_base, address);
        let mut source = vec![0u8; (stride * width) as usize];
        // com a GPU de hardware, a memória só recebe o desenhado quando alguém pede
        self.gpu.sync_memory(&mut Guest { mem, linear_base }, base, source.len() as u32);
        mem.read_bytes(base, &mut source);
        for x in 0..width {
            for y in 0..height {
                // coluna por coluna na memória, o painel varre de baixo para cima
                let offset = (x * stride + (height - 1 - y) * bpp) as usize;
                if offset + bpp as usize > source.len() {
                    continue;
                }
                let pixel = format.decode(&source[offset..offset + bpp as usize]);
                let dst = ((y * width + x) * 4) as usize;
                out[dst..dst + 4].copy_from_slice(&pixel);
            }
        }
        (out, width, height)
    }

    /// a tela como RGBA (Top 400x240, Bottom 320x240 escalada por `scale`), como `read_screen_scaled` do Zakuro
    pub fn screen_rgba(&mut self, mem: &mut Memory, linear_base: u32, bottom: bool) -> (Vec<u8>, u32, u32) {
        let scale = self.gpu.scale();
        if let Some(scaled) = self.scaled_screen(mem, linear_base, bottom) {
            return self.widen(bottom, scaled);
        }
        let (native, width, height) = self.native_screen_rgba(mem, linear_base, bottom);
        if scale == 1 {
            self.widen(bottom, (native, width, height))
        } else {
            self.widen(bottom, (grow(&native, width, scale), width * scale, height * scale))
        }
    }
}

impl Default for Pica {
    fn default() -> Self {
        Self::new()
    }
}

/// amplia uma imagem RGBA por repetição de pixels (vizinho mais próximo)
/// reamostra na horizontal (linear) para largura = altura * aspect
pub fn widen_rgba(pixels: &[u8], width: u32, height: u32, aspect: f32) -> (Vec<u8>, u32, u32) {
    let out_w = ((height as f32 * aspect).round() as u32).max(width);
    let mut out = vec![0u8; (out_w * height * 4) as usize];
    let ratio = width as f32 / out_w as f32;
    for x in 0..out_w {
        let fx = ((x as f32 + 0.5) * ratio - 0.5).clamp(0.0, (width - 1) as f32);
        let x0 = fx.floor() as u32;
        let x1 = (x0 + 1).min(width - 1);
        let t = fx - x0 as f32;
        for y in 0..height {
            let a = ((y * width + x0) * 4) as usize;
            let b = ((y * width + x1) * 4) as usize;
            let o = ((y * out_w + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (pixels[a + c] as f32 * (1.0 - t) + pixels[b + c] as f32 * t).round() as u8;
            }
        }
    }
    (out, out_w, height)
}

fn grow(pixels: &[u8], width: u32, scale: u32) -> Vec<u8> {
    let (width, scale) = (width as usize, scale as usize);
    let mut out = Vec::with_capacity(pixels.len() * scale * scale);
    for row in pixels.chunks_exact(width * 4) {
        let mut grown = Vec::with_capacity(row.len() * scale);
        for pixel in row.chunks_exact(4) {
            for _ in 0..scale {
                grown.extend_from_slice(pixel);
            }
        }
        for _ in 0..scale {
            out.extend_from_slice(&grown);
        }
    }
    out
}

/// grava um RGBA como PNG
pub fn save_png(path: &std::path::Path, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())
}
