//! monta o processo: abre a .so, carrega o código, mapeia memória especial, bss, pilha e cria a thread principal
//! no modelo de ref/zakuro/loader.rs (map_special_pages 283-338, map_code 341-430, map_stack 432-449)
//! diferença: sem exheader, o código inteiro vira um só mapeamento RW (os limites text/rodata/data não foram lidos)

use crate::config::Config;
use crate::emu::Emu;
use crate::memory::{
    align_up, Perm, State, AXI_PADDR, BASE_REGION_SIZE, DSP_PADDR, DSP_SIZE, DSP_VADDR, FCRAM_SIZE, PAGE_SIZE, SHARED_MEMORY_VADDR,
    SHARED_PAGE_VADDR, CONFIG_MEM_VADDR, VRAM_PADDR, VRAM_SIZE, VRAM_VADDR,
};

/// a pilha da thread principal termina onde começa a memória compartilhada (ref/zakuro/loader.rs:59-60)
pub const STACK_TOP: u32 = SHARED_MEMORY_VADDR;

pub fn load(config: Config) -> Result<Emu, String> {
    let library = recomp_abi::Library::open(&config.library).map_err(|e| format!("não abri {}: {e}", config.library.display()))?;
    info!(
        "biblioteca {}: ABI {} (este host é da {}), geração {}, {}",
        config.library.display(),
        library.abi(),
        recomp_abi::ABI,
        library.generation(),
        library.describe()
    );
    if library.abi() != recomp_abi::ABI {
        warn!("a biblioteca é da ABI {}, este host foi escrito para a {}", library.abi(), recomp_abi::ABI);
    }
    let code = std::fs::read(&config.code).map_err(|e| format!("não li {}: {e}", config.code.display()))?;
    if code.is_empty() {
        return Err(format!("{} está vazio", config.code.display()));
    }
    let romfs = crate::romfs::Romfs::open(&config.romfs).map_err(|e| format!("não abri o RomFS {}: {e}", config.romfs.display()))?;
    info!("RomFS de {}: {} arquivos, imagem de 0x{:X} bytes", config.romfs.display(), romfs.file_count(), romfs.size());

    let mut emu = Emu::new(config.clone(), library);
    emu.services.fs.romfs = Some(romfs);
    if config.audio {
        match crate::audio::Audio::open(32_728.498) {
            Ok(audio) => {
                audio.set_volume(config.volume);
                emu.audio = Some(audio);
                info!("som ligado");
            }
            Err(error) => warn!("sem som: {error}"),
        }
    }
    if let Some(path) = &config.record {
        use std::io::Write;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = std::fs::File::create(path).map_err(|e| format!("não criei {}: {e}", path.display()))?;
        let mut out = std::io::BufWriter::new(file);
        let _ = writeln!(out, "clock 0");
        emu.record = Some((out, None));
        info!("gravando a entrada em {}", path.display());
    }
    if config.wav.is_some() {
        emu.wav = Some(Vec::new());
    }
    if config.vulkan {
        match emu.pica.enable_vulkan(config.resolution, config.program_id, config.shared_device.clone()) {
            Ok(name) => {
                info!("desenhando em {name} (Vulkan, resolução {}x)", config.resolution);
                if config.interpolate {
                    let on = emu.pica.set_interpolation(true);
                    info!("interpolação de 60 FPS direta ligada: {on} (pacing gap 3)");
                }
            }
            Err(error) => warn!("Vulkan: {error}; desenhando por software"),
        }
    }
    if let Some(path) = &config.replay {
        emu.services.hid.replay = Some(crate::services::hid::Replay::open(path)?);
        info!("entrada de {}", path.display());
    }
    if let Some(path) = &config.ipc_log {
        let file = std::fs::File::create(path).map_err(|e| format!("não criei {}: {e}", path.display()))?;
        emu.ipc_log = Some(std::io::BufWriter::new(file));
    }
    if let Some(path) = &config.stat_smooth {
        use std::io::Write;
        let file = std::fs::File::create(path).map_err(|e| format!("não criei {}: {e}", path.display()))?;
        let mut writer = std::io::BufWriter::new(file);
        let _ = writeln!(writer, "quadro,vblank,draws,matched,moved,jumped,smooth,gap,fast,descartes");
        emu.stat_smooth = Some(writer);
    }
    if let Some(path) = &config.stat_tempo {
        let stat = crate::stat_tempo::StatTempo::new(path)?;
        emu.stat_tempo = Some(stat);
    }
    if config.widescreen.is_some() {
        emu.pica.set_widescreen(config.widescreen);
    }
    if let Some(path) = &config.stat_draws {
        let stat = crate::stat_draws::StatDraws::new(path)?;
        emu.stat_draws = Some(stat);
        emu.pica.set_stat_draws(true);
    }

    map_special_pages(&mut emu);

    // o código, de uma vez, lido do fim da região como o Zakuro (allocate_top)
    let base = config.base;
    let code_size = align_up(code.len() as u32, PAGE_SIZE);
    let paddr = emu.mem.app.alloc_top(code_size).ok_or("sem memória para o código")?;
    emu.mem.write_phys(paddr, &code);
    if !emu.mem.map(base, paddr, code_size, Perm::RW, State::Code, "código") {
        return Err("não mapeei o código".into());
    }
    info!("código: 0x{:X} bytes em 0x{base:08X}..0x{:08X} (físico 0x{paddr:08X}), mapeado RW", code.len(), base + code_size);

    // o bss logo depois, zerado
    if config.bss > 0 {
        let bss_size = align_up(config.bss, PAGE_SIZE);
        let bss_at = base + code_size;
        let paddr = emu.mem.app.alloc_top(bss_size).ok_or("sem memória para o bss")?;
        emu.mem.zero_phys(paddr, bss_size);
        emu.mem.map(bss_at, paddr, bss_size, Perm::RW, State::Private, "bss");
        info!("bss: 0x{:X} bytes em 0x{bss_at:08X}", config.bss);
    }

    // a pilha da thread principal
    let stack_size = align_up(config.stack.max(0x4000), PAGE_SIZE);
    let paddr = emu.mem.app.alloc_top(stack_size).ok_or("sem memória para a pilha")?;
    emu.mem.zero_phys(paddr, stack_size);
    emu.mem.map(STACK_TOP - stack_size, paddr, stack_size, Perm::RW, State::Locked, "pilha");
    info!("pilha: 0x{stack_size:X} bytes abaixo de 0x{STACK_TOP:08X}");

    // a biblioteca confere as próprias funções contra os bytes em memória (ref/interface.md "Origins")
    let stale = emu.lib.check(0, 0, |address, bytes| emu.mem.read_bytes(address, bytes));
    if stale > 0 {
        warn!("{stale} funções da biblioteca não batem com o código carregado e não vão rodar (sem interpretador)");
    } else {
        info!("as funções da biblioteca batem com o código carregado");
    }
    let faults = emu.mem.faults;
    if faults > 0 {
        warn!("{faults} leituras fora da memória durante a checagem (peças da biblioteca fora do código carregado?)");
    }

    let entry = config.entry();
    let main = emu.create_thread("main", entry, STACK_TOP, 0, config.priority, 0);
    info!("thread principal: entrada 0x{entry:08X}, pilha 0x{STACK_TOP:08X}, prioridade 0x{:X}, TLS 0x{:08X}", config.priority, emu.kernel.threads[main].tls);
    Ok(emu)
}

