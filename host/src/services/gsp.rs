//! gsp::Gpu sem GPU: os comandos são aceitos e descartados, a fila de GX é consumida e cada comando
//! posta a interrupção que a GPU postaria ao terminar; a cada VBlank, PDC0 e PDC1 e a troca de framebuffer
//! é dada como feita. Layout da memória compartilhada como ref/zakuro/services/gsp.rs:10-23, 444-472, 494-605

use std::collections::BTreeMap;

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::{KObject, ObjectId, SharedMemory};

pub const SHARED_MEMORY_SIZE: u32 = 0x1000;
const COMMAND_BUFFER_BASE: u32 = 0x800;
const COMMAND_BUFFER_STRIDE: u32 = 0x200;
const INTERRUPT_QUEUE_STRIDE: u32 = 0x40;
const FRAMEBUFFER_INFO_BASE: u32 = 0x200;
const FRAMEBUFFER_INFO_CLIENT_STRIDE: u32 = 0x80;
const FRAMEBUFFER_INFO_SCREEN_STRIDE: u32 = 0x40;
const FRAMEBUFFER_ENTRY_BASE: u32 = 0x04;
const FRAMEBUFFER_ENTRY_STRIDE: u32 = 0x1C;

/// as interrupções que o GSP repassa (ref/zakuro/services/gsp.rs:25-40)
pub const PSC0: u8 = 0;
pub const PSC1: u8 = 1;
pub const PDC0: u8 = 2;
pub const PDC1: u8 = 3;
pub const PPF: u8 = 4;
pub const P3D: u8 = 5;
pub const DMA: u8 = 6;

