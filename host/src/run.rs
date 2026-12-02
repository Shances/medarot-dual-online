//! o laço de execução e os callbacks do Host da ABI (ref/abi/src/lib.rs:65-76, ref/interface.md "Host callbacks")
//!
//! Cada fatia: o escalonador escolhe a thread, o laço procura o código para r15 (com o bit Thumb),
//! zera exit e depth, põe stack_limit e chama. O callback svc responde GetSystemTick ali mesmo
//! (o código segue sem voltar) e deixa toda outra SVC para o laço com EXIT_SVC, como o código da v4 fazia;
//! o laço roda a SVC e volta ao escalonador. Não há interpretador: código que falta ou uma instrução que o
//! recompilador deixou para o interpretador param a execução com o endereço (o primeiro ponto que falta).

use std::ffi::c_void;

use recomp_abi::{Code, Context, Host, EXIT_BUDGET, EXIT_NONE, EXIT_SVC, EXIT_UNWIND};

use crate::clock::ticks_to_nanos;
use crate::emu::Emu;
use crate::kernel::THREAD_EXIT_MAGIC;

const GAP_MIN_INTERPOLAR: u64 = 2;
const GAP_MAX_INTERPOLAR: u64 = 6;
const PARES_RUINS_PARA_SAIR: u8 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EstadoSmooth {
    ativo: bool,
    ruins_seguidos: u8,
}

/// Decide se este par pode ser apresentado e guarda a histerese para o próximo.
fn decidir_smooth(mut estado: EstadoSmooth, gap: u64, is_cut: bool, rapido: bool) -> (bool, EstadoSmooth) {
    if is_cut {
        return (false, EstadoSmooth::default());
    }
    if rapido || (GAP_MIN_INTERPOLAR..=GAP_MAX_INTERPOLAR).contains(&gap) {
        estado.ativo = true;
        estado.ruins_seguidos = 0;
        return (true, estado);
    }
    estado.ruins_seguidos = estado.ruins_seguidos.saturating_add(1);
    if estado.ruins_seguidos >= PARES_RUINS_PARA_SAIR {
        estado.ativo = false;
    }
    // Um gap ruim nunca mostra twins; um só não perde o estado de smooth.
    (false, estado)
}

#[derive(Clone, Debug, Default)]
pub struct Pacing {
    pub refreshes: u64,
    pub new_at: u64,
    pub last_top: Option<zakuro_gpu::ScreenRef>,
    pub matches: Option<zakuro_gpu::Matches>,
    pub step: usize,
    pub smooth: bool,
    pub shown_interpolated: u64,
    pub shown_total: u64,
    pub game_frame: u64,
    pub dumped_count: usize,
    pub unstable_frames: u32,
    estado_smooth: EstadoSmooth,
}

/// o Emu que o laço pôs em user antes de chamar o código
///
/// # Safety
///
/// ctx é o Context de uma fatia em andamento, com user apontando para o Emu vivo que o laço roda
unsafe fn emu<'a>(ctx: *mut Context) -> &'a mut Emu {
    unsafe { &mut *((*ctx).user as *mut Emu) }
}

unsafe extern "C" fn read8(ctx: *mut Context, address: u32) -> u8 {
    unsafe { emu(ctx).mem.read8(address) }
}

unsafe extern "C" fn read16(ctx: *mut Context, address: u32) -> u16 {
    unsafe { emu(ctx).mem.read16(address) }
}

unsafe extern "C" fn read32(ctx: *mut Context, address: u32) -> u32 {
    unsafe { emu(ctx).mem.read32(address) }
}

unsafe extern "C" fn write8(ctx: *mut Context, address: u32, value: u8) {
    unsafe { emu(ctx).mem.write8(address, value) }
}

unsafe extern "C" fn write16(ctx: *mut Context, address: u32, value: u16) {
    unsafe { emu(ctx).mem.write16(address, value) }
}

unsafe extern "C" fn write32(ctx: *mut Context, address: u32, value: u32) {
    unsafe { emu(ctx).mem.write32(address, value) }
}

/// interpreta a instrução que o código gerado deixou para o interpretador (ref/zakuro/recompiled.rs `interpret`)
unsafe extern "C" fn interpret(ctx: *mut Context, address: u32, _opcode: u32) {
    unsafe {
        let emu = emu(ctx);
        emu.interpretadas += 1;
        let ctx = &mut *ctx;
        let exit = crate::interp::step_one(&mut emu.cpu, &mut emu.mem, ctx, address);
        let passo = if ctx.thumb != 0 { 2 } else { 4 };
        if exit.is_some() || ctx.r[15] != address.wrapping_add(passo) {
            emu.pending = exit;
            ctx.exit = EXIT_UNWIND;
        }
    }
}

/// contagem das chamadas indiretas na faixa da biblioteca UDS: (endereço, chamadas, quadro da primeira)
pub static CONTA_VIRT: std::sync::Mutex<Vec<(u32, u64, u64)>> = std::sync::Mutex::new(Vec::new());

