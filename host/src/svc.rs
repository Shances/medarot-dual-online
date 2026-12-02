//! as SVCs, uma função cada; argumentos e resultados nos registradores como o Zakuro os lê (ref/zakuro/kernel/svc.rs)
//! padrão daqui: copia os registradores de entrada, faz o trabalho, escreve as saídas na thread com set_regs

use crate::clock::nanos_to_ticks;
use crate::emu::Emu;
use crate::kernel::{result, KObject, ResetType, SharedMemory, Status, WaitKind, CURRENT_PROCESS, CURRENT_THREAD, LOWEST_PRIORITY};
use crate::memory::{Perm, State, FCRAM_PADDR, PAGE_MASK, PAGE_SIZE, SHARED_MEMORY_END, SHARED_MEMORY_VADDR};

// MemOp como a libctru define (ref/zakuro/kernel/svc.rs:14-22)
const MEMOP_FREE: u32 = 1;
const MEMOP_RESERVE: u32 = 2;
const MEMOP_ALLOC: u32 = 3;
const MEMOP_MAP: u32 = 4;
const MEMOP_UNMAP: u32 = 5;
const MEMOP_PROTECT: u32 = 6;
const MEMOP_OP_MASK: u32 = 0xFF;
const MEMOP_LINEAR: u32 = 0x1_0000;

/// quanto um pedido a um serviço deixa a thread esperando, o que o Zakuro usa (ref/zakuro/kernel/svc.rs:947-957)
pub const REQUEST_TICKS: u64 = nanos_to_ticks(39_000);
/// quanto uma thread que cede (sleep 0) fica de lado quando há outras prontas (ref/zakuro/kernel/svc.rs:431-432)
const YIELD_TICKS: u64 = 20_000;

pub fn name(number: u32) -> &'static str {
    match number {
        0x01 => "ControlMemory",
        0x02 => "QueryMemory",
        0x03 => "ExitProcess",
        0x08 => "CreateThread",
        0x09 => "ExitThread",
        0x0A => "SleepThread",
        0x0B => "GetThreadPriority",
        0x0C => "SetThreadPriority",
        0x11 => "GetCurrentProcessorNumber",
        0x13 => "CreateMutex",
        0x14 => "ReleaseMutex",
        0x15 => "CreateSemaphore",
        0x16 => "ReleaseSemaphore",
        0x17 => "CreateEvent",
        0x18 => "SignalEvent",
        0x19 => "ClearEvent",
        0x1E => "CreateMemoryBlock",
        0x1F => "MapMemoryBlock",
        0x20 => "UnmapMemoryBlock",
        0x21 => "CreateAddressArbiter",
        0x22 => "ArbitrateAddress",
        0x23 => "CloseHandle",
        0x24 => "WaitSynchronization1",
        0x25 => "WaitSynchronizationN",
        0x27 => "DuplicateHandle",
        0x28 => "GetSystemTick",
        0x29 => "GetHandleInfo",
        0x2A => "GetSystemInfo",
        0x2B => "GetProcessInfo",
        0x2D => "ConnectToPort",
        0x32 => "SendSyncRequest",
        0x35 => "GetProcessId",
        0x37 => "GetThreadId",
        0x38 => "GetResourceLimit",
        0x39 => "GetResourceLimitLimitValues",
        0x3A => "GetResourceLimitCurrentValues",
        0x3C => "Break",
        0x3D => "OutputDebugString",
        0x54..=0x56 => "cache",
        _ => "?",
    }
}

