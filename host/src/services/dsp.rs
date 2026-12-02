//! dsp::DSP com vozes, mixer e resposta AAC no pipe binário.
//! O dsp.rs do Zakuro não foi copiado para ref/ (NÃO ACHEI); a resposta AAC segue ref/dsp_aac_zakuro.rs.

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::{ObjectId, ResetType};
use crate::memory::DSP_VADDR;

#[derive(Default)]
pub struct DspState {
    pub semaphore_event: Option<u32>,
    /// eventos que o jogo registrou para interrupções do DSP
    pub interrupts: Vec<ObjectId>,
    pub pipe_reads: u64,
    /// o DSP foi inicializado pelo pipe de áudio; as filas de leitura de cada pipe
    pub running: bool,
    pub pipes: [Vec<u8>; 8],
    pub semaphore_mask: u32,
    pub semaphore_value: u32,
    voices: super::dsp_voices::Voices,
    mixer: super::dsp_mixer::Mixer,
    pub aac: super::dsp_aac::Aac,
}

const PIPE_AUDIO: u32 = 2;
const PIPE_BINARY: u32 = 3;

/// endereços (na memória de dados do DSP) das estruturas que o firmware expõe (ref/zakuro dsp.rs `layout`)
const ENDERECOS: [u16; 15] = [0xBFFF, 0x9E92, 0x8680, 0xA792, 0x9430, 0x8400, 0x8540, 0x9492, 0x8710, 0x8410, 0xA912, 0xAA12, 0xAAD2, 0xAC52, 0xAC5C];

/// o sinal do semáforo: o firmware devolve a máscara como satisfeita e acorda os eventos (zakuro dsp.rs `signal_semaphore`)
pub fn signal_semaphore(emu: &mut Emu) {
    emu.services.dsp.semaphore_value = emu.services.dsp.semaphore_mask;
    if let Some(handle) = emu.services.dsp.semaphore_event {
        if let Some(object) = emu.kernel.resolve(handle) {
            emu.kernel.signal_event(object);
        }
    }
    let events = emu.services.dsp.interrupts.clone();
    for object in events {
        emu.kernel.signal_event(object);
    }
}

fn dram_to_arm(address: u16) -> u32 {
    DSP_VADDR + ((address as u32) << 1) + 0x4_0000
}

/// um quadro de áudio (160 amostras a 32728 Hz = 1.310.720 ticks): as vozes tocam e o mixer mistura (ref/zakuro dsp.rs `advance`),
/// o resultado vai para a saída de som, e o firmware sinaliza o semáforo
pub fn audio_frame(emu: &mut Emu) {
    if emu.services.dsp.running {
        let voices = super::dsp_voices::Layout {
            configurations: dram_to_arm(0x9E92),
            statuses: dram_to_arm(0x8680),
            coefficients: dram_to_arm(0xA792),
            frame_counter: dram_to_arm(0xBFFF),
        };
        let mixer = super::dsp_mixer::Layout {
            configuration: dram_to_arm(0x9430),
            final_samples: dram_to_arm(0x8540),
            intermediate_samples: dram_to_arm(0x9492),
        };
        let read = super::dsp_voices::current_region(&mut emu.mem, voices);
        let dsp = &mut emu.services.dsp;
        let mixes = dsp.voices.tick(&mut emu.mem, voices);
        let frame = dsp.mixer.tick(&mut emu.mem, mixer, read, mixes);
        if let Some(audio) = &emu.audio {
            audio.push(&frame);
        }
        if let Some(wav) = emu.wav.as_mut() {
            wav.extend_from_slice(&frame);
        }
    }
    signal_semaphore(emu);
}