unsafe extern "C" fn lookup(ctx: *mut Context, address: u32) -> Option<Code> {
    // diagnóstico (MEDAROT_TRACA_VIRT=1): o avaliador da conexão do lobby (FUN_001e1ae8) lê UdsNode+0x1150 (nó próprio) e sai sem gravar o status se for 0
    if address == 0x001E_1AE8 && std::env::var_os("MEDAROT_TRACA_VIRT").is_some() {
        let e = unsafe { emu(ctx) };
        let n = u32::from_le_bytes(e.mem.read_vec(0x004C_C7F4, 4).try_into().unwrap());
        let id = if n != 0 { let o = e.mem.read_vec(n + 0x1150, 2); u16::from_le_bytes([o[0], o[1]]) } else { 0xFFFF };
        let r = unsafe { (*ctx).r };
        let obj = r[0];
        let b18 = if obj != 0 { e.mem.read_vec(obj + 0x18, 1)[0] } else { 0 };
        eprintln!("AVALIADOR_LOBBY FUN_001e1ae8 no quadro {}: UdsNode=0x{n:08X} nó_próprio(+0x1150)={id} r0=0x{:08X} r1=0x{:08X} r2=0x{:08X} lr=0x{:08X} byte[r0+0x18]={b18}", e.frames, r[0], r[1], r[2], r[14]);
    }
    // diagnóstico (MEDAROT_TRACA_VIRT=1): conta os alvos de chamadas indiretas na faixa da biblioteca UDS do jogo
    if (0x0035_0000..0x0038_0000).contains(&address) || (0x001C_0000..0x001F_0000).contains(&address) || (0x0026_0000..0x002D_0000).contains(&address) {
        use std::sync::OnceLock;
        static LIGADO: OnceLock<bool> = OnceLock::new();
        if *LIGADO.get_or_init(|| std::env::var_os("MEDAROT_TRACA_VIRT").is_some()) {
            let quadro = unsafe { emu(ctx).frames };
            let mut conta = CONTA_VIRT.lock().unwrap();
            match conta.iter_mut().find(|(a, _, _)| *a == address) {
                Some(e) => e.1 += 1,
                None => {
                    eprintln!("VIRT primeira chamada indireta de 0x{address:08X} no quadro {quadro}");
                    conta.push((address, 1, quadro));
                }
            }
        }
    }
    unsafe { emu(ctx).lib.lookup(address) }
}

/// GetSystemTick ali mesmo, o resto para o laço
unsafe extern "C" fn svc(ctx: *mut Context, number: u32) {
    unsafe {
        let emu = emu(ctx);
        if number == 0x28 {
            let tick = emu.clock.system_tick();
            (*ctx).r[0] = tick as u32;
            (*ctx).r[1] = (tick >> 32) as u32;
            emu.stats.ticks_in_place += 1;
            *emu.stats.svcs.entry(0x28).or_insert(0) += 1;
            return;
        }
        (*ctx).svc = number;
        (*ctx).exit = EXIT_SVC;
    }
}

pub static HOST: Host = Host { read8, read16, read32, write8, write16, write32, interpret, lookup, svc };

/// Lê as trocas de interpolação agendadas por quadro, sem aceitar entradas parciais.
fn parse_trocas_interp(valor: &str) -> Result<Vec<(u64, bool)>, String> {
    if valor.is_empty() { return Err("lista vazia".into()); }
    valor.split(',').map(|item| {
        let (quadro, estado) = item.split_once(':').ok_or("falta ':'")?;
        let quadro = quadro.parse::<u64>().map_err(|_| "quadro inválido")?;
        let estado = match estado { "0" => false, "1" => true, _ => return Err("estado inválido") };
        Ok((quadro, estado))
    }).collect::<Result<Vec<_>, &str>>().map_err(str::to_owned)
}

#[cfg(test)]
mod testes_stutter {
    use super::{decidir_smooth, parse_trocas_interp, EstadoSmooth};

    #[test]
    fn decisao_smooth_tolera_variacao_e_volta_no_primeiro_par_bom() {
        let mut estado = EstadoSmooth::default();
        for gap in [3, 3, 2, 3, 5, 3] {
            let (smooth, novo) = decidir_smooth(estado, gap, false, false);
            assert!(smooth, "gap {gap}");
            assert!(novo.ativo);
            estado = novo;
        }
        let (smooth, novo) = decidir_smooth(estado, 1, false, false);
        assert!(!smooth);
        assert!(novo.ativo);
        assert_eq!(novo.ruins_seguidos, 1);
        let (smooth, novo) = decidir_smooth(novo, 7, false, false);
        assert!(!smooth);
        assert!(!novo.ativo);
        let (smooth, novo) = decidir_smooth(novo, 2, false, false);
        assert!(smooth);
        assert!(novo.ativo);
        assert_eq!(novo.ruins_seguidos, 0);
    }

    #[test]
    fn corte_real_sai_na_hora_e_rapido_ignora_gap() {
        let ligado = EstadoSmooth { ativo: true, ruins_seguidos: 0 };
        assert_eq!(decidir_smooth(ligado, 3, true, false), (false, EstadoSmooth::default()));
        assert_eq!(decidir_smooth(EstadoSmooth::default(), 1, false, true), (true, ligado));
        assert_eq!(decidir_smooth(ligado, 100, false, true), (true, ligado));
    }

    #[test]
    fn gatilho_interp_aceita_lista_e_rejeita_entradas_invalidas() {
        assert_eq!(parse_trocas_interp("100:0,102:1"), Ok(vec![(100, false), (102, true)]));
        for entrada in ["", "100", "x:1", "100:2", "100:1,", "100:1:0"] {
            assert!(parse_trocas_interp(entrada).is_err(), "{entrada}");
        }
    }
}