pub fn dispatch(emu: &mut Emu, number: u32) {
    let cur = emu.current();
    let r = emu.regs(cur);
    *emu.stats.svcs.entry(number).or_insert(0) += 1;
    if crate::log::enabled(crate::log::Level::Trace) {
        trace!(
            "[{}] svc 0x{number:02X} {} r0={:08X} r1={:08X} r2={:08X} r3={:08X} lr={:08X} depois de 0x{:08X}",
            emu.kernel.threads[cur].name,
            name(number),
            r[0],
            r[1],
            r[2],
            r[3],
            r[14],
            r[15]
        );
    }
    match number {
        0x01 => control_memory(emu, cur, r),
        0x02 => {
            let info = emu.mem.query(r[2]);
            emu.set_regs(cur, &[(0, 0), (1, info.base), (2, info.size), (3, info.perm), (4, info.state), (5, 0)]);
        }
        0x03 => {
            info!("o jogo chamou ExitProcess");
            emu.stop = Some("o jogo chamou ExitProcess".to_owned());
        }
        0x08 => create_thread(emu, cur, r),
        0x09 => {
            info!("a thread {} chamou ExitThread", emu.kernel.threads[cur].name);
            emu.kernel.end_thread(cur);
        }
        0x0A => sleep_thread(emu, cur, r),
        0x0B => match emu.kernel.resolve_thread(r[1]) {
            Some(id) => {
                let priority = emu.kernel.threads[id].priority;
                emu.set_regs(cur, &[(0, 0), (1, priority)]);
            }
            None => invalid_handle(emu, cur, r[1], "GetThreadPriority"),
        },
        0x0C => match emu.kernel.resolve_thread(r[0]) {
            Some(id) => {
                emu.kernel.threads[id].priority = r[1].min(LOWEST_PRIORITY);
                emu.set_regs(cur, &[(0, 0)]);
            }
            None => invalid_handle(emu, cur, r[0], "SetThreadPriority"),
        },
        0x11 => emu.set_regs(cur, &[(0, 0)]),
        0x13 => {
            let owner = (r[1] != 0).then_some(cur);
            let (_, handle) = emu.kernel.create_handle(KObject::Mutex { owner, count: owner.is_some() as u32 }, "Mutex");
            emu.set_regs(cur, &[(0, 0), (1, handle)]);
        }
        0x14 => match emu.kernel.resolve(r[0]) {
            Some(object) if emu.kernel.release_mutex(object) => emu.set_regs(cur, &[(0, 0)]),
            _ => invalid_handle(emu, cur, r[0], "ReleaseMutex"),
        },
        0x15 => {
            let (_, handle) = emu.kernel.create_handle(KObject::Semaphore { count: r[1] as i32, max: r[2] as i32 }, "Semaphore");
            emu.set_regs(cur, &[(0, 0), (1, handle)]);
        }
        0x16 => {
            let previous = emu.kernel.resolve(r[1]).and_then(|object| emu.kernel.release_semaphore(object, r[2] as i32));
            match previous {
                Some(previous) => emu.set_regs(cur, &[(0, 0), (1, previous as u32)]),
                None => invalid_handle(emu, cur, r[1], "ReleaseSemaphore"),
            }
        }
        0x17 => {
            let (_, handle) = emu.kernel.create_event(ResetType::from_raw(r[1]), "Event");
            emu.set_regs(cur, &[(0, 0), (1, handle)]);
        }
        0x18 => match emu.kernel.resolve(r[0]) {
            Some(object) if matches!(emu.kernel.objects.get(object), Some(KObject::Event { .. })) => {
                if std::env::var_os("MEDAROT_TRACA_EVENTO").is_some() {
                    let regs = emu.regs(cur);
                    let nome = emu.kernel.threads[cur].name.clone();
                    let esperando: Vec<String> = emu.kernel.threads.iter().filter(|t| t.wait_objects.contains(&object)).map(|t| t.name.clone()).collect();
                    eprintln!("SIGNAL_EVENT quadro {} thread={} lr=0x{:08X} pc=0x{:08X} objeto={:?} esperando={:?}", emu.frames, nome, regs[14], regs[15], object, esperando);
                }
                emu.kernel.signal_event(object);
                emu.set_regs(cur, &[(0, 0)]);
            }
            _ => invalid_handle(emu, cur, r[0], "SignalEvent"),
        },
        0x19 => match emu.kernel.resolve(r[0]) {
            Some(object) => {
                emu.kernel.clear_event(object);
                emu.set_regs(cur, &[(0, 0)]);
            }
            None => invalid_handle(emu, cur, r[0], "ClearEvent"),
        },
        0x1E => create_memory_block(emu, cur, r),
        0x1F => map_memory_block(emu, cur, r),
        0x20 => {
            let size = emu.kernel.resolve(r[0]).and_then(|object| match emu.kernel.objects.get(object) {
                Some(KObject::SharedMemory(block)) => Some(block.size),
                _ => None,
            });
            match size {
                Some(size) => {
                    emu.mem.unmap(r[1], size);
                    emu.set_regs(cur, &[(0, 0)]);
                }
                None => invalid_handle(emu, cur, r[0], "UnmapMemoryBlock"),
            }
        }
        0x21 => {
            let (_, handle) = emu.kernel.create_handle(KObject::Arbiter { waiters: Vec::new() }, "AddressArbiter");
            emu.set_regs(cur, &[(0, 0), (1, handle)]);
        }
        0x22 => arbitrate_address(emu, cur, r),
        0x23 => {
            if r[0] != CURRENT_THREAD && r[0] != CURRENT_PROCESS && !emu.kernel.handles.close(&mut emu.kernel.objects, r[0]) {
                debug!("CloseHandle de um handle que não existe: 0x{:X}", r[0]);
            }
            emu.set_regs(cur, &[(0, 0)]);
        }
        0x24 => wait_synchronization1(emu, cur, r),
        0x25 => wait_synchronization_n(emu, cur, r),
        0x27 => match emu.kernel.resolve(r[1]) {
            Some(object) => {
                let label = emu.kernel.handles.label(r[1]).to_owned();
                let handle = emu.kernel.handles.create(&mut emu.kernel.objects, object, &label);
                emu.set_regs(cur, &[(0, 0), (1, handle)]);
            }
            None => invalid_handle(emu, cur, r[1], "DuplicateHandle"),
        },
        0x28 => {
            let tick = emu.clock.system_tick();
            emu.set_regs(cur, &[(0, tick as u32), (1, (tick >> 32) as u32)]);
        }
        0x2A => get_system_info(emu, cur, r),
        0x2B => {
            let value: u64 = match r[2] {
                // memória que o processo usa
                2 => emu.mem.app.used() as u64,
                // linear para físico, os jogos calculam os endereços da GPU com isto (ref/zakuro/kernel/svc.rs:1013-1014)
                20 => FCRAM_PADDR.wrapping_sub(emu.kernel.linear_base) as u64,
                other => {
                    debug!("GetProcessInfo tipo {other} não implementado, devolve 0");
                    0
                }
            };
            emu.set_regs(cur, &[(0, 0), (1, value as u32), (2, (value >> 32) as u32)]);
        }
        0x2D => {
            let name = emu.mem.read_cstring(r[1], 12);
            info!("ConnectToPort(\"{name}\")");
            if name != "srv:" {
                warn!("porta {name} não é srv:, os pedidos a ela vão para 'não implementado'");
            }
            let (_, handle) = emu.kernel.create_handle(KObject::Port(name.clone()), &name);
            emu.set_regs(cur, &[(0, 0), (1, handle)]);
        }
        0x32 => send_sync_request(emu, cur, r),
        0x35 => {
            let pid = emu.kernel.process_id;
            emu.set_regs(cur, &[(0, 0), (1, pid)]);
        }
        0x37 => match emu.kernel.resolve_thread(r[1]) {
            Some(id) => {
                let guest_id = emu.kernel.threads[id].guest_id;
                emu.set_regs(cur, &[(0, 0), (1, guest_id)]);
            }
            None => invalid_handle(emu, cur, r[1], "GetThreadId"),
        },
        0x38 => {
            let (_, handle) = emu.kernel.create_handle(KObject::ResourceLimit, "ResourceLimit");
            emu.set_regs(cur, &[(0, 0), (1, handle)]);
        }
        0x39 => resource_limit_values(emu, cur, r, false),
        0x3A => resource_limit_values(emu, cur, r, true),
        0x3C => {
            let reason = match r[0] {
                0 => "panic",
                1 => "assert",
                2 => "user",
                _ => "?",
            };
            let regs: Vec<String> = r.iter().enumerate().map(|(i, v)| format!("r{i}={v:08X}")).collect();
            emu.fatal(format!("o jogo chamou svcBreak ({reason}) na thread {}: {}", emu.kernel.threads[cur].name, regs.join(" ")));
        }
        0x3D => {
            let text = emu.mem.read_vec(r[0], r[1].min(0x1000) as usize);
            info!("[jogo] {}", String::from_utf8_lossy(&text).trim_end());
            emu.set_regs(cur, &[(0, 0)]);
        }
        // manutenção de cache, a memória do host é coerente (ref/zakuro/kernel/svc.rs:99-102)
        0x54..=0x56 => emu.set_regs(cur, &[(0, 0)]),
        _ => {
            let count = emu.stats.svc_unimplemented.entry(number).or_insert(0);
            *count += 1;
            if *count == 1 {
                warn!(
                    "SVC 0x{number:02X} ({}) não implementada, devolve 0x{:08X} (r0={:08X} r1={:08X} r2={:08X} r3={:08X}, depois de 0x{:08X})",
                    name(number),
                    result::NOT_IMPLEMENTED,
                    r[0],
                    r[1],
                    r[2],
                    r[3],
                    r[15]
                );
            }
            emu.set_regs(cur, &[(0, result::NOT_IMPLEMENTED)]);
        }
    }
}