#[derive(Default)]
pub struct GspState {
    /// handle e físico do bloco compartilhado
    pub shared_memory: Option<(u32, u32)>,
    pub mapped_at: Option<u32>,
    pub interrupt_event: Option<ObjectId>,
    pub thread_index: u32,
    /// comandos GX consumidos, por id
    pub gx: BTreeMap<u8, u64>,
    pub interrupts: u64,
}

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    match command {
        // WriteHWRegs(offset, tamanho, buffer), WriteHWRegsWithMask(+máscara), WriteHWRegRepeat (ref/zakuro/services/gsp.rs:105-137, 474)
        0x0001..=0x0003 => {
            let offset = buffer.get(&mut emu.mem, 1);
            let size = buffer.get(&mut emu.mem, 2);
            let source = buffer.get(&mut emu.mem, 4);
            if command == 0x0003 {
                for i in 0..size / 4 {
                    let value = emu.mem.read32(source + i * 4);
                    emu.pica.gpu.write_external(offset, value);
                }
            } else if offset >= 0x42_0000 || size > 0x80 {
                warn!("gsp WriteHWRegs fora da faixa: offset 0x{offset:X} tamanho 0x{size:X}");
            } else {
                let mask = (command == 0x0002).then(|| buffer.get(&mut emu.mem, 6));
                for i in 0..size / 4 {
                    let value = emu.mem.read32(source + i * 4);
                    let register = offset + i * 4;
                    match mask {
                        Some(mask_pointer) => {
                            let mask = emu.mem.read32(mask_pointer + i * 4);
                            let old = emu.pica.gpu.read_external(register);
                            emu.pica.gpu.write_external(register, (old & !mask) | (value & mask));
                        }
                        None => emu.pica.gpu.write_external(register, value),
                    }
                }
            }
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // ReadHWRegs(offset, tamanho) => zeros no buffer estático 0
        0x0004 => {
            let size = buffer.get(&mut emu.mem, 2).min(0x80);
            let (pointer, _) = buffer.static_buffer(&mut emu.mem, 0);
            if pointer != 0 {
                let offset = buffer.get(&mut emu.mem, 1);
                for i in 0..size / 4 {
                    let value = emu.pica.gpu.read_external(offset + i * 4);
                    emu.mem.write32(pointer + i * 4, value);
                }
            }
            buffer.set(&mut emu.mem, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut emu.mem, 1, 0);
            buffer.set(&mut emu.mem, 2, Descriptor::static_buffer(size, 0));
            buffer.set(&mut emu.mem, 3, pointer);
        }
        // SetBufferSwap(tela, FrameBufferInfo) (ref/zakuro/services/gsp.rs:156-172)
        0x0005 => {
            let lb = emu.config.linear_base;
            let (screen, active) = (buffer.get(&mut emu.mem, 1), buffer.get(&mut emu.mem, 2));
            let left = crate::gpu::virtual_to_physical(lb, buffer.get(&mut emu.mem, 3));
            let right = crate::gpu::virtual_to_physical(lb, buffer.get(&mut emu.mem, 4));
            let (stride, format) = (buffer.get(&mut emu.mem, 5), buffer.get(&mut emu.mem, 6));
            emu.pica.set_framebuffer(screen, active, left, right, stride, format);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // FlushDataCache, InvalidateDataCache, RegisterInterruptEvents, SetLcdForceBlack
        0x0008..=0x000B => buffer.reply(&mut emu.mem, command, &[]),
        // SetCommandList (imediato) => P3D
        0x0006 => {
            let lb = emu.config.linear_base;
            let address = crate::gpu::virtual_to_physical(lb, buffer.get(&mut emu.mem, 1) & !7);
            let size = buffer.get(&mut emu.mem, 2) & !3;
            emu.pica.submit_list(&mut emu.mem, lb, address, size);
            interrupt(emu, P3D);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // RequestDma (imediato)
        0x0007 => {
            let (source, destination, size) = (buffer.get(&mut emu.mem, 1), buffer.get(&mut emu.mem, 2), buffer.get(&mut emu.mem, 3));
            dma(emu, source, destination, size);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // TriggerCmdReqQueue
        0x000C => {
            consume_queue(emu);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // SetDisplayTransfer(entrada, saída, dim entrada, dim saída, flags) (ref/zakuro/services/gsp.rs:212-224)
        0x000D => {
            let lb = emu.config.linear_base;
            let input = crate::gpu::virtual_to_physical(lb, buffer.get(&mut emu.mem, 1));
            let output = crate::gpu::virtual_to_physical(lb, buffer.get(&mut emu.mem, 2));
            let (input_dim, output_dim, flags) = (buffer.get(&mut emu.mem, 3), buffer.get(&mut emu.mem, 4), buffer.get(&mut emu.mem, 5));
            emu.pica.display_transfer(&mut emu.mem, lb, input, output, input_dim, output_dim, flags);
            interrupt(emu, PPF);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // SetTextureCopy(entrada, saída, tamanho, vão entrada, vão saída, flags)
        0x000E => {
            let lb = emu.config.linear_base;
            let input = crate::gpu::virtual_to_physical(lb, buffer.get(&mut emu.mem, 1));
            let output = crate::gpu::virtual_to_physical(lb, buffer.get(&mut emu.mem, 2));
            let (size, input_gap, output_gap) = (buffer.get(&mut emu.mem, 3), buffer.get(&mut emu.mem, 4), buffer.get(&mut emu.mem, 5));
            emu.pica.texture_copy(&mut emu.mem, lb, input, output, size, input_gap, output_gap);
            interrupt(emu, PPF);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // SetMemoryFill (imediato): (início0, valor0, fim0, início1, valor1, fim1, controle0, controle1)
        0x000F => {
            let lb = emu.config.linear_base;
            for bank in 0..2u32 {
                let start = buffer.get(&mut emu.mem, 1 + bank * 3);
                let value = buffer.get(&mut emu.mem, 2 + bank * 3);
                let end = buffer.get(&mut emu.mem, 3 + bank * 3);
                let control = buffer.get(&mut emu.mem, 7 + bank);
                if start == 0 || end <= start {
                    continue;
                }
                let physical = crate::gpu::virtual_to_physical(lb, start);
                emu.pica.memory_fill(&mut emu.mem, lb, physical, physical + (end - start), value, fill_width(control));
                interrupt(emu, if bank == 0 { PSC0 } else { PSC1 });
            }
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // SetAxiConfigQoSMode, SetPerfLogMode
        0x0010 | 0x0011 => buffer.reply(&mut emu.mem, command, &[]),
        // GetPerfLog
        0x0012 => buffer.reply(&mut emu.mem, command, &[0]),
        // RegisterInterruptRelayQueue(flags, evento) => 0x2A07 (já iniciado), índice, bloco (ref/zakuro/services/gsp.rs:282-305)
        0x0013 => {
            let event = buffer.get(&mut emu.mem, 3);
            let object = emu.kernel.resolve(event);
            if let Some(object) = object {
                emu.kernel.objects.add_ref(object);
            }
            if let Some(old) = std::mem::replace(&mut emu.services.gsp.interrupt_event, object) {
                emu.kernel.objects.release(old);
            }
            let Some(handle) = ensure(emu) else {
                buffer.reply_error(&mut emu.mem, command, crate::kernel::result::OUT_OF_MEMORY);
                return true;
            };
            let index = emu.services.gsp.thread_index;
            for (i, value) in [Header::new(command, 2, 2).0, 0x2A07, index, Descriptor::handles(1), handle].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // UnregisterInterruptRelayQueue
        0x0014 => {
            if let Some(old) = emu.services.gsp.interrupt_event.take() {
                emu.kernel.objects.release(old);
            }
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // TryAcquireRight, AcquireRight, ReleaseRight
        0x0015..=0x0017 => buffer.reply(&mut emu.mem, command, &[]),
        // SaveVramSysArea, RestoreVramSysArea, ResetGpuCore, SetLedForceOff, SetInternalPriorities, StoreDataCache
        0x0019..=0x001C | 0x001E | 0x001F => buffer.reply(&mut emu.mem, command, &[]),
        _ => return false,
    }
    true
}

fn ensure(emu: &mut Emu) -> Option<u32> {
    if let Some((handle, _)) = emu.services.gsp.shared_memory {
        return Some(handle);
    }
    let paddr = emu.mem.base.alloc_bottom(SHARED_MEMORY_SIZE)?;
    emu.mem.zero_phys(paddr, SHARED_MEMORY_SIZE);
    let block = SharedMemory { name: "GSP".into(), address: 0, size: SHARED_MEMORY_SIZE, paddr, mapped_at: None };
    let (_, handle) = emu.kernel.create_handle(KObject::SharedMemory(block), "GSP shared memory");
    emu.services.gsp.shared_memory = Some((handle, paddr));
    Some(handle)
}

/// posta uma interrupção na fila do cliente e sinaliza o evento dele (ref/zakuro/services/gsp.rs:450-472)
pub fn interrupt(emu: &mut Emu, id: u8) {
    let Some((_, paddr)) = emu.services.gsp.shared_memory else { return };
    let queue = paddr + emu.services.gsp.thread_index * INTERRUPT_QUEUE_STRIDE;
    let index = emu.mem.phys_read8(queue) as u32;
    let count = emu.mem.phys_read8(queue + 1) as u32;
    if count >= 0x34 {
        // cheia: o byte de erro marca e a interrupção se perde
        emu.mem.phys_write8(queue + 2, 1);
    } else {
        let slot = (index + count) % 0x34;
        emu.mem.phys_write8(queue + 0xC + slot, id);
        emu.mem.phys_write8(queue + 1, (count + 1) as u8);
    }
    emu.services.gsp.interrupts += 1;
    if let Some(object) = emu.services.gsp.interrupt_event {
        emu.kernel.signal_event(object);
    }
}

/// uma cópia de memória do guest (endereços virtuais, como o Zakuro faz o RequestDma)
fn dma(emu: &mut Emu, source: u32, destination: u32, size: u32) {
    let size = size.min(0x0100_0000);
    let data = emu.mem.read_vec(source, size as usize);
    emu.mem.write_bytes(destination, &data);
    interrupt(emu, DMA);
}

/// tira cada comando da fila de GX e posta a interrupção dele, sem desenhar
fn consume_queue(emu: &mut Emu) {
    let Some((_, paddr)) = emu.services.gsp.shared_memory else { return };
    let ring = paddr + COMMAND_BUFFER_BASE + emu.services.gsp.thread_index * COMMAND_BUFFER_STRIDE;
    // a fila tem 15 lugares, um limite que não deixa um anel corrompido prender o host
    for _ in 0..32 {
        let control = emu.mem.phys_read32(ring);
        let index = control & 0xFF;
        let count = (control >> 8) & 0xFF;
        if count == 0 {
            break;
        }
        let entry = ring + 0x20 + (index % 15) * 0x20;
        let id = (emu.mem.phys_read32(entry) & 0xFF) as u8;
        let data: Vec<u32> = (0..7).map(|i| emu.mem.phys_read32(entry + 4 + i * 4)).collect();
        // consome antes de rodar
        emu.mem.phys_write32(ring, (index + 1) % 15 | ((count - 1) << 8));
        *emu.services.gsp.gx.entry(id).or_insert(0) += 1;
        trace!("GX 0x{id:02X} {:08X?}", &data[..5]);
        let lb = emu.config.linear_base;
        match id {
            0x00 => dma(emu, data[0], data[1], data[2]),
            // ProcessCommandList(endereço, tamanho, ...)
            0x01 => {
                let address = crate::gpu::virtual_to_physical(lb, data[0] & !7);
                emu.pica.submit_list(&mut emu.mem, lb, address, data[1] & !3);
                interrupt(emu, P3D);
            }
            // MemoryFill(início0, valor0, fim0, início1, valor1, fim1, controle)
            0x02 => {
                for bank in 0..2usize {
                    let (start, value, end) = (data[bank * 3], data[bank * 3 + 1], data[bank * 3 + 2]);
                    if start == 0 || end <= start {
                        continue;
                    }
                    let physical = crate::gpu::virtual_to_physical(lb, start);
                    let width = fill_width(data[6] >> (bank as u32 * 16));
                    emu.pica.memory_fill(&mut emu.mem, lb, physical, physical + (end - start), value, width);
                    interrupt(emu, if bank == 0 { PSC0 } else { PSC1 });
                }
            }
            // DisplayTransfer(entrada, saída, dim entrada, dim saída, flags)
            0x03 => {
                let input = crate::gpu::virtual_to_physical(lb, data[0]);
                let output = crate::gpu::virtual_to_physical(lb, data[1]);
                emu.pica.display_transfer(&mut emu.mem, lb, input, output, data[2], data[3], data[4]);
                interrupt(emu, PPF);
            }
            // TextureCopy(entrada, saída, tamanho, vão entrada, vão saída, flags)
            0x04 => {
                let input = crate::gpu::virtual_to_physical(lb, data[0]);
                let output = crate::gpu::virtual_to_physical(lb, data[1]);
                emu.pica.texture_copy(&mut emu.mem, lb, input, output, data[2], data[3], data[4]);
                interrupt(emu, PPF);
            }
            0x05 => {}
            other => warn!("comando GX desconhecido 0x{other:02X}"),
        }
    }
}

/// o VBlank: a troca de framebuffer pedida na memória compartilhada é dada como feita e PDC0/PDC1 são postadas
pub fn vblank(emu: &mut Emu) {
    let Some((_, paddr)) = emu.services.gsp.shared_memory else { return };
    let client = emu.services.gsp.thread_index * FRAMEBUFFER_INFO_CLIENT_STRIDE;
    let lb = emu.config.linear_base;
    for screen in 0..2u32 {
        let record = paddr + FRAMEBUFFER_INFO_BASE + client + screen * FRAMEBUFFER_INFO_SCREEN_STRIDE;
        let header = emu.mem.phys_read32(record);
        let index = header & 0xFF;
        if (header >> 8) & 0xFF == 0 {
            continue;
        }
        let entry = record + FRAMEBUFFER_ENTRY_BASE + index * FRAMEBUFFER_ENTRY_STRIDE;
        let left = crate::gpu::virtual_to_physical(lb, emu.mem.phys_read32(entry + 0x04));
        let right = crate::gpu::virtual_to_physical(lb, emu.mem.phys_read32(entry + 0x08));
        let stride = emu.mem.phys_read32(entry + 0x0C);
        let format = emu.mem.phys_read32(entry + 0x10);
        emu.pica.set_framebuffer(screen, index, left, right, stride, format);
        // o GSP limpa o dirty quando pega a troca (ref/zakuro/services/gsp.rs:363-365)
        emu.mem.phys_write32(record, header & 0xFF);
    }
    emu.pica.end_frame();
    if emu.services.gsp.interrupt_event.is_some() {
        interrupt(emu, PDC0);
        interrupt(emu, PDC1);
    }
}

/// largura do preenchimento, do controle (ref/zakuro/services/gsp.rs:567)
fn fill_width(control: u32) -> u32 {
    match control & 0x300 {
        0x000 => 2,
        0x100 => 3,
        _ => 4,
    }
}
