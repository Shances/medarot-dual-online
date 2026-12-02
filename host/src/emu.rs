//! o sistema inteiro: memória, kernel, serviços, relógio e a biblioteca recompilada

use std::collections::BTreeMap;
use std::io::Write;

use crate::clock::{Clock, TICKS_PER_FRAME};
use crate::config::Config;
use crate::ipc::Header;
use crate::kernel::Kernel;
use crate::memory::{Memory, Perm, State, PAGE_MASK, PAGE_SIZE, TLS_SIZE};
use crate::services::Services;

/// quantos pedidos IPC ficam guardados em ordem para comparar com o oráculo (que tem 2999)
pub const TRACE_LIMIT: usize = 3000;

#[derive(Default)]
pub struct Stats {
    pub svcs: BTreeMap<u32, u64>,
    pub svc_unimplemented: BTreeMap<u32, u64>,
    /// todos os pedidos por (serviço, comando)
    pub ipc: BTreeMap<(String, u16), u64>,
    /// os primeiros TRACE_LIMIT pedidos em ordem, e o quadro em que cada par apareceu primeiro
    pub trace: Vec<(String, u16)>,
    pub first_frame: BTreeMap<(String, u16), u64>,
    pub ipc_total: u64,
    pub ipc_parse_errors: u64,
    /// GetSystemTick respondidos dentro do código, sem voltar ao laço
    pub ticks_in_place: u64,
    pub slices: u64,
    pub thread_switches: u64,
}

pub struct Emu {
    pub mem: Memory,
    pub kernel: Kernel,
    pub services: Services,
    pub clock: Clock,
    pub config: Config,
    pub lib: recomp_abi::Library,
    /// por que a execução parou, quando parou
    pub stop: Option<String>,
    /// VBlanks que passaram
    pub frames: u64,
    pub next_vblank: u64,
    /// VBlanks descartados desde o último quadro do jogo registrado.
    pub vblanks_descartados: u64,
    pub next_audio: u64,
    pub stats: Stats,
    pub ipc_log: Option<std::io::BufWriter<std::fs::File>>,
    pub stat_smooth: Option<std::io::BufWriter<std::fs::File>>,
    pub stat_tempo: Option<crate::stat_tempo::StatTempo>,
    pub stat_draws: Option<crate::stat_draws::StatDraws>,
    /// CPU interpretada (reserva) e a parada que ela pediu dentro de `interpret`
    pub cpu: zakuro_cpu::Cpu,
    pub pending: Option<zakuro_cpu::Exit>,
    /// instruções interpretadas, por endereço de início do trecho (para diagnóstico)
    pub interpretadas: u64,
    /// a GPU PICA200 (software) e os pedidos de captura
    pub pica: crate::gpu::Pica,
    /// a janela ao vivo, se houver
    pub live: Option<std::sync::Arc<crate::live::Live>>,
    /// o apresentador direto na GPU (Vulkan swapchain)
    pub gpu_presenter: Option<zakuro_gpu::backend::vulkan::VulkanPresenter>,
    pub gpu_pending_resize: Option<std::sync::Arc<std::sync::Mutex<Option<(u32, u32)>>>>,
    pub gpu_pending_layout: Option<std::sync::Arc<std::sync::Mutex<Option<zakuro_gpu::ScreenLayout>>>>,
    /// fase A: o painel flutuante da tela única (janela GPU -> apresentação e captura)
    pub gpu_painel: Option<std::sync::Arc<std::sync::Mutex<crate::painel::VistaPainel>>>,
    /// menu de opções (Esc) da janela GPU
    pub gpu_menu: Option<std::sync::Arc<std::sync::Mutex<crate::menu::EstadoMenuGpu>>>,
    /// conexão com a sala aberta pelo item "Jogar online" do menu (a de --sala vive na thread que cria o Emu)
    pub conexao_online: Option<crate::room::Connection>,
    pub pacing: crate::run::Pacing,
    /// a saída de som, quando ligada
    pub audio: Option<crate::audio::Audio>,
    pub wav: Option<Vec<[i16; 2]>>,
    /// gravação da entrada: o arquivo e a última entrada escrita
    pub record: Option<(std::io::BufWriter<std::fs::File>, Option<crate::services::hid::InputState>)>,
}