fn invalid_handle(emu: &mut Emu, cur: usize, handle: u32, what: &str) {
    warn!("{what}: o handle 0x{handle:X} não existe (thread {})", emu.kernel.threads[cur].name);
    emu.set_regs(cur, &[(0, result::INVALID_HANDLE)]);
}

/// svcControlMemory: r0 op, r1 addr0, r2 addr1, r3 tamanho, r4 permissão, endereço volta em r1 (ref/zakuro/kernel/svc.rs:120-246)
fn control_memory(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let (operation, addr0, addr1, size) = (r[0], r[1], r[2], r[3]);
    let perm = Perm((r[4] & 7) | 1);
    let op = operation & MEMOP_OP_MASK;
    let linear = operation & MEMOP_LINEAR != 0;
    debug!("ControlMemory op 0x{operation:X} addr0 0x{addr0:08X} addr1 0x{addr1:08X} 0x{size:X} perm {}", r[4]);
    if size & PAGE_MASK != 0 {
        warn!("ControlMemory com tamanho desalinhado 0x{size:X}");
        emu.set_regs(cur, &[(0, result::MISALIGNED_SIZE)]);
        return;
    }
    match op {
        MEMOP_ALLOC if linear => {
            let Some(paddr) = emu.mem.app.alloc_bottom(size) else {
                error!("sem memória linear para 0x{size:X} (usado 0x{:X})", emu.mem.app.used());
                emu.set_regs(cur, &[(0, result::OUT_OF_MEMORY)]);
                return;
            };
            emu.mem.zero_phys(paddr, size);
            // o heap linear existe para o jogo tirar o físico do virtual, o deslocamento tem que bater
            let vaddr = emu.kernel.linear_base + (paddr - FCRAM_PADDR);
            emu.mem.map(vaddr, paddr, size, perm, State::Continuous, "linear");
            info!("heap linear: 0x{size:X} em 0x{vaddr:08X} (físico 0x{paddr:08X})");
            emu.set_regs(cur, &[(0, 0), (1, vaddr)]);
        }
        MEMOP_ALLOC => {
            let base = if addr0 == 0 { emu.kernel.heap_top } else { addr0 };
            let Some(paddr) = emu.mem.app.alloc_top(size) else {
                error!("sem memória para o heap 0x{size:X} (usado 0x{:X})", emu.mem.app.used());
                emu.set_regs(cur, &[(0, result::OUT_OF_MEMORY)]);
                return;
            };
            emu.mem.zero_phys(paddr, size);
            emu.mem.map(base, paddr, size, perm, State::Private, "heap");
            emu.kernel.heap_top = emu.kernel.heap_top.max(base.wrapping_add(size));
            info!("heap: 0x{size:X} em 0x{base:08X}");
            emu.set_regs(cur, &[(0, 0), (1, base)]);
        }
        MEMOP_FREE => {
            // só heap e linear voltam, como o Zakuro filtra (ref/zakuro/kernel/svc.rs:188-212)
            let end = addr0 as u64 + size as u64;
            let foreign = emu
                .mem
                .mappings()
                .filter(|m| (m.vaddr as u64) < end && (addr0 as u64) < m.vaddr as u64 + m.size as u64)
                .any(|m| !matches!(m.state, State::Private | State::Continuous));
            if foreign {
                warn!("ControlMemory FREE em 0x{addr0:08X} 0x{size:X} cobre algo que não é heap, recusado");
                emu.set_regs(cur, &[(0, result::INVALID_ADDRESS)]);
                return;
            }
            for (paddr, length) in emu.mem.unmap(addr0, size) {
                emu.mem.app.release(paddr, length);
            }
            emu.set_regs(cur, &[(0, 0), (1, addr0)]);
        }
        MEMOP_MAP => {
            // espelha as páginas de addr1 em addr0
            let source = emu.mem.mapping_at(addr1).map(|m| m.paddr + (addr1 - m.vaddr));
            match source {
                Some(paddr) => {
                    emu.mem.map(addr0, paddr, size, Perm::RW, State::Aliased, "alias");
                    emu.set_regs(cur, &[(0, 0), (1, addr0)]);
                }
                None => {
                    warn!("ControlMemory MAP de 0x{addr1:08X}, que não está mapeado");
                    emu.set_regs(cur, &[(0, result::INVALID_ADDRESS), (1, addr0)]);
                }
            }
        }
        MEMOP_UNMAP => {
            emu.mem.unmap(addr0, size);
            emu.set_regs(cur, &[(0, 0), (1, addr0)]);
        }
        // nada impõe permissões, aceito como está
        MEMOP_PROTECT | MEMOP_RESERVE => emu.set_regs(cur, &[(0, 0), (1, addr0)]),
        _ => {
            warn!("ControlMemory com operação desconhecida 0x{operation:X}");
            emu.set_regs(cur, &[(0, result::INVALID_ENUM)]);
        }
    }
}