/// roda até o limite de quadros, um erro fatal ou o fim de todas as threads
pub fn run(emu: &mut Emu) {
    // apelido configurado (--apelido ou config.toml): vira o nome no save antes do jogo ler o arquivo
    if let Some(a) = emu.config.apelido_config.clone() {
        if let Err(e) = crate::apelido::gravar_nome_no_arquivo(&emu.config.save.join("all.dat"), &a) {
            crate::warn!("não foi possível gravar o apelido no save: {e}");
        }
    }
    emu.clock = crate::clock::Clock::new(emu.config.fast);
    emu.next_vblank = crate::clock::TICKS_PER_FRAME;
    emu.next_audio = 1_310_720;
    let raw: *mut Emu = emu;
    loop {
        // seguro: raw vem do &mut que recebemos; cada volta pega uma referência curta e a solta antes de chamar o código
        let emu = unsafe { &mut *raw };
        if emu.stop.is_some() {
            break;
        }
        if emu.frames >= emu.config.frames {
            emu.stop = Some(format!("chegou ao limite de {} quadros", emu.config.frames));
            break;
        }
        let now = emu.clock.now();
        while now >= emu.next_audio {
            crate::services::dsp::audio_frame(emu);
            emu.next_audio += 1_310_720;
        }
        while now >= emu.next_vblank && emu.frames < emu.config.frames {
            crate::services::vblank(emu);
            if emu.clock.fast {
                emu.next_vblank += crate::clock::TICKS_PER_FRAME;
            } else {
                if now > emu.next_vblank + crate::clock::TICKS_PER_FRAME {
                    emu.vblanks_descartados += (now - emu.next_vblank) / crate::clock::TICKS_PER_FRAME;
                    emu.next_vblank = now + crate::clock::TICKS_PER_FRAME;
                } else {
                    emu.next_vblank += crate::clock::TICKS_PER_FRAME;
                }
            }
            if emu.config.widescreen.is_some() {
                // MEDAROT_W_DIAG=quadro: imprime os desenhos da tela de cima desse quadro (experimento W)
                static DIAG_AT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
                if *DIAG_AT.get_or_init(|| std::env::var("MEDAROT_W_DIAG").ok().and_then(|v| v.trim().parse().ok())) == Some(emu.frames) {
                    zakuro_gpu::raster::widescreen::diagnose(400);
                }
            }
            if let Some(from) = emu.config.trace_gpu_from {
                let on = emu.frames >= from && emu.frames < from + 400;
                ::log::set_max_level(if on { ::log::LevelFilter::Trace } else { ::log::LevelFilter::Off });
            }
            let lb = emu.config.linear_base;
            let (top_step, is_interp) = if emu.config.interpolate {
                let pacing = &mut emu.pacing;
                pacing.refreshes += 1;
                let top_ref = emu.pica.screen_ref(&mut emu.mem, lb, false);
                if top_ref.is_some() && top_ref != pacing.last_top {
                    let gap = pacing.refreshes - pacing.new_at;
                    pacing.new_at = pacing.refreshes;
                    pacing.last_top = top_ref;
                    pacing.game_frame += 1;
                    let matches = emu.pica.frame_done();
                    pacing.matches = matches;
                    let records = emu.pica.drain_draw_records();
                    if let Some(sd) = emu.stat_draws.as_mut() {
                        sd.on_game_frame(pacing.game_frame, &records);
                    }
                    if let Some(st) = emu.stat_tempo.as_mut() {
                        let d = matches.as_ref().map_or(0, |mat| mat.draws);
                        st.on_game_frame(d);
                    }
                    let is_cut = matches.as_ref().map_or(true, |m| m.draws == 0 || m.matched * 2 < m.draws);
                    // O gap do host só decide a apresentação deste par; os twins precisam
                    // continuar ligados para o casamento dos draws do próximo quadro.
                    let (smooth, estado) = decidir_smooth(pacing.estado_smooth, gap, is_cut, emu.clock.fast);
                    pacing.estado_smooth = estado;
                    pacing.unstable_frames = u32::from(estado.ruins_seguidos);
                    if pacing.smooth != smooth {
                        debug!("smooth mudou: {} -> {} no quadro {} (gap={}, matches={:?})", pacing.smooth, smooth, emu.frames, gap, matches);
                    }
                    pacing.smooth = smooth;
                    if let Some(w) = emu.stat_smooth.as_mut() {
                        use std::io::Write;
                        let (d, m, mv, j) = matches.map_or((0, 0, 0, 0), |mat| (mat.draws, mat.matched, mat.moved, mat.jumped));
                        let _ = writeln!(w, "{},{},{},{},{},{},{},{},{},{}", pacing.game_frame, emu.frames, d, m, mv, j, smooth, gap, u8::from(emu.clock.fast), emu.vblanks_descartados);
                        emu.vblanks_descartados = 0;
                    }
                    emu.pica.set_twins(true);
                    pacing.step = 0;
                } else {
                    pacing.step = (pacing.step + 1).min(2);
                    if !emu.clock.fast && pacing.refreshes - pacing.new_at > 3 {
                        // O intervalo atrasado não é apresentado com interpolação;
                        // a coleta de draws e twins segue para o próximo par.
                        pacing.smooth = false;
                    }
                }
                if pacing.smooth {
                    match pacing.step {
                        0 => (Some(0), true),
                        1 => (Some(1), true),
                        _ => (None, false),
                    }
                } else {
                    (None, false)
                }
            } else {
                (None, false)
            };
            if emu.config.interpolate {
                emu.pacing.shown_total += 1;
                if is_interp {
                    emu.pacing.shown_interpolated += 1;
                }
            }

            if let Some(dir) = emu.config.capture_dir.clone() {
                if emu.config.capture_frames.contains(&(emu.frames + 1)) {
                    let _ = std::fs::create_dir_all(&dir);
                    if emu.config.interpolate {
                        let step_nome = match top_step {
                            Some(0) => "interp1",
                            Some(1) => "interp2",
                            _ => "jogo",
                        };
                        if let Some((rgba, w, h)) = emu.pica.upright_screen_rgba(&mut emu.mem, lb, false, top_step) {
                            let _ = crate::gpu::save_png(&dir.join(format!("q{:06}_top_{step_nome}.png", emu.frames + 1)), &rgba, w, h);
                        } else {
                            let (rgba, w, h) = emu.pica.screen_rgba(&mut emu.mem, lb, false);
                            let _ = crate::gpu::save_png(&dir.join(format!("q{:06}_top.png", emu.frames + 1)), &rgba, w, h);
                        }
                        let (rgba_bot, bw, bh) = emu.pica.screen_rgba(&mut emu.mem, lb, true);
                        let _ = crate::gpu::save_png(&dir.join(format!("q{:06}_bottom.png", emu.frames + 1)), &rgba_bot, bw, bh);
                    } else {
                        for (nome, bottom) in [("top", false), ("bottom", true)] {
                            let (rgba, w, h) = emu.pica.screen_rgba(&mut emu.mem, lb, bottom);
                            let _ = crate::gpu::save_png(&dir.join(format!("q{:06}_{nome}.png", emu.frames + 1)), &rgba, w, h);
                        }
                    }
                }
            }
            abrir_menu_automatico(emu);
            aplicar_apelido_se_mudou(emu);
            entrar_online_se_pedido(emu);
            // resolução interna e interpolação trocadas no menu valem na hora (antes de pegar as imagens deste quadro)
            // MEDAROT_TROCAR_RES=quadro:escala[:interpolar 0/1] faz a mesma troca num quadro, para provas sem janela
            let (mut nova_res, mut nova_interp, mut novo_wide) = (None, None, None);
            if let Some(menu) = &emu.gpu_menu {
                let mut m = menu.lock().unwrap();
                (nova_res, nova_interp) = (m.resolucao_pendente.take(), m.interpolar_pendente.take());
                novo_wide = m.widescreen_pendente.take();
            }
            if let Some(n) = novo_wide {
                let aspecto = crate::config_jogo::widescreen_aspecto(n);
                if aspecto != emu.config.widescreen {
                    emu.config.widescreen = aspecto;
                    emu.pica.set_widescreen(aspecto);
                    emu.pacing.last_top = None;
                    emu.pacing.smooth = false;
                    emu.pacing.estado_smooth = EstadoSmooth::default();
                    emu.pacing.step = 0;
                    if let Some(presenter) = &mut emu.gpu_presenter {
                        use zakuro_gpu::Presenter;
                        presenter.set_top_width(aspecto.map_or(zakuro_gpu::backend::TOP_WIDTH, |a| 240.0 * a));
                    }
                    crate::info!("widescreen trocado ao vivo: {:?}", aspecto);
                }
            }
            static TROCA_ENV: std::sync::OnceLock<Option<(u64, u32, Option<bool>)>> = std::sync::OnceLock::new();
            if let Some((q, r, i)) = *TROCA_ENV.get_or_init(|| {
                let v = std::env::var("MEDAROT_TROCAR_RES").ok()?;
                let mut p = v.split(':');
                Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next().map(|x| x == "1")))
            }) {
                if emu.frames == q {
                    nova_res = Some(r);
                    nova_interp = i;
                }
            }
            static TROCAS_INTERP: std::sync::OnceLock<Vec<(u64, bool)>> = std::sync::OnceLock::new();
            if let Some((_, ligada)) = TROCAS_INTERP.get_or_init(|| {
                std::env::var("MEDAROT_TROCAR_INTERP").ok()
                    .and_then(|v| parse_trocas_interp(&v).ok())
                    .unwrap_or_default()
            }).iter().find(|(q, _)| *q == emu.frames) {
                nova_interp = Some(*ligada);
            }
            if let Some(r) = nova_res.map(|r| r.clamp(1, 4)).filter(|&r| r != emu.config.resolution) {
                let (program_id, device) = (emu.config.program_id, emu.config.shared_device.clone());
                match emu.pica.trocar_resolucao_vulkan(&mut emu.mem, lb, r, program_id, device) {
                    Ok(nome) => {
                        crate::info!("resolução interna trocada ao vivo para {r}x ({nome})");
                        emu.config.resolution = r;
                        emu.pacing.last_top = None;
                        emu.pacing.smooth = false;
                        emu.pacing.estado_smooth = EstadoSmooth::default();
                        emu.pacing.step = 0;
                    }
                    Err(e) => crate::warn!("não consegui trocar a resolução ao vivo: {e}"),
                }
            }
            if let Some(i) = nova_interp.filter(|&i| i != emu.config.interpolate) {
                emu.config.interpolate = i;
                let ligada = emu.pica.set_interpolation(i);
                emu.pacing.last_top = None;
                emu.pacing.smooth = false;
                emu.pacing.estado_smooth = EstadoSmooth::default();
                emu.pacing.step = 0;
                crate::info!("interpolação 60 FPS trocada ao vivo: pedido {i}, ligada {ligada}");
            }
            if let Some(presenter) = &mut emu.gpu_presenter {
                use zakuro_gpu::Presenter;
                if let Some(pending) = &emu.gpu_pending_resize {
                    if let Some((w, h)) = pending.lock().unwrap().take() {
                        presenter.resize(w, h);
                    }
                }
                if let Some(pending) = &emu.gpu_pending_layout {
                    if let Some(layout) = pending.lock().unwrap().take() {
                        presenter.set_layout(layout);
                    }
                }
                if let Some(vista) = &emu.gpu_painel {
                    let v = vista.lock().unwrap();
                    let q = v.tela.atual;
                    presenter.set_bottom_panel(v.retangulo.map(|r| (zakuro_gpu::backend::Viewport { x: r.x, y: r.y, width: r.largura, height: r.altura }, q.map_or(1.0, |q| q.opacidade))));
                    // fase E: os recortes da tela de baixo (região em uv 0..1, lugar na janela, opacidade)
                    presenter.set_bottom_crops(v.recortes.iter().map(|c| {
                        let (o, d) = (c.origem, c.destino);
                        (zakuro_gpu::backend::Viewport { x: d.x, y: d.y, width: d.largura, height: d.altura },
                         [o.x / 320.0, o.y / 240.0, (o.x + o.largura) / 320.0, (o.y + o.altura) / 240.0], c.opacidade)
                    }).collect());
                    // fase B: na tela única o painel oculto vira "só a tela de cima"; o modal escurece o topo
                    if v.unica {
                        let baixo = v.retangulo.is_some() || !v.recortes.is_empty();
                        presenter.set_layout(if baixo { zakuro_gpu::ScreenLayout::Single } else { zakuro_gpu::ScreenLayout::TopOnly });
                        presenter.set_top_dim(if v.tela.edicao { q.map_or(0.0, |q| q.escurecer).max(0.45) } else if v.retangulo.is_some() { q.map_or(0.0, |q| q.escurecer) } else { 0.0 });
                    } else {
                        presenter.set_top_dim(0.0);
                    }
                }
                let scale = emu.config.resolution;
                let top_gpu = emu.pica.gpu_screen(&mut emu.mem, lb, false, top_step);
                let bot_gpu = emu.pica.gpu_screen(&mut emu.mem, lb, true, None);

                let (top_fallback, bot_fallback);
                let (top_img, bot_img) = match (top_gpu, bot_gpu) {
                    (Some(t), Some(b)) => (
                        zakuro_gpu::ScreenImage { width: 400 * scale, height: 240 * scale, pixels: &[], gpu: Some(t) },
                        zakuro_gpu::ScreenImage { width: 320 * scale, height: 240 * scale, pixels: &[], gpu: Some(b) },
                    ),
                    _ => {
                        let (top_fb, tw, th) = emu.pica.screen_rgba(&mut emu.mem, lb, false);
                        let (bot_fb, bw, bh) = emu.pica.screen_rgba(&mut emu.mem, lb, true);
                        top_fallback = top_fb;
                        bot_fallback = bot_fb;
                        (
                            zakuro_gpu::ScreenImage { width: tw, height: th, pixels: &top_fallback, gpu: top_gpu },
                            zakuro_gpu::ScreenImage { width: bw, height: bh, pixels: &bot_fallback, gpu: bot_gpu },
                        )
                    }
                };
                let right_img = zakuro_gpu::ScreenImage { width: 400 * scale, height: 240 * scale, pixels: &[], gpu: None };
                // fase D: HUD de batalha próprio (tela única, painel oculto)
                let overlay = match &emu.gpu_painel {
                    Some(vista) => { let v = vista.lock().unwrap(); crate::hud_batalha::overlay_da_vista(&v) }
                    None => zakuro_gpu::Overlay::default(),
                };
                let mut overlay = overlay;
                if let Some(menu) = &emu.gpu_menu {
                    let mut m = menu.lock().unwrap();
                    if let Some((f, inteiro)) = m.filtro_pendente.take() {
                        presenter.set_scaling(f, inteiro);
                    }
                    if let Some(n) = m.nitidez_pendente.take() {
                        presenter.set_sharpness(n);
                    }
                    if let Some(d) = m.dithering_pendente.take() {
                        presenter.set_dither(crate::config_jogo::dither_niveis_de_cor(d));
                    }
                    if let Some(v) = m.volume_pendente.take() {
                        if let Some(audio) = &emu.audio {
                            audio.set_volume(v);
                        }
                    }
                    let (w, h) = m.tamanho;
                    crate::menu::acrescentar_ao_overlay(&mut overlay, &mut m, w, h);
                }
                let _ = presenter.present(top_img, bot_img, right_img, &overlay);
                if let Some(st) = emu.stat_tempo.as_mut() {
                    let step_idx = match top_step {
                        Some(0) => 0,
                        Some(1) => 1,
                        _ => 2,
                    };
                    st.on_present(step_idx);
                }
                if let Some(live) = &emu.live {
                    *live.frames_shown.lock().unwrap() += 1;
                    if live.quit.load(std::sync::atomic::Ordering::Relaxed) {
                        emu.stop = Some("janela fechada".to_owned());
                    }
                }
            } else if let Some(live) = emu.live.clone() {
                let lb = emu.config.linear_base;
                let (top, top_w, top_h) = emu.pica.screen_rgba(&mut emu.mem, lb, false);
                let (bottom, bot_w, bot_h) = emu.pica.screen_rgba(&mut emu.mem, lb, true);
                live.publish(&top, top_w, top_h, &bottom, bot_w, bot_h);
                if let Some(st) = emu.stat_tempo.as_mut() {
                    let step_idx = match top_step {
                        Some(0) => 0,
                        Some(1) => 1,
                        _ => 2,
                    };
                    st.on_present(step_idx);
                }
                if live.quit.load(std::sync::atomic::Ordering::Relaxed) {
                    emu.stop = Some("janela fechada".to_owned());
                }
            }

            abrir_menu_automatico(emu);
            let foto = emu.live.as_ref().map(|l| l.shot.swap(false, std::sync::atomic::Ordering::Relaxed)).unwrap_or(false);
            let dump_dir_opt = emu.config.dump_apresentado.clone().or_else(|| if foto { Some(std::path::PathBuf::from("capturas_fotos")) } else { None });
            if let Some(dump_dir) = &dump_dir_opt {
                let desde = emu.config.dump_desde.unwrap_or(0);
                let n = emu.config.dump_n.unwrap_or(usize::MAX);
                // MEDAROT_DUMP_QUADROS=q1,q2,... grava só esses quadros (provas por cena sem milhares de PNG)
                let lista = std::env::var("MEDAROT_DUMP_QUADROS").ok().map(|v| v.split(',').any(|q| q.trim().parse::<u64>().ok() == Some(emu.frames)));
                if foto || (lista.unwrap_or(true) && emu.frames >= desde && emu.pacing.dumped_count < n) {
                    let _ = std::fs::create_dir_all(dump_dir);
                    let (top_rgba, tw, th) = emu.pica.upright_screen_rgba(&mut emu.mem, lb, false, top_step)
                        .unwrap_or_else(|| emu.pica.screen_rgba(&mut emu.mem, lb, false));
                    let (bot_rgba, bw, bh) = emu.pica.upright_screen_rgba(&mut emu.mem, lb, true, None)
                        .unwrap_or_else(|| emu.pica.screen_rgba(&mut emu.mem, lb, true));

                    // fase A: na tela única a captura compõe o que a janela mostra (tela de cima + painel), não as duas empilhadas
                    // fase B: compõe com o painel da cena atual (já interpolado na transição), respeitando F3 (`miniatura`)
                    let (unica, miniatura) = match &emu.gpu_painel {
                        Some(vista) => {
                            let v = vista.lock().unwrap();
                            (if v.unica { v.tela.atual } else { None }, v.miniatura)
                        }
                        None => (None, true),
                    };
                    // fase E: recortes resolvidos no tamanho da captura (a mesma regra da janela, em outra escala)
                    let recs = match (&emu.gpu_painel, unica) {
                        (Some(vista), Some(_)) if miniatura => vista.lock().unwrap().tela.recortes_visiveis(crate::painel::Retangulo { x: 0.0, y: 0.0, largura: tw as f32, altura: th as f32 }),
                        _ => Vec::new(),
                    };
                    let (top_rgba, tw, th, bot_rgba, bw, bh) = match unica {
                        Some(quadro) => {
                            let mut img = if miniatura {
                                crate::painel::compor(&top_rgba, tw, th, &bot_rgba, bw, bh, &quadro)
                            } else {
                                top_rgba
                            };
                            crate::recortes::compor(&mut img, tw, th, &bot_rgba, bw, bh, &recs);
                            (img, tw, th, Vec::new(), 0, 0)
                        }
                        None => (top_rgba, tw, th, bot_rgba, bw, bh),
                    };
                    // fase D: a captura também mostra o HUD de batalha (mesma geometria da janela)
                    let mut top_rgba = top_rgba;
                    if unica.is_some() {
                        if let Some(vista) = &emu.gpu_painel {
                            let v = vista.lock().unwrap();
                            let topo = crate::painel::Retangulo { x: 0.0, y: 0.0, largura: tw as f32, altura: th as f32 };
                            crate::hud_batalha::desenhar_rgba(&mut top_rgba, tw, th, &crate::hud_batalha::da_vista(&v, topo));
                        }
                    }
                    let total_w = tw.max(bw);
                    let total_h = th + bh;
                    let mut comp = vec![0u8; (total_w * total_h * 4) as usize];
                    let top_ox = (total_w - tw) / 2;
                    for y in 0..th {
                        let src_start = (y * tw * 4) as usize;
                        let src_end = src_start + (tw * 4) as usize;
                        let dst_start = ((y * total_w + top_ox) * 4) as usize;
                        let dst_end = dst_start + (tw * 4) as usize;
                        comp[dst_start..dst_end].copy_from_slice(&top_rgba[src_start..src_end]);
                    }
                    let bot_ox = (total_w - bw) / 2;
                    for y in 0..bh {
                        let src_start = (y * bw * 4) as usize;
                        let src_end = src_start + (bw * 4) as usize;
                        let dst_start = (((th + y) * total_w + bot_ox) * 4) as usize;
                        let dst_end = dst_start + (bw * 4) as usize;
                        comp[dst_start..dst_end].copy_from_slice(&bot_rgba[src_start..src_end]);
                    }

                    if let Some(menu) = &emu.gpu_menu {
                        let m = menu.lock().unwrap();
                        if m.menu.aberto {
                            crate::menu::desenhar_rgba(&mut comp, total_w, total_h, &m.menu);
                        }
                    }

                    let (step_idx, t_str) = match top_step {
                        Some(0) => (0, "0.333"),
                        Some(1) => (1, "0.667"),
                        _ => (2, "1.000"),
                    };
                    let fname = format!(
                        "apresentado_{:06}_jogo_{:06}_passo_{}_t_{}_smooth_{}.png",
                        emu.frames + 1,
                        emu.pacing.game_frame,
                        step_idx,
                        t_str,
                        emu.pacing.smooth
                    );
                    let _ = crate::gpu::save_png(&dump_dir.join(fname), &comp, total_w, total_h);
                    emu.pacing.dumped_count += 1;
                }
            }
            emu.frames += 1;
            if emu.frames % 60 == 0 {
                if emu.config.interpolate {
                    info!("quadro {} (60 FPS: {} interpolados / {} apresentados, smooth={}, matches={:?})",
                        emu.frames, emu.pacing.shown_interpolated, emu.pacing.shown_total, emu.pacing.smooth, emu.pacing.matches);
                } else {
                    info!("quadro {} ({} pedidos IPC, {} SVCs)", emu.frames, emu.stats.ipc_total, emu.stats.svcs.values().sum::<u64>());
                }
            }
            if !emu.clock.fast {
                // Em tempo real: apresenta no máximo 1 VBlank por volta do laço,
                // mantendo cadência uniforme de 16,67 ms e impedindo rajadas (intervalo 0 ms).
                break;
            }
        }
        emu.kernel.wake_timeouts(now);
        if emu.kernel.live_threads() == 0 {
            emu.stop = Some("todas as threads terminaram".to_owned());
            break;
        }
        let previous = emu.kernel.current;
        match emu.kernel.schedule(now) {
            Some(thread) => {
                if previous != Some(thread) {
                    emu.stats.thread_switches += 1;
                    debug!("roda {}", emu.kernel.threads[thread].name);
                }
                run_slice(raw, thread);
            }
            None => idle(emu),
        }
    }
    if let Some(st) = emu.stat_tempo.as_mut() {
        st.finish();
    }
    if let Some(sd) = emu.stat_draws.as_mut() {
        let tw = emu.pica.sem_par_twinned();
        sd.finish(tw);
    }
}