impl Emu {
    pub fn new(config: Config, lib: recomp_abi::Library) -> Emu {
        let mem = Memory::new(config.app_mem);
        let kernel = Kernel::new(mem.tables(), &crate::run::HOST, config.linear_base, config.program_id);
        let services = Services::new(&config);
        let clock = Clock::new(config.fast);
        Emu {
            mem,
            kernel,
            services,
            clock,
            config,
            lib,
            stop: None,
            frames: 0,
            next_vblank: TICKS_PER_FRAME,
            vblanks_descartados: 0,
            next_audio: 1_310_720,
            stats: Stats::default(),
            ipc_log: None,
            stat_smooth: None,
            stat_tempo: None,
            stat_draws: None,
            cpu: zakuro_cpu::Cpu::new(),
            pending: None,
            interpretadas: 0,
            pica: crate::gpu::Pica::new(),
            live: None,
            gpu_presenter: None,
            gpu_pending_resize: None,
            gpu_pending_layout: None,
            gpu_painel: None,
            gpu_menu: None,
            conexao_online: None,
            pacing: crate::run::Pacing::default(),
            audio: None,
            wav: None,
            record: None,
        }
    }

    #[cfg(test)]
    pub fn for_tests() -> Emu {
        let config = Config::for_tests();
        let linked = unsafe {
            recomp_abi::Linked::new(0, recomp_abi::ABI, std::ptr::null(), 0, std::ptr::null(), 0)
        };
        let lib = recomp_abi::Library::linked(&linked).expect("lib vazia para testes");
        let mut emu = Emu::new(config, lib);
        let p = emu.mem.app.alloc_top(0x1000).unwrap();
        emu.mem.map(crate::memory::TLS_VADDR, p, 0x1000, crate::memory::Perm::RW, crate::memory::State::Locked, "tls");
        emu
    }

    /// a thread que roda; as SVCs e os serviços só rodam com uma
    pub fn current(&self) -> usize {
        self.kernel.current.expect("uma SVC sem thread atual")
    }

    pub fn regs(&self, thread: usize) -> [u32; 16] {
        self.kernel.threads[thread].regs()
    }

    pub fn set_regs(&self, thread: usize, values: &[(usize, u32)]) {
        for &(index, value) in values {
            self.kernel.threads[thread].set_reg(index, value);
        }
    }

    /// cria a thread e mapeia o seu TLS zerado
    pub fn create_thread(&mut self, name: &str, entry: u32, stack_top: u32, arg: u32, priority: u32, processor: i32) -> usize {
        let id = self.kernel.create_thread(name, entry, stack_top, arg, priority, processor);
        let tls = self.kernel.threads[id].tls;
        self.map_tls(tls);
        id
    }

    /// a página do bloco TLS, da região APPLICATION (INFERÊNCIA: o map_tls_page do Zakuro não foi copiado)
    fn map_tls(&mut self, tls: u32) {
        let page = tls & !PAGE_MASK;
        if !self.mem.is_mapped(page) {
            match self.mem.app.alloc_top(PAGE_SIZE) {
                Some(paddr) => {
                    self.mem.zero_phys(paddr, PAGE_SIZE);
                    self.mem.map(page, paddr, PAGE_SIZE, Perm::RW, State::Locked, "TLS");
                }
                None => {
                    self.fatal(format!("sem memória para a página de TLS 0x{page:08X}"));
                    return;
                }
            }
        }
        self.mem.write_bytes(tls, &[0; TLS_SIZE as usize]);
    }

    pub fn fatal(&mut self, why: String) {
        if self.stop.is_none() {
            error!("{why}");
            self.stop = Some(why);
        }
    }

    /// registra um pedido IPC no formato do oráculo (ref/zakuro/services/mod.rs:99-103)
    pub fn trace_ipc(&mut self, service: &str, header: Header) {
        let command = header.command();
        let line = format!("IPC {service} cmd 0x{command:04X} ({} normal, {} translate)", header.normal(), header.translate());
        trace!("{line}");
        if let Some(log) = self.ipc_log.as_mut() {
            let _ = writeln!(log, "{line}");
        }
        self.stats.ipc_total += 1;
        let key = (service.to_owned(), command);
        *self.stats.ipc.entry(key.clone()).or_insert(0) += 1;
        let frame = self.frames;
        self.stats.first_frame.entry(key.clone()).or_insert(frame);
        if self.stats.trace.len() < TRACE_LIMIT {
            self.stats.trace.push(key);
        }
    }
}