/// svcCreateThread: r0 prioridade, r1 entrada, r2 argumento, r3 topo da pilha, r4 processador, handle em r1
fn create_thread(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let (priority, entry, arg, stack_top, processor) = (r[0], r[1], r[2], r[3], r[4] as i32);
    let name = format!("thread{}", emu.kernel.threads.len());
    let id = emu.create_thread(&name, entry, stack_top & !7, arg, priority, processor);
    let handle = emu.kernel.thread_handle(id);
    info!(
        "CreateThread: {name} handle 0x{handle:X} prioridade 0x{priority:X} núcleo {processor} entrada 0x{entry:08X} arg 0x{arg:08X} pilha 0x{stack_top:08X}"
    );
    emu.set_regs(cur, &[(0, 0), (1, handle)]);
}

/// svcSleepThread: (r0, r1) ns com sinal; 0 cede o núcleo quando há outra pronta (ref/zakuro/kernel/svc.rs:434-459)
fn sleep_thread(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let nanos = ((r[0] as u64) | ((r[1] as u64) << 32)) as i64;
    emu.set_regs(cur, &[(0, 0)]);
    let now = emu.clock.now();
    if nanos > 0 {
        emu.kernel.sleep(cur, now + nanos_to_ticks(nanos as u64));
        return;
    }
    let others = emu.kernel.threads.iter().enumerate().any(|(i, t)| i != cur && t.runnable());
    if others {
        emu.kernel.sleep(cur, now + YIELD_TICKS);
    }
}

