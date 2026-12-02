//! hid:USER: memória compartilhada zerada (sem entrada) e os cinco eventos (ref/zakuro/services/hid.rs:101-189)

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::{KObject, ObjectId, ResetType, SharedMemory};
use crate::memory::PAGE_SIZE;

pub const SHARED_MEMORY_SIZE: u32 = 0x2B0;

/// o que o quadro recebe de entrada (botões do 3DS, analógico, toque)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct InputState {
    pub buttons: u32,
    pub circle_x: f32,
    pub circle_y: f32,
    pub touch: Option<(u16, u16)>,
}

/// entradas de um arquivo de replay do Zakuro: `clock N` e depois uma linha por mudança
/// `quadro botões(hex) círculoX círculoY toqueX toqueY ...` (ref/zakuro/replay.rs)
#[derive(Default)]
pub struct Replay {
    changes: Vec<(u64, InputState)>,
    next: usize,
    current: InputState,
}

impl Replay {
    pub fn open(path: &std::path::Path) -> Result<Replay, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut lines = text.lines();
        lines.next();
        let mut changes = Vec::new();
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 {
                return Err(format!("replay malformado: {line}"));
            }
            let bad = || format!("replay malformado: {line}");
            let (tx, ty): (i32, i32) = (f[4].parse().map_err(|_| bad())?, f[5].parse().map_err(|_| bad())?);
            changes.push((
                f[0].parse().map_err(|_| bad())?,
                InputState {
                    buttons: u32::from_str_radix(f[1], 16).map_err(|_| bad())?,
                    circle_x: f[2].parse().map_err(|_| bad())?,
                    circle_y: f[3].parse().map_err(|_| bad())?,
                    touch: (tx >= 0).then_some((tx as u16, ty as u16)),
                },
            ));
        }
        Ok(Replay { changes, next: 0, current: InputState::default() })
    }

    pub fn input(&mut self, frame: u64) -> InputState {
        while let Some(&(start, input)) = self.changes.get(self.next) {
            if start > frame {
                break;
            }
            self.current = input;
            self.next += 1;
        }
        self.current
    }
}

#[derive(Default)]
pub struct HidState {
    pub shared_memory: Option<u32>,
    pub mapped_at: Option<u32>,
    pub events: Vec<(ObjectId, u32)>,
    pub paddr: u32,
    pub previous: u32,
    pub pad_index: u32,
    pub touch_index: u32,
    pub reset_ticks: [(u64, u64); 2],
    pub replay: Option<Replay>,
}

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    match command {
        // GetIPCHandles => memória compartilhada e cinco eventos
        0x000A => {
            let Some(shared) = ensure(emu) else {
                buffer.reply_error(&mut emu.mem, command, crate::kernel::result::OUT_OF_MEMORY);
                return true;
            };
            let mut words = vec![Header::new(command, 1, 7).0, 0, Descriptor::handles(6), shared];
            words.extend(emu.services.hid.events.iter().map(|&(_, handle)| handle));
            for (i, value) in words.into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // EnableAccelerometer, DisableAccelerometer, EnableGyroscopeLow, DisableGyroscopeLow
        0x0011..=0x0014 => buffer.reply(&mut emu.mem, command, &[]),
        // GetGyroscopeLowRawToDpsCoefficient
        0x0015 => buffer.reply(&mut emu.mem, command, &[14.375f32.to_bits()]),
        // GetGyroscopeLowCalibrateParam
        0x0016 => buffer.reply(&mut emu.mem, command, &[0, 0, 0, 0, 0]),
        // GetSoundVolume
        0x0017 => buffer.reply(&mut emu.mem, command, &[0x3F]),
        _ => return false,
    }
    true
}