/// todas esperam: dorme (ou pula o relógio no modo rápido) até o próximo VBlank ou prazo
/// Item "Jogar online" do menu: liga a sala (se ainda não estiver ligado por --sala) e troca o botão Story do título
/// pelo descritor de `Seq_InWireless` (o botão 通信プレイ original é só uma trava visual). Idempotente.
/// Apelido trocado pelo menu: vale no save (arquivo), na cópia que o jogo já carregou e na sala.
fn aplicar_apelido_se_mudou(emu: &mut Emu) {
    if !crate::menu::APELIDO_MUDOU.swap(false, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(menu) = &emu.gpu_menu else { return };
    let apelido = menu.lock().unwrap().menu.apelido_atual();
    emu.config.apelido = apelido.clone();
    emu.config.apelido_config = Some(apelido.clone());
    let _ = crate::apelido::gravar_nome_no_arquivo(&emu.config.save.join("all.dat"), &apelido);
    let n = crate::apelido::gravar_nome_na_memoria(&mut emu.mem, &apelido);
    crate::info!("apelido '{apelido}': {n} cópia(s) do save na memória atualizada(s)");
}

/// Troca para o save separado com todas as peças: as gravações do jogo vão para a pasta `-online` (cópia do save do
/// jogador com tudo liberado; o progresso normal fica intacto) e a cópia que o jogo já carregou na memória é liberada.
fn usar_save_liberado(emu: &mut Emu) {
    let modelo = crate::apelido::localizar_modelo();
    let destino = match crate::apelido::preparar_save_liberado(&emu.services.fs.save, modelo.as_deref()) {
        Ok(d) => d,
        Err(e) => {
            crate::error!("não foi possível preparar o save online: {e}");
            return;
        }
    };
    emu.services.fs.save = destino.clone();
    emu.config.save = destino.clone();
    let n = crate::apelido::liberar_pecas_na_memoria(&mut emu.mem);
    crate::info!("save online com todas as peças em {}: {n} cópia(s) na memória liberada(s)", destino.display());
}

fn entrar_online_se_pedido(emu: &mut Emu) {
    if !crate::menu::ENTRAR_ONLINE.swap(false, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if crate::menu::ENTRAR_ONLINE_LIBERADO.swap(false, std::sync::atomic::Ordering::Relaxed) {
        usar_save_liberado(emu);
    }
    if emu.services.room.is_none() {
        let sala = emu.config.sala.clone().unwrap_or_else(crate::config::servidor_padrao);
        match emu.config.conectar_sala(&sala) {
            Ok(conn) => {
                crate::info!("conectado à sala em {sala} como {}", emu.config.apelido);
                emu.services.room = Some(conn.link());
                emu.conexao_online = Some(conn);
            }
            Err(error) => {
                crate::error!("não foi possível conectar à sala em {sala}: {error}");
                return;
            }
        }
    }
    let hex = crate::config::POKE_ONLINE.rsplit(':').next().unwrap_or("");
    let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()).collect();
    emu.mem.write_bytes(0x0045_4940, &bytes);
    crate::info!("modo online: botão Story do título agora abre o 通信対戦");
}

/// `--abrir-menu-no-quadro N`: abre o menu sozinho (provas sem janela). Cria o estado do menu se não houver janela.
fn abrir_menu_automatico(emu: &mut Emu) {
    let Some(n) = emu.config.abrir_menu_no_quadro else { return };
    if emu.gpu_menu.is_none() {
        let est = crate::menu::EstadoMenuGpu::novo(&emu.config, true);
        emu.gpu_menu = Some(std::sync::Arc::new(std::sync::Mutex::new(est)));
    }
    if let Some(menu) = &emu.gpu_menu {
        let mut m = menu.lock().unwrap();
        if !m.auto_aberto && emu.frames + 1 >= n {
            m.auto_aberto = true;
            m.menu.aberto = true;
        }
    }
}

fn idle(emu: &mut Emu) {
    let now = emu.clock.now();
    let deadline = emu.kernel.next_deadline().map_or(emu.next_vblank.min(emu.next_audio), |at| at.min(emu.next_vblank).min(emu.next_audio));
    if deadline <= now {
        return;
    }
    if emu.clock.fast {
        emu.clock.skip_to(deadline);
    } else {
        let remaining_nanos = ticks_to_nanos(deadline - now);
        if remaining_nanos > 2_000_000 {
            let sleep_nanos = (remaining_nanos - 1_000_000).min(2_000_000);
            std::thread::sleep(std::time::Duration::from_nanos(sleep_nanos));
        } else if remaining_nanos > 200_000 {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
}

/// uma fatia da thread: código até a próxima SVC, o fim do orçamento ou um erro
fn run_slice(raw: *mut Emu, thread: usize) {
    // seguro: o Context vive num bloco próprio da thread, que só some quando a Thread some (nunca durante a fatia)
    let ctx: *mut Context = unsafe { (&(*raw).kernel.threads)[thread].ctx() };
    unsafe {
        (*ctx).budget = (*raw).config.slice;
        (*ctx).user = raw as *mut c_void;
    }
    loop {
        let (pc, thumb) = unsafe { ((*ctx).r[15], (*ctx).thumb) };
        if pc & !1 == THREAD_EXIT_MAGIC {
            let emu = unsafe { &mut *raw };
            info!("a thread {} voltou da entrada, termina", emu.kernel.threads[thread].name);
            emu.kernel.end_thread(thread);
            return;
        }
        let address = pc | thumb as u32;
        let code = unsafe { (*raw).lib.lookup(address) };
        let Some(code) = code else {
            // sem função recompilada neste endereço: interpreta uma instrução e volta ao laço
            let emu = unsafe { &mut *raw };
            emu.interpretadas += 1;
            let exit = unsafe { crate::interp::step_one(&mut emu.cpu, &mut emu.mem, &mut *ctx, pc & !1) };
            unsafe { (*ctx).budget -= 1 };
            match exit {
                None => {
                    if unsafe { (*ctx).budget } <= 0 {
                        return;
                    }
                    continue;
                }
                Some(zakuro_cpu::Exit::Supervisor(n)) => {
                    crate::svc::dispatch(emu, n);
                    return;
                }
                Some(outro) => {
                    let regs = emu.regs(thread);
                    emu.fatal(format!(
                        "o interpretador parou em 0x{pc:08X} ({}) na thread {}: {outro:?}; lr=0x{:08X} sp=0x{:08X}",
                        if thumb != 0 { "Thumb" } else { "ARM" },
                        emu.kernel.threads[thread].name,
                        regs[14],
                        regs[13]
                    ));
                    return;
                }
            }
        };
        unsafe {
            (*ctx).exit = EXIT_NONE;
            (*ctx).depth = 0;
            (*ctx).stack_limit = recomp_abi::stack_limit();
            // seguro: o código veio da biblioteca e o Context está como ela espera, user apontando para o Emu
            // onde ele foi está no Context, o valor de retorno é só para outro código
            code(ctx);
        }
        let emu = unsafe { &mut *raw };
        emu.stats.slices += 1;
        if emu.stop.is_some() {
            return;
        }
        if let Some(zakuro_cpu::Exit::Supervisor(n)) = emu.pending.take() {
            crate::svc::dispatch(emu, n);
            return;
        }
        match unsafe { (*ctx).exit } {
            EXIT_SVC => {
                let number = unsafe { (*ctx).svc };
                crate::svc::dispatch(emu, number);
                return;
            }
            EXIT_BUDGET => return,
            _ => {
                if unsafe { (*ctx).budget } <= 0 {
                    return;
                }
            }
        }
    }
}