/// svcCreateMemoryBlock: r0 permissão dos outros, r1 endereço, r2 tamanho, r3 a própria, handle em r1
fn create_memory_block(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let (address, size) = (r[1], r[2]);
    // endereço 0 pede ao kernel páginas da região BASE (ref/zakuro/kernel/svc.rs:265-291)
    let paddr = if address == 0 {
        match emu.mem.base.alloc_bottom(size) {
            Some(paddr) => {
                emu.mem.zero_phys(paddr, size);
                paddr
            }
            None => {
                emu.set_regs(cur, &[(0, result::OUT_OF_MEMORY)]);
                return;
            }
        }
    } else {
        match emu.mem.virt_to_phys(address) {
            Some(paddr) => paddr,
            None => {
                warn!("CreateMemoryBlock em 0x{address:08X}, que não está mapeado");
                emu.set_regs(cur, &[(0, result::INVALID_ADDRESS)]);
                return;
            }
        }
    };
    let block = SharedMemory { name: format!("MemoryBlock@{address:08X}"), address, size, paddr, mapped_at: None };
    let (_, handle) = emu.kernel.create_handle(KObject::SharedMemory(block), "MemoryBlock");
    info!("CreateMemoryBlock em 0x{address:08X} 0x{size:X} -> handle 0x{handle:X}");
    emu.set_regs(cur, &[(0, 0), (1, handle)]);
}