/// config mem, shared page, VRAM e a RAM do DSP; os campos das duas páginas são INFERÊNCIA (3dbrew)
fn map_special_pages(emu: &mut Emu) {
    let app = emu.config.app_mem;
    let config_mem = AXI_PADDR;
    let shared_page = AXI_PADDR + 0x1000;
    // versão do kernel 2.46.0 em KERNEL_VERSION (byte 3 maior, 2 menor, 1 revisão)
    emu.mem.phys_write32(config_mem, 0x022E_0000);
    // ENVINFO: unidade de produção
    emu.mem.phys_write8(config_mem + 0x14, 1);
    // APPMEMTYPE 0 (64 MiB), APPMEMALLOC, SYSMEMALLOC, BASEMEMALLOC
    emu.mem.phys_write32(config_mem + 0x30, 0);
    emu.mem.phys_write32(config_mem + 0x40, app);
    emu.mem.phys_write32(config_mem + 0x44, FCRAM_SIZE - app - BASE_REGION_SIZE);
    emu.mem.phys_write32(config_mem + 0x48, BASE_REGION_SIZE);
    // versão do FIRM igual à do kernel
    emu.mem.phys_write32(config_mem + 0x60, 0x022E_0000);
    // shared page: RUNNING_HW 1 (produto) e DATETIME_0 em ms desde 1900
    emu.mem.phys_write8(shared_page + 0x04, 1);
    // bateria no adaptador, cheia e sem carregar (ref/zakuro memory/config.rs: page[0x85] = 1 | 5 << 2); antes ficava 0 e o menu mostrava "LOW"
    emu.mem.phys_write8(shared_page + 0x85, 1 | 5 << 2);
    let unix_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    // o 3DS guarda a hora LOCAL, não UTC (ref/zakuro memory/config.rs host_clock): soma o fuso do sistema
    let local_ms = chrono::Local::now().offset().local_minus_utc() as i64 * 1000;
    let since_1900 = (unix_ms as i64 + local_ms) as u64 + 2_208_988_800_000;
    // DateTime (0x20 e cópia em 0x40): data em ms, tick da atualização, coeficiente tick→segundo (clock do ARM11) e deslocamento.
    // O jogo calcula ms = data + (tick - update_tick) * 1000 / coeficiente (FUN_0011f480); com o coeficiente 0 o relógio dele nunca avançava
    // e o laço de espera de FUN_0029e4a4 (conexão do lobby) girava para sempre sem bombear os jobs.
    for base in [0x20u32, 0x40] {
        emu.mem.write_phys(shared_page + base, &since_1900.to_le_bytes());
        emu.mem.write_phys(shared_page + base + 0x08, &0u64.to_le_bytes());
        emu.mem.write_phys(shared_page + base + 0x10, &268_111_856u64.to_le_bytes());
        emu.mem.write_phys(shared_page + base + 0x18, &0u64.to_le_bytes());
    }
    emu.mem.map(CONFIG_MEM_VADDR, config_mem, PAGE_SIZE, Perm::R, State::Static, "config mem");
    emu.mem.map(SHARED_PAGE_VADDR, shared_page, PAGE_SIZE, Perm::R, State::Static, "shared page");
    emu.mem.map(VRAM_VADDR, VRAM_PADDR, VRAM_SIZE, Perm::RW, State::Static, "VRAM");
    emu.mem.map(DSP_VADDR, DSP_PADDR, DSP_SIZE, Perm::RW, State::Static, "DSP RAM");
}