fn ensure(emu: &mut Emu) -> Option<u32> {
    if let Some(handle) = emu.services.hid.shared_memory {
        return Some(handle);
    }
    let paddr = emu.mem.base.alloc_bottom(PAGE_SIZE)?;
    emu.mem.zero_phys(paddr, PAGE_SIZE);
    emu.services.hid.paddr = paddr;
    let block = SharedMemory { name: "HID".into(), address: 0, size: SHARED_MEMORY_SIZE, paddr, mapped_at: None };
    let (_, handle) = emu.kernel.create_handle(KObject::SharedMemory(block), "HID shared memory");
    emu.services.hid.shared_memory = Some(handle);
    for name in ["HID:PadOrTouch1", "HID:PadOrTouch2", "HID:Accelerometer", "HID:Gyroscope", "HID:DebugPad"] {
        let (object, handle) = emu.kernel.create_event(ResetType::OneShot, name);
        // sinalizados todo quadro, o serviço segura uma referência
        emu.kernel.objects.add_ref(object);
        emu.services.hid.events.push((object, handle));
    }
    Some(handle)
}

const PAD_BASE: u32 = 0x00;
const TOUCH_BASE: u32 = 0xA8;
const SECTION_ENTRIES: u32 = 0x28;
const C_STICK_E_ZL_ZR: u32 = (1 << 14) | (1 << 15) | (1 << 24) | (1 << 25) | (1 << 26) | (1 << 27);

fn put32(emu: &mut Emu, paddr: u32, value: u32) {
    emu.mem.write_phys(paddr, &value.to_le_bytes());
}

fn put16(emu: &mut Emu, paddr: u32, value: u16) {
    emu.mem.write_phys(paddr, &value.to_le_bytes());
}

/// cabeçalho de seção: ticks do último reinício do anel (o atual e o anterior) e o índice da amostra (ref/zakuro/services/hid.rs:229)
fn write_section_header(emu: &mut Emu, section: u32, which: usize, index: u32, tick: u64) {
    let ticks = &mut emu.services.hid.reset_ticks[which];
    if index == 0 {
        *ticks = (tick & 0x7FFF_FFFF_FFFF_FFFF, ticks.0);
    }
    let (latest, previous) = *ticks;
    put32(emu, section, latest as u32);
    put32(emu, section + 4, (latest >> 32) as u32);
    put32(emu, section + 8, previous as u32);
    put32(emu, section + 12, (previous >> 32) as u32);
    put32(emu, section + 0x10, index);
}