/// svcMapMemoryBlock: r0 handle, r1 endereço (0: o kernel escolhe), r2 permissão, r3 a dos outros (ref/zakuro/kernel/svc.rs:311-370)
fn map_memory_block(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let (handle, address, permission) = (r[0], r[1], r[2]);
    let block = emu.kernel.resolve(handle).and_then(|object| match emu.kernel.objects.get(object) {
        Some(KObject::SharedMemory(block)) => Some((object, block.clone())),
        _ => None,
    });
    let Some((object, block)) = block else {
        invalid_handle(emu, cur, handle, "MapMemoryBlock");
        return;
    };
    let size = crate::memory::align_up(block.size, PAGE_SIZE);
    let at = if address != 0 {
        address
    } else if block.address != 0 {
        block.address
    } else {
        // o primeiro lugar na região de memória compartilhada onde o bloco inteiro cabe
        let mut candidate = SHARED_MEMORY_VADDR;
        while candidate < SHARED_MEMORY_END && (0..size / PAGE_SIZE).any(|page| emu.mem.is_mapped(candidate + page * PAGE_SIZE)) {
            candidate += PAGE_SIZE;
        }
        candidate
    };
    let perm = Perm((permission & 7) | 1);
    if !emu.mem.map(at, block.paddr, size, perm, State::Shared, &block.name) {
        emu.set_regs(cur, &[(0, result::INVALID_ADDRESS)]);
        return;
    }
    if let Some(KObject::SharedMemory(shared)) = emu.kernel.objects.get_mut(object) {
        shared.mapped_at = Some(at);
    }
    crate::services::block_mapped(emu, &block.name, at);
    info!("MapMemoryBlock {} (0x{size:X}) em 0x{at:08X}", block.name);
    emu.set_regs(cur, &[(0, 0)]);
}

/// svcArbitrateAddress: r0 handle, r1 endereço, r2 tipo, r3 valor, (r4, r5) timeout em ns (ref/zakuro/kernel/svc.rs:689-776)
fn arbitrate_address(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let (handle, address, kind, value) = (r[0], r[1], r[2], r[3] as i32);
    let timeout = ((r[4] as u64) | ((r[5] as u64) << 32)) as i64;
    if kind > 4 {
        emu.set_regs(cur, &[(0, result::INVALID_ENUM)]);
        return;
    }
    let arbiter = emu.kernel.resolve(handle).filter(|&o| matches!(emu.kernel.objects.get(o), Some(KObject::Arbiter { .. })));
    let Some(arbiter) = arbiter else {
        invalid_handle(emu, cur, handle, "ArbitrateAddress");
        return;
    };
    emu.set_regs(cur, &[(0, 0)]);
    if kind == 0 {
        emu.kernel.signal_arbiter(arbiter, address, value);
        return;
    }
    // as formas que esperam comparam a palavra com value e só dormem quando ela é menor
    let current = emu.mem.read32(address) as i32;
    if current >= value {
        return;
    }
    if kind == 2 || kind == 4 {
        emu.mem.write32(address, current.wrapping_sub(1) as u32);
    }
    let now = emu.clock.now();
    let until = ((kind == 3 || kind == 4) && timeout >= 0).then(|| now + nanos_to_ticks(timeout as u64));
    emu.kernel.wait_arbiter(cur, arbiter, address, until);
}

/// svcWaitSynchronization1: r0 handle, (r2, r3) timeout em ns
fn wait_synchronization1(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let handle = r[0];
    let timeout = ((r[2] as u64) | ((r[3] as u64) << 32)) as i64;
    let Some(object) = emu.kernel.resolve(handle) else {
        invalid_handle(emu, cur, handle, "WaitSynchronization1");
        return;
    };
    if let Some(index) = emu.kernel.satisfied(&[object], false, cur) {
        emu.kernel.take(&[object], false, index, cur);
        emu.set_regs(cur, &[(0, 0)]);
        return;
    }
    if timeout == 0 {
        emu.set_regs(cur, &[(0, result::TIMEOUT)]);
        return;
    }
    let now = emu.clock.now();
    let until = (timeout > 0).then(|| now + nanos_to_ticks(timeout as u64));
    emu.kernel.begin_wait(cur, vec![object], false, until, WaitKind::Sync1);
}

