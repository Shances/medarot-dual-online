//! serviços em alto nível, no modelo de ref/zakuro/services/mod.rs:89-136
//! cada um responde no buffer de comando da thread; um comando que não existe aqui responde 'não implementado'
//! com log (ou sucesso e zeros com --stub-sucesso, o que o Zakuro faz, ref/zakuro/services/mod.rs:179-204)

pub mod apt;
pub mod cfg;
pub mod dsp;
pub mod dsp_aac;
pub mod dsp_mixer;
pub mod dsp_voices;
pub mod fs;
pub mod gsp;
pub mod hid;
pub mod ndm;
pub mod nwm_uds;
pub mod srv;
pub mod system_archives;
pub mod y2r;

use std::collections::BTreeMap;

use crate::config::Config;
use crate::emu::Emu;
use crate::ipc::{self, CommandBuffer, Header};

/// o código de 'não implementado' que volta para o jogo, INFERÊNCIA (o NotImplemented do módulo OS, 3dbrew)
pub const NAO_IMPLEMENTADO: u32 = 0xE0C0_1BF4;

pub struct Services {
    pub srv: srv::SrvState,
    pub apt: apt::AptState,
    pub cfg: cfg::CfgState,
    pub hid: hid::HidState,
    pub fs: fs::FsState,
    pub gsp: gsp::GspState,
    pub dsp: dsp::DspState,
    pub y2r: y2r::Y2rState,
    pub uds: nwm_uds::UdsState,
    pub room: Option<crate::room::Link>,
    /// (serviço, comando) que caíram em 'não implementado', com quantas vezes
    pub unimplemented: BTreeMap<(String, u16), u64>,
    /// comandos de ir:USER já registrados no log
    pub ir_vistos: std::collections::BTreeSet<u16>,
}

impl Services {
    pub fn new(config: &Config) -> Services {
        Services {
            srv: srv::SrvState::default(),
            apt: apt::AptState::default(),
            cfg: cfg::CfgState { region: config.region, language: config.language },
            hid: hid::HidState::default(),
            fs: fs::FsState::new(config.save.clone()),
            gsp: gsp::GspState::default(),
            dsp: dsp::DspState::default(),
            y2r: y2r::Y2rState::default(),
            uds: nwm_uds::UdsState::default(),
            room: None,
            unimplemented: BTreeMap::new(),
            ir_vistos: Default::default(),
        }
    }
}

/// a entrada a partir do svcSendSyncRequest
pub fn handle_request(emu: &mut Emu, service: &str, sub: u32) {
    let cur = emu.current();
    let buffer = CommandBuffer::new(emu.kernel.threads[cur].tls);
    let header = buffer.header(&mut emu.mem);
    emu.trace_ipc(service, header);
    let words = buffer.words(&mut emu.mem);
    if let Err(error) = ipc::parse(&words) {
        emu.stats.ipc_parse_errors += 1;
        warn!("pedido IPC malformado para {service} cmd 0x{:04X}: {error}", header.command());
    }
    let handled = match service {
        "srv:" => srv::handle(emu, &buffer, header),
        "APT:U" | "APT:A" | "APT:S" => apt::handle(emu, &buffer, header),
        "cfg:u" | "cfg:s" | "cfg:i" => cfg::handle(emu, &buffer, header),
        "hid:USER" | "hid:SPVR" => hid::handle(emu, &buffer, header),
        "fs:USER" => fs::handle_user(emu, &buffer, header),
        "FSFile" => fs::handle_file(emu, &buffer, header, sub),
        "gsp::Gpu" => gsp::handle(emu, &buffer, header),
        "dsp::DSP" => dsp::handle(emu, &buffer, header),
        "ndm:u" => ndm::handle(emu, &buffer, header),
        "y2r:u" => y2r::handle(emu, &buffer, header),
        "nwm::UDS" => nwm_uds::handle(emu, &buffer, header),
        // conteúdo adicional (DLC): sem DLC instalado, todo comando responde sucesso e nada mais; "não implementado" fazia o jogo
        // chamar o err:f (erro fatal) ao abrir o menu Meus dados (Initialize 0x0021), como visto na sessão do dono em 28/11/2026
        // am:app: nenhum DLC instalado (o menu Meus dados consulta tickets e conteúdo): contagens 0 e sucesso
        "am:app" => {
            let values: &[u32] = if matches!(header.command(), 0x1001 | 0x1003 | 0x1005 | 0x1007) { &[0] } else { &[] };
            buffer.reply(&mut emu.mem, header.command(), values);
            true
        }
        // infravermelho (ir:USER): o port não tem IR. Antes, "não implementado" fazia o jogo chamar o err:f (erro fatal) e
        // ficar parado ao escolher a opção de comunicação por IR numa batalha em dupla (sessão do dono em 02/12/2026,
        // quadro ~7230, InitializeIrnopShared 0x0018). Agora todo comando responde sucesso e sem conexão (zeros), e cada
        // comando novo é registrado uma vez para ver o que o jogo pede depois; o jogo fica esperando um amigo que não vem
        "ir:USER" | "ir:u" | "ir:rst" => {
            let command = header.command();
            if emu.services.ir_vistos.insert(command) {
                warn!("{service}: comando 0x{command:04X} respondido com sucesso (IR sem conexão)");
            }
            buffer.reply(&mut emu.mem, command, &[]);
            for index in 2..8 {
                buffer.set(&mut emu.mem, index, 0);
            }
            true
        }
        "nim:aoc" => {
            buffer.reply(&mut emu.mem, header.command(), &[]);
            true
        }
        _ => false,
    };
    if !handled {
        if matches!(service, "nwm::UDS") {
            buffer.reply_error(&mut emu.mem, header.command(), zakuro_common::result::errors::UDS_WIRELESS_OFF.0);
        } else {
            unimplemented(emu, &buffer, header, service);
        }
    }
}