/// acrescenta uma amostra em cada anel e sinaliza os eventos do pad e do toque (ref/zakuro/services/hid.rs:243)
pub fn vblank(emu: &mut Emu) {
    let base = emu.services.hid.paddr;
    if base != 0 {
        let frame = emu.frames;
        let input = if let Some(live) = &emu.live {
            let mut input = *live.input.lock().unwrap();
            // janela ao vivo com --replay: a entrada do replay soma com a do teclado/mouse (teclado e toque ao vivo têm prioridade),
            // para ver as rotas automáticas rodando na janela e poder assumir os controles a qualquer momento
            if let Some(replay) = emu.services.hid.replay.as_mut() {
                let rota = replay.input(frame);
                input.buttons |= rota.buttons;
                if input.circle_x == 0.0 && input.circle_y == 0.0 {
                    input.circle_x = rota.circle_x;
                    input.circle_y = rota.circle_y;
                }
                if input.touch.is_none() {
                    input.touch = rota.touch;
                }
            }
            input
        } else {
            let mut input = match emu.services.hid.replay.as_mut() {
                Some(replay) => replay.input(frame),
                None => InputState::default(),
            };
            // fase E (prova sem janela): MEDAROT_CLIQUE=q0-q1:fx:fy simula o clique do mouse nesse ponto da tela única
            // (fração da imagem apresentada), convertido em toque pelo mesmo caminho da janela (`VistaPainel::toque`)
            for &(q0, q1, fx, fy) in cliques_simulados() {
                if frame >= q0 && frame <= q1 {
                    if let Some(vista) = &emu.gpu_painel {
                        let v = vista.lock().unwrap();
                        let t = v.toque(v.topo.x + fx * v.topo.largura, v.topo.y + fy * v.topo.altura);
                        if frame == q0 {
                            eprintln!("CLIQUE quadro {frame} ({fx}, {fy}) cena {} -> toque {t:?}", v.tela.cena.nome());
                        }
                        input.touch = t;
                    }
                }
            }
            input
        };
        if let Some((out, last)) = emu.record.as_mut() {
            if *last != Some(input) {
                use std::io::Write;
                let (tx, ty) = input.touch.map_or((-1, -1), |(x, y)| (x as i32, y as i32));
                let _ = writeln!(out, "{frame} {:x} {} {} {tx} {ty} 0.0 0.0 0.0 0.0", input.buttons, input.circle_x, input.circle_y);
                let _ = out.flush();
                *last = Some(input);
            }
        }
        let tick = emu.clock.now();
        let mut buttons = input.buttons & !C_STICK_E_ZL_ZR;
        // o driver monta os bits de direção do analógico a partir dos eixos
        if input.circle_x > 0.5 {
            buttons |= 1 << 28;
        }
        if input.circle_x < -0.5 {
            buttons |= 1 << 29;
        }
        if input.circle_y > 0.5 {
            buttons |= 1 << 30;
        }
        if input.circle_y < -0.5 {
            buttons |= 1 << 31;
        }
        let previous = emu.services.hid.previous;
        let additions = buttons & !previous;
        let removals = !buttons & previous;
        emu.services.hid.previous = buttons;
        let next = (emu.services.hid.pad_index + 1) % 8;
        emu.services.hid.pad_index = next;
        write_section_header(emu, base + PAD_BASE, 0, next, tick);
        put32(emu, base + PAD_BASE + 0x1C, buttons);
        let cx = (input.circle_x.clamp(-1.0, 1.0) * 150.0) as i16;
        let cy = (input.circle_y.clamp(-1.0, 1.0) * 150.0) as i16;
        let entry = base + PAD_BASE + SECTION_ENTRIES + next * 0x10;
        put32(emu, entry, buttons);
        put32(emu, entry + 4, additions);
        put32(emu, entry + 8, removals);
        put16(emu, entry + 12, cx as u16);
        put16(emu, entry + 14, cy as u16);
        let touch_next = (emu.services.hid.touch_index + 1) % 8;
        emu.services.hid.touch_index = touch_next;
        write_section_header(emu, base + TOUCH_BASE, 1, touch_next, tick);
        let touch_entry = base + TOUCH_BASE + 0x20 + touch_next * 8;
        match input.touch {
            Some((x, y)) => {
                put16(emu, touch_entry, x);
                put16(emu, touch_entry + 2, y);
                put32(emu, touch_entry + 4, 1);
            }
            None => {
                put16(emu, touch_entry, 0);
                put16(emu, touch_entry + 2, 0);
                put32(emu, touch_entry + 4, 0);
            }
        }
    }
    let events: Vec<ObjectId> = emu.services.hid.events.iter().take(2).map(|&(object, _)| object).collect();
    for object in events {
        emu.kernel.signal_event(object);
    }
}

/// MEDAROT_CLIQUE=q0-q1:fx:fy[;q0-q1:fx:fy...] (fase E, só para provas sem janela)
fn cliques_simulados() -> &'static [(u64, u64, f32, f32)] {
    static C: std::sync::OnceLock<Vec<(u64, u64, f32, f32)>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let um = |v: &str| -> Option<(u64, u64, f32, f32)> {
            let mut p = v.split(':');
            let (q0, q1) = p.next()?.split_once('-')?;
            Some((q0.parse().ok()?, q1.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?))
        };
        std::env::var("MEDAROT_CLIQUE").map(|v| v.split(';').filter_map(um).collect()).unwrap_or_default()
    })
}