/// svcWaitSynchronizationN: r0 timeout baixo, r1 vetor de handles, r2 quantos, r3 esperar todos, r4 timeout alto
fn wait_synchronization_n(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let timeout = ((r[0] as u64) | ((r[4] as u64) << 32)) as i64;
    let (pointer, count, wait_all) = (r[1], r[2], r[3] != 0);
    if count > 256 {
        warn!("WaitSynchronizationN com {count} handles");
        emu.set_regs(cur, &[(0, result::INVALID_ENUM)]);
        return;
    }
    let mut objects = Vec::with_capacity(count as usize);
    for i in 0..count {
        let handle = emu.mem.read32(pointer.wrapping_add(i * 4));
        match emu.kernel.resolve(handle) {
            Some(object) => objects.push(object),
            None => {
                invalid_handle(emu, cur, handle, "WaitSynchronizationN");
                return;
            }
        }
    }
    if let Some(index) = emu.kernel.satisfied(&objects, wait_all, cur) {
        emu.kernel.take(&objects, wait_all, index, cur);
        emu.set_regs(cur, &[(0, 0), (1, index as u32)]);
        return;
    }
    if timeout == 0 {
        emu.set_regs(cur, &[(0, result::TIMEOUT)]);
        return;
    }
    let now = emu.clock.now();
    let until = (timeout > 0).then(|| now + nanos_to_ticks(timeout as u64));
    emu.kernel.begin_wait(cur, objects, wait_all, until, WaitKind::SyncN);
}

/// svcSendSyncRequest: r0 o handle da sessão ou da porta; o serviço responde no buffer de comando antes de voltar
fn send_sync_request(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let handle = r[0];
    let target = emu.kernel.resolve(handle).and_then(|object| match emu.kernel.objects.get(object) {
        Some(KObject::Port(name)) => Some((name.clone(), 0)),
        Some(KObject::Session(session)) => Some((session.service.clone(), session.sub)),
        _ => None,
    });
    let Some((service, sub)) = target else {
        invalid_handle(emu, cur, handle, "SendSyncRequest");
        return;
    };
    emu.set_regs(cur, &[(0, 0)]);
    crate::services::handle_request(emu, &service, sub);
    // no console o serviço roda noutro processo e a thread espera a resposta enquanto as de baixo rodam
    if emu.kernel.threads[cur].status == Status::Ready {
        let now = emu.clock.now();
        emu.kernel.sleep(cur, now + REQUEST_TICKS);
    }
}

/// svcGetSystemInfo: r1 tipo, r2 parâmetro (ref/zakuro/kernel/svc.rs:973-1002)
fn get_system_info(emu: &mut Emu, cur: usize, r: [u32; 16]) {
    let value: u64 = match (r[1], r[2]) {
        (0, 0) => emu.mem.app.used() as u64,
        (0, 2) => emu.mem.base.used() as u64,
        (2, 0) => emu.kernel.live_threads() as u64,
        (26, _) => 0,
        (kind, param) => {
            warn!("GetSystemInfo({kind}, {param}) não implementado, devolve 0");
            0
        }
    };
    emu.set_regs(cur, &[(0, 0), (1, value as u32), (2, (value >> 32) as u32)]);
}

/// GetResourceLimitLimitValues e CurrentValues: r0 vetor de saída (s64), r1 handle, r2 nomes, r3 quantos (ref/zakuro/kernel/svc.rs:1040-1094)
fn resource_limit_values(emu: &mut Emu, cur: usize, r: [u32; 16], current: bool) {
    let (values, names, count) = (r[0], r[2], r[3]);
    for i in 0..count.min(32) {
        let name = emu.mem.read32(names.wrapping_add(i * 4));
        let value: i64 = match (name, current) {
            (1, false) => emu.mem.app.size() as i64,
            (1, true) => emu.mem.app.used() as i64,
            (0, _) => 0x18,
            (2, false) => 128,
            (2, true) => emu.kernel.live_threads() as i64,
            (3, false) => 128,
            (4, false) => 64,
            (5, false) => 32,
            (6, false) => 16,
            (7, false) => 32,
            (8, false) => 8,
            _ => 0,
        };
        emu.mem.write32(values.wrapping_add(i * 8), value as u32);
        emu.mem.write32(values.wrapping_add(i * 8 + 4), (value >> 32) as u32);
    }
    emu.set_regs(cur, &[(0, 0)]);
}