pub fn unimplemented(emu: &mut Emu, buffer: &CommandBuffer, header: Header, service: &str) {
    let command = header.command();
    let count = emu.services.unimplemented.entry((service.to_owned(), command)).or_insert(0);
    *count += 1;
    if *count == 1 {
        let args: Vec<String> = (1..=header.normal().min(8)).map(|i| format!("0x{:08X}", buffer.get(&mut emu.mem, i))).collect();
        warn!("não implementado: {service} comando 0x{command:04X}({})", args.join(", "));
    }
    if emu.config.stub_success {
        buffer.reply(&mut emu.mem, command, &[]);
        for index in 2..8 {
            buffer.set(&mut emu.mem, index, 0);
        }
    } else {
        buffer.reply_error(&mut emu.mem, command, NAO_IMPLEMENTADO);
    }
}

/// o que acontece a cada VBlank (60 Hz)
pub fn vblank(emu: &mut Emu) {
    gsp::vblank(emu);
    hid::vblank(emu);
    nwm_uds::tick(emu);
    aplicar_pokes(emu);
    despejar_objetos(emu);
    vigia_sequencia(emu);
    crate::cenas::vigiar_faixa(emu);
    // fase F: MEDAROT_CUSTO=N imprime a cada N quadros o tempo médio e máximo (µs) da detecção de cena e da leitura do estado
    static CUSTO: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let passo = *CUSTO.get_or_init(|| std::env::var("MEDAROT_CUSTO").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    if passo == 0 {
        crate::cenas::observar(emu);
        crate::estado_jogo::observar(emu);
    } else {
        static ACUM: std::sync::Mutex<[u128; 5]> = std::sync::Mutex::new([0; 5]); // soma cena, soma estado, máx cena, máx estado, n
        let t0 = std::time::Instant::now();
        crate::cenas::observar(emu);
        let t1 = std::time::Instant::now();
        crate::estado_jogo::observar(emu);
        let (c, e) = ((t1 - t0).as_nanos(), t1.elapsed().as_nanos());
        let mut a = ACUM.lock().unwrap();
        a[0] += c;
        a[1] += e;
        a[2] = a[2].max(c);
        a[3] = a[3].max(e);
        a[4] += 1;
        if emu.frames % passo == 0 && a[4] > 0 {
            eprintln!("CUSTO q{} cena {} {:.1}/{:.1}us estado {:.1}/{:.1}us (média/máx, {} quadros)", emu.frames, crate::cenas::cena_atual().nome(), a[0] as f64 / a[4] as f64 / 1e3, a[2] as f64 / 1e3, a[1] as f64 / a[4] as f64 / 1e3, a[3] as f64 / 1e3, a[4]);
            *a = [0; 5];
        }
    }
    // `dsp::audio_frame` já sinaliza a cada quadro de áudio (~204 Hz); `dsp::vblank` só roda quando pedido explicitamente com --dsp-irq
    if emu.config.dsp_irq {
        dsp::vblank(emu);
    }
}

/// aplica as escritas pedidas com --poke no quadro certo
fn aplicar_pokes(emu: &mut Emu) {
    let quadro = emu.frames;
    let escritas: Vec<(u32, Vec<u8>)> = emu.config.pokes.iter().filter(|(q, _, _)| *q == quadro).map(|(_, a, b)| (*a, b.clone())).collect();
    for (endereco, bytes) in escritas {
        emu.mem.write_bytes(endereco, &bytes);
        eprintln!("POKE quadro {quadro}: {} bytes em 0x{endereco:08X}", bytes.len());
    }
}

/// endereço da estrutura da sequência atual do jogo (descritor de 8 palavras e o estado em +0x34), achada no Azahar com GDB
pub const SEQUENCIA: u32 = 0x004E_F8CC;

/// diagnóstico (MEDAROT_VIGIA_SEQ=1): registra cada vez que o descritor da sequência (a tela) muda
fn vigia_sequencia(emu: &mut Emu) {
    use std::sync::Mutex;
    static ULTIMO: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    static LIGADO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*LIGADO.get_or_init(|| std::env::var_os("MEDAROT_VIGIA_SEQ").is_some()) {
        return;
    }
    // vigia o status da sessão do lobby (0x4e05c4+0x18) e o byte +0xe: imprime a cada mudança
    {
        static ST: Mutex<[u8; 3]> = Mutex::new([0x77, 0x77, 0x77]);
        let s = emu.mem.read_vec(0x004E_05C4, 0x20);
        let novo = [s[0x18], s[0xe], s[0xb]];
        let mut ant = ST.lock().unwrap();
        if *ant != novo {
            eprintln!("SESSAO_MUDOU quadro {}: +0x18={} +0xe={} +0xb={} (antes {:?})", emu.frames, novo[0], novo[1], novo[2], *ant);
            *ant = novo;
        }
    }
    let atual = emu.mem.read_vec(SEQUENCIA, 0x60);
    let mut ultimo = ULTIMO.lock().unwrap();
    if ultimo.is_empty() || atual[..0x20] != ultimo[..0x20] {
        let palavras: Vec<String> = atual[..0x20].chunks(4).map(|w| format!("{:08x}", u32::from_le_bytes([w[0], w[1], w[2], w[3]]))).collect();
        eprintln!("SEQ quadro {} descritor {} estado+0x34={} +0x50={}", emu.frames, palavras.join(" "), atual[0x34], atual[0x50]);
        *ultimo = atual;
    }
}

/// o jogo mapeou um bloco de memória compartilhada
pub fn block_mapped(emu: &mut Emu, name: &str, at: u32) {
    match name {
        "GSP" => emu.services.gsp.mapped_at = Some(at),
        "HID" => emu.services.hid.mapped_at = Some(at),
        _ => {}
    }
}

/// lê os bytes de um buffer estático cujo descritor está na palavra index (ref/zakuro/services/apt.rs:481-491)
pub fn read_static(emu: &mut Emu, buffer: &CommandBuffer, index: u32, size: u32) -> Vec<u8> {
    let descriptor = buffer.get(&mut emu.mem, index);
    let pointer = buffer.get(&mut emu.mem, index + 1);
    let length = size.min((descriptor >> 14) & 0x3_FFFF).min(0x10_0000);
    if pointer == 0 {
        return vec![0; length as usize];
    }
    emu.mem.read_vec(pointer, length as usize)
}

/// diagnóstico (MEDAROT_DUMP_OBJ=quadro): procura pela vtable os objetos da biblioteca UDS do jogo e imprime seus campos
fn despejar_objetos(emu: &mut Emu) {
    // MEDAROT_DUMPMEM=quadro:endereco_hex:tamanho_hex imprime bytes da RAM
    if let Ok(v) = std::env::var("MEDAROT_DUMPMEM") {
        let p: Vec<&str> = v.split(':').collect();
        let faixa = p.first().map(|q| { let (a, b) = q.split_once('-').unwrap_or((q, q)); (a.parse::<u64>().unwrap_or(u64::MAX), b.parse::<u64>().unwrap_or(0)) });
        if p.len() == 3 && faixa.is_some_and(|(a, b)| emu.frames >= a && emu.frames <= b) {
            let a = u32::from_str_radix(p[1].trim_start_matches("0x"), 16).unwrap_or(0);
            let n = usize::from_str_radix(p[2].trim_start_matches("0x"), 16).unwrap_or(0);
            let b = emu.mem.read_vec(a, n);
            for (i, w) in b.chunks(16).enumerate() {
                eprintln!("DUMPMEM q{} 0x{:08X}: {:02X?}", emu.frames, a + (i as u32) * 16, w);
            }
        }
    }
    // MEDAROT_PROCURA=quadro:hex,hex,... varre a RAM por palavras com esses valores (ex.: ponteiros de nomes de etapa)
    if let Ok(v) = std::env::var("MEDAROT_PROCURA") {
        if let Some((q, lista)) = v.split_once(':') {
            if q.parse::<u64>().ok() == Some(emu.frames) {
                let alvos: Vec<(u32, u32)> = lista.split(',').filter_map(|x| { let (a, b) = x.split_once('-').unwrap_or((x, x)); Some((u32::from_str_radix(a.trim_start_matches("0x"), 16).ok()?, u32::from_str_radix(b.trim_start_matches("0x"), 16).ok()?)) }).collect();
                for (ini, tam) in [(0x0800_0000u32, 0x0200_0000usize), (0x0040_0000, 0x0040_0000), (0x1400_0000, 0x0080_0000)] {
                    let bloco = emu.mem.read_vec(ini, tam);
                    for (i, w) in bloco.chunks_exact(4).enumerate() {
                        let val = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                        if alvos.iter().any(|&(a, b)| val >= a && val <= b) {
                            eprintln!("PROCURA quadro {} achou 0x{val:08X} em 0x{:08X}", emu.frames, ini + (i as u32) * 4);
                        }
                    }
                }
            }
        }
    }
    // MEDAROT_AMOSTRA=ini:fim:passo imprime pc/lr de cada thread nesses quadros
    if let Some(v) = std::env::var("MEDAROT_AMOSTRA").ok() {
        let p: Vec<u64> = v.split(':').filter_map(|x| x.parse().ok()).collect();
        if p.len() == 3 && emu.frames >= p[0] && emu.frames <= p[1] && (emu.frames - p[0]) % p[2].max(1) == 0 {
            for i in 0..emu.kernel.threads.len() {
                let r = emu.regs(i);
                let t = &emu.kernel.threads[i];
                let objs: Vec<String> = t.wait_objects.iter().map(|&o| format!("{:?}", emu.kernel.objects.get(o))).collect();
                if std::env::var_os("MEDAROT_REGS").is_some() {
                    eprintln!("REGS {} t{i} {:08X?} sp=0x{:08X}", emu.frames, &r[0..13], r[13]);
                }
                eprintln!("AMOSTRA {} t{i} {} status={:?} espera=0x{:08X} pc=0x{:08X} lr=0x{:08X} acorda_em={:?} agora={} objs={}", emu.frames, t.name, t.status, t.wait_address, r[15], r[14], t.wakeup_at, emu.clock.now(), objs.join(";"));
            }
        }
    }
    let Some(alvo) = std::env::var("MEDAROT_DUMP_OBJ").ok().and_then(|v| v.parse::<u64>().ok()) else { return };
    if emu.frames != alvo {
        return;
    }
    {
        let mut c = crate::run::CONTA_VIRT.lock().unwrap().clone();
        c.sort_by(|a, b| b.1.cmp(&a.1));
        for (a, n, q) in c.iter().take(40) {
            eprintln!("VIRT_TOTAL 0x{a:08X} chamadas={n} primeira no quadro {q}");
        }
    }
    eprintln!("ERRO_COM byte 0x4b7b68 = {} (0xff = sem erro, 0 = sem fio desligado)", emu.mem.read_vec(0x004B_7B68, 1)[0]);
    // callback de eventos que FUN_00360514 repassa ao jogo: [0x4cc7c0] objeto, [+4] função, [+8] contexto
    let cb = emu.mem.read_vec(0x004C_C7C0, 12);
    let w = |i: usize| u32::from_le_bytes([cb[i], cb[i + 1], cb[i + 2], cb[i + 3]]);
    eprintln!("CALLBACK_JOGO 0x4cc7c0: obj=0x{:08X} fn=0x{:08X} ctx=0x{:08X}", w(0), w(4), w(8));
    // lista de nós que FUN_001e1894 preenche no evento 1 (entrou) e bytes de estado em 0x4b7bb0
    let l = emu.mem.read_vec(0x004E_6FE0, 16);
    let f = emu.mem.read_vec(0x004B_7BB0, 4);
    eprintln!("NOS_JOGO 0x4e6fe0: {:?} estado 0x4b7bb0: {:02X?}", l.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect::<Vec<_>>(), f);
    // ponteiro global da UdsNode usado pelo lobby (DAT_001e1bc4 = 0x4cc7f4)
    let n = u32::from_le_bytes(emu.mem.read_vec(0x004C_C7F4, 4).try_into().unwrap());
    if n != 0 {
        let o = emu.mem.read_vec(n, 0x1160);
        eprintln!("UDSNODE(jogo) 0x{n:08X}: +4 nó={} +0x1150={} +0x294d={}", u16::from_le_bytes([o[4], o[5]]), u16::from_le_bytes([o[0x1150], o[0x1151]]), emu.mem.read_vec(n + 0x294D, 1)[0]);
    }
    // estado de cada thread do jogo (para achar uma que esteja bloqueada esperando um evento que o host nunca sinaliza)
    for i in 0..emu.kernel.threads.len() {
        let r = emu.regs(i);
        let t = &emu.kernel.threads[i];
        eprintln!("THREAD {i} {} prio=0x{:X} status={:?} espera={:?} end_espera=0x{:08X} objetos={} pc=0x{:08X} lr=0x{:08X}", t.name, t.priority, t.status, t.wait_kind.is_some(), t.wait_address, t.wait_objects.len(), r[15], r[14]);
    }
    // máquina de estados do lobby: objeto em [0x4b10b8]; estado = ponteiro de método em +0x3828/+0x382c, this em +0x3830
    let lob = u32::from_le_bytes(emu.mem.read_vec(0x004B_10B8, 4).try_into().unwrap());
    // objeto de sessão de comunicação do lobby (0x4e05c4): +0xb ativo, +0x10 nº de nós, +0x18 status da conexão do convidado (0 = ok, 1 = falhou), +0x90 flag de início
    let ses = emu.mem.read_vec(0x004E_05C4, 0xA0);
    eprintln!("LOBBY_SESSAO 0x4e05c4: +0xb={} +0x10={} +0x18={} +0x90={} bytes[0..0x20]={:02X?}", ses[0xb], u32::from_le_bytes([ses[0x10], ses[0x11], ses[0x12], ses[0x13]]), ses[0x18], u32::from_le_bytes([ses[0x90], ses[0x91], ses[0x92], ses[0x93]]), &ses[0..0x20]);
    if lob != 0 {
        let o = emu.mem.read_vec(lob + 0x3818, 0x2C);
        let x = |i: usize| u32::from_le_bytes([o[i], o[i + 1], o[i + 2], o[i + 3]]);
        eprintln!(
            "LOBBY_ESTADO obj=0x{lob:08X} +3818={:08X} +381c={:08X} +3820={:08X} +3824={:08X} estado_fn=0x{:08X} estado_adj=0x{:08X} this=0x{:08X} troca={} +3838={:08X}",
            x(0), x(4), x(8), x(12), x(0x10), x(0x14), x(0x18), o[0x1C], x(0x20)
        );
    }
    for (inicio, fim) in [(0x0800_0000u32, 0x0A00_0000u32), (0x1400_0000u32, 0x1500_0000u32)] {
        let mut endereco = inicio;
        while endereco < fim {
            let bloco = emu.mem.read_vec(endereco, 0x10000);
            for (i, w) in bloco.chunks_exact(4).enumerate() {
                let v = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                if matches!(v, 0x0048_8E10 | 0x0048_8E20 | 0x0048_8DE8 | 0x0048_9064) {
                    let a = endereco + (i as u32) * 4;
                    let o = emu.mem.read_vec(a, 0x40);
                    if v == 0x0048_9064 {
                        let flag = emu.mem.read_vec(a + FLAG_UDSNODE, 1)[0];
                        let ponteiro = u32::from_le_bytes(emu.mem.read_vec(a + PTR_UDSNODE, 4).try_into().unwrap());
                        let sub = if ponteiro != 0 { emu.mem.read_vec(ponteiro + 4, 1)[0] } else { 255 };
                        eprintln!("UDSNODE 0x{a:08X}: flag(+0x{FLAG_UDSNODE:X})={flag} ptr(+0x{PTR_UDSNODE:X})=0x{ponteiro:08X} sub[+4]={sub}");
                    }
                    eprintln!("OBJ 0x{a:08X} vtable 0x{v:08X}: +4 u16={} +8 u32={} +0x1d={} +0x1e={} +0x1f={}", u16::from_le_bytes([o[4], o[5]]), u32::from_le_bytes([o[8], o[9], o[10], o[11]]), o[0x1d], o[0x1e], o[0x1f]);
                }
            }
            endereco += 0x10000;
        }
    }
}

/// deslocamentos lidos pelo predicado FUN_0035d7e0 (literais DAT_0035d824 e DAT_0035d828)
const FLAG_UDSNODE: u32 = 0x294D;
const PTR_UDSNODE: u32 = 0x1184;