fn write_pipe(emu: &mut Emu, channel: u32, data: &[u8]) {
    if channel == PIPE_BINARY {
        let response = super::dsp_aac::answer(emu, data);
        emu.services.dsp.pipes[PIPE_BINARY as usize] = response.to_vec();
        signal_semaphore(emu);
        return;
    }
    if channel != PIPE_AUDIO || data.is_empty() {
        return;
    }
    match data[0] {
        // inicializar: o firmware responde com a quantidade e os endereços das estruturas
        0 => {
            for pipe in emu.services.dsp.pipes.iter_mut() {
                pipe.clear();
            }
            let mut response = Vec::with_capacity(2 + ENDERECOS.len() * 2);
            response.extend_from_slice(&(ENDERECOS.len() as u16).to_le_bytes());
            for address in ENDERECOS {
                response.extend_from_slice(&address.to_le_bytes());
            }
            emu.services.dsp.pipes[PIPE_AUDIO as usize] = response;
            emu.services.dsp.running = true;
        }
        1 | 3 => emu.services.dsp.running = false,
        2 => emu.services.dsp.running = true,
        other => debug!("DSP: mudança de estado desconhecida {other}"),
    }
    signal_semaphore(emu);
}

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    match command {
        // SetSemaphore(u16)
        0x0007 => buffer.reply(&mut emu.mem, command, &[]),
        // ConvertProcessAddressFromDspDram(endereço) => (endereço << 1) + DSP RAM + 0x40000
        0x000C => {
            let address = buffer.get(&mut emu.mem, 1);
            buffer.reply(&mut emu.mem, command, &[(address << 1).wrapping_add(DSP_VADDR + 0x4_0000)]);
        }
        // WriteProcessPipe(canal, tamanho, buffer estático)
        0x000D => {
            let channel = buffer.get(&mut emu.mem, 1);
            let size = buffer.get(&mut emu.mem, 2);
            let data = crate::services::read_static(emu, buffer, 3, size);
            debug!("DSP: pipe {channel} recebeu {:02X?}", &data[..data.len().min(16)]);
            write_pipe(emu, channel, &data);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // ReadPipe / ReadPipeIfPossible(canal, peer, tamanho) => os bytes da fila do pipe
        0x000E | 0x0010 => {
            let channel = buffer.get(&mut emu.mem, 1);
            let size = (buffer.get(&mut emu.mem, 3) & 0xFFFF) as usize;
            emu.services.dsp.pipe_reads += 1;
            let queue = emu.services.dsp.pipes.get_mut(channel as usize);
            let data: Vec<u8> = match queue {
                Some(queue) => {
                    let count = size.min(queue.len());
                    queue.drain(..count).collect()
                }
                None => Vec::new(),
            };
            let (pointer, _) = buffer.static_buffer(&mut emu.mem, 0);
            if pointer != 0 && !data.is_empty() {
                emu.mem.write_bytes(pointer, &data);
            }
            let count = data.len() as u32;
            for (i, value) in [Header::new(command, 2, 2).0, 0, count, Descriptor::static_buffer(count, 0), pointer].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // GetPipeReadableSize(canal, peer)
        0x000F => {
            let channel = buffer.get(&mut emu.mem, 1);
            let size = emu.services.dsp.pipes.get(channel as usize).map_or(0, |p| p.len()) as u32;
            buffer.reply(&mut emu.mem, command, &[size]);
        }
        // RecvData(registro) => 0 com o DSP rodando, 1 sem ele; RecvDataIsReady, SendDataIsEmpty => 1
        0x0001 => {
            let value = if emu.services.dsp.running { 0 } else { 1 };
            buffer.reply(&mut emu.mem, command, &[value]);
        }
        0x0002 | 0x0004 | 0x000B => buffer.reply(&mut emu.mem, command, &[1]),
        // GetSemaphore
        0x0008 => {
            let value = emu.services.dsp.semaphore_value;
            buffer.reply(&mut emu.mem, command, &[value]);
        }
        // SendData, SendFifoEx, ClearSemaphore, MaskSemaphore
        0x0003 | 0x0005 | 0x0009 | 0x000A => buffer.reply(&mut emu.mem, command, &[]),
        // RecvFifoEx
        0x0006 => buffer.reply(&mut emu.mem, command, &[0]),
        // LoadComponent(tamanho, máscaras, buffer mapeado) => carregado
        0x0011 => {
            let (descriptor, pointer) = (buffer.get(&mut emu.mem, 4), buffer.get(&mut emu.mem, 5));
            for (i, value) in [Header::new(command, 2, 2).0, 0, 1, descriptor, pointer].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // FlushDataCache, InvalidateDataCache
        0x0013 | 0x0014 => buffer.reply(&mut emu.mem, command, &[]),
        // RegisterInterruptEvents(interrupção, canal, evento)
        0x0015 => {
            let handle = buffer.get(&mut emu.mem, 4);
            if let Some(object) = emu.kernel.resolve(handle) {
                emu.kernel.objects.add_ref(object);
                emu.services.dsp.interrupts.push(object);
            }
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // GetSemaphoreEventHandle => um evento de verdade
        0x0016 => {
            let handle = match emu.services.dsp.semaphore_event {
                Some(handle) => handle,
                None => {
                    let (_, handle) = emu.kernel.create_event(ResetType::OneShot, "DSP:semaphore");
                    emu.services.dsp.semaphore_event = Some(handle);
                    handle
                }
            };
            for (i, value) in [Header::new(command, 1, 2).0, 0, Descriptor::handles(1), handle].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // SetSemaphoreMask(u16)
        0x0017 => {
            emu.services.dsp.semaphore_mask = buffer.get(&mut emu.mem, 1);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // GetHeadphoneStatus => sem fone
        0x001F => buffer.reply(&mut emu.mem, command, &[0]),
        _ => return false,
    }
    true
}

/// só com --dsp-irq: sinaliza os eventos registrados uma vez por quadro (INFERÊNCIA, o DSP real sinaliza por quadro de áudio)
pub fn vblank(emu: &mut Emu) {
    let events = emu.services.dsp.interrupts.clone();
    for object in events {
        emu.kernel.signal_event(object);
    }
}
