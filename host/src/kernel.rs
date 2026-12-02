//! kernel mínimo: objetos, tabela de handles, threads cooperativas e espera
//!
//! Modelo de threads (decisão, ver LEIAME): como o do Zakuro (ref/zakuro/kernel/mod.rs:286-402, thread.rs),
//! sem ucontext nem fibras. O código gerado não guarda estado fora do Context (ref/interface.md "The context"),
//! então cada thread do guest é só um Context (+ VFP + FPSCR) num bloco próprio; trocar de thread é trocar
//! qual Context o laço passa para o código. Toda SVC que não é GetSystemTick volta ao laço (EXIT_SVC),
//! e é aí que o escalonador escolhe: a de maior prioridade pronta, a atual fica com o núcleo enquanto nada
//! mais urgente estiver pronto, e uma que roda há mais de 4 quadros sem esperar cede fatias às de baixo
//! (ref/zakuro/kernel/mod.rs:24-25, 307-323).

use std::collections::HashMap;
use std::ffi::c_void;

use recomp_abi::{Context, Host, NOTHING_HELD, NO_TICKS, TRAIL};

use crate::clock::TICKS_PER_FRAME;

pub type Handle = u32;

/// pseudo-handles (ref/zakuro/kernel/object.rs:13-14)
pub const CURRENT_THREAD: Handle = 0xFFFF_8000;
pub const CURRENT_PROCESS: Handle = 0xFFFF_8001;

/// o LR que uma thread nova recebe, voltar para ele termina a thread (ref/zakuro/kernel/thread.rs:41-42, 81-82)
pub const THREAD_EXIT_MAGIC: u32 = 0xFFFF_FFF0;

pub const LOWEST_PRIORITY: u32 = 0x3F;

/// quanto uma thread que roda sem esperar pode ir antes de as de baixo ganharem fatias, quatro quadros
const STARVATION_TICKS: u64 = 4 * TICKS_PER_FRAME;

/// códigos de resultado, INFERÊNCIA (3dbrew; o Zakuro usa os mesmos nomes de zakuro_common, não copiado)
pub mod result {
    pub const SUCCESS: u32 = 0;
    pub const TIMEOUT: u32 = 0x0940_1BFE;
    pub const INVALID_HANDLE: u32 = 0xD8E0_07F7;
    pub const NOT_IMPLEMENTED: u32 = 0xF8C0_07F4;
    pub const MISALIGNED_SIZE: u32 = 0xE0E0_1BF2;
    pub const OUT_OF_MEMORY: u32 = 0xD860_07F3;
    pub const INVALID_ADDRESS: u32 = 0xE0E0_1BF5;
    pub const INVALID_ENUM: u32 = 0xD8E0_07ED;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId(pub u32);

/// como um evento se comporta quando alguém o pega (ref/zakuro/kernel/sync.rs:8-26)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetType {
    OneShot,
    Sticky,
    Pulse,
}

impl ResetType {
    pub fn from_raw(value: u32) -> ResetType {
        match value {
            1 => ResetType::Sticky,
            2 => ResetType::Pulse,
            _ => ResetType::OneShot,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SharedMemory {
    pub name: String,
    /// endereço no dono, 0 quando o kernel escolhe
    pub address: u32,
    pub size: u32,
    pub paddr: u32,
    pub mapped_at: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub service: String,
    /// estado por sessão, o número do arquivo nas sessões FSFile
    pub sub: u32,
}

#[derive(Debug)]
pub enum KObject {
    Thread(usize),
    Event { name: String, reset: ResetType, signaled: bool },
    Mutex { owner: Option<usize>, count: u32 },
    Semaphore { count: i32, max: i32 },
    Arbiter { waiters: Vec<(usize, u32)> },
    SharedMemory(SharedMemory),
    Session(Session),
    Port(String),
    Process,
    ResourceLimit,
}

impl KObject {
    pub fn type_name(&self) -> &'static str {
        match self {
            KObject::Thread(_) => "Thread",
            KObject::Event { .. } => "Event",
            KObject::Mutex { .. } => "Mutex",
            KObject::Semaphore { .. } => "Semaphore",
            KObject::Arbiter { .. } => "AddressArbiter",
            KObject::SharedMemory(_) => "SharedMemory",
            KObject::Session(_) => "ClientSession",
            KObject::Port(_) => "ClientPort",
            KObject::Process => "Process",
            KObject::ResourceLimit => "ResourceLimit",
        }
    }
}

struct Slot {
    object: KObject,
    refs: u32,
}

/// os objetos, contados por quem os segura (handles, esperas, serviços)
#[derive(Default)]
pub struct Objects {
    slots: Vec<Option<Slot>>,
    free: Vec<u32>,
}

impl Objects {
    pub fn insert(&mut self, object: KObject) -> ObjectId {
        let slot = Slot { object, refs: 0 };
        match self.free.pop() {
            Some(index) => {
                self.slots[index as usize] = Some(slot);
                ObjectId(index)
            }
            None => {
                self.slots.push(Some(slot));
                ObjectId(self.slots.len() as u32 - 1)
            }
        }
    }

    pub fn get(&self, id: ObjectId) -> Option<&KObject> {
        self.slots.get(id.0 as usize)?.as_ref().map(|s| &s.object)
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut KObject> {
        self.slots.get_mut(id.0 as usize)?.as_mut().map(|s| &mut s.object)
    }

    pub fn add_ref(&mut self, id: ObjectId) {
        if let Some(Some(slot)) = self.slots.get_mut(id.0 as usize) {
            slot.refs += 1;
        }
    }

    pub fn release(&mut self, id: ObjectId) {
        let Some(Some(slot)) = self.slots.get_mut(id.0 as usize) else { return };
        slot.refs = slot.refs.saturating_sub(1);
        if slot.refs == 0 {
            self.slots[id.0 as usize] = None;
            self.free.push(id.0);
        }
    }

    pub fn refs(&self, id: ObjectId) -> u32 {
        self.slots.get(id.0 as usize).and_then(|s| s.as_ref()).map_or(0, |s| s.refs)
    }

    pub fn iter(&self) -> impl Iterator<Item = (ObjectId, &KObject)> {
        self.slots.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|s| (ObjectId(i as u32), &s.object)))
    }
}

/// a tabela de handles do processo; começam bem acima de zero para um handle zerado falhar alto (ref/zakuro/kernel/object.rs:159-168)
pub struct Handles {
    map: HashMap<Handle, ObjectId>,
    labels: HashMap<Handle, String>,
    next: Handle,
}

impl Default for Handles {
    fn default() -> Self {
        Handles { map: HashMap::new(), labels: HashMap::new(), next: 0x0001_0000 }
    }
}

impl Handles {
    pub fn create(&mut self, objects: &mut Objects, id: ObjectId, label: &str) -> Handle {
        let handle = self.next;
        self.next += 1;
        self.map.insert(handle, id);
        self.labels.insert(handle, label.to_owned());
        objects.add_ref(id);
        handle
    }

    pub fn resolve(&self, handle: Handle) -> Option<ObjectId> {
        self.map.get(&handle).copied()
    }

    pub fn close(&mut self, objects: &mut Objects, handle: Handle) -> bool {
        match self.map.remove(&handle) {
            Some(id) => {
                self.labels.remove(&handle);
                objects.release(id);
                true
            }
            None => false,
        }
    }

    pub fn label(&self, handle: Handle) -> &str {
        self.labels.get(&handle).map_or("?", |s| s.as_str())
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// um handle qualquer que nomeia o objeto, para os diagnósticos
    pub fn label_of(&self, id: ObjectId) -> String {
        self.map
            .iter()
            .find(|(_, o)| **o == id)
            .map_or_else(|| "?".to_owned(), |(h, _)| format!("{}(0x{:X})", self.label(*h), *h))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ready,
    Sleeping,
    WaitSync,
    WaitArbiter,
    Dead,
}

impl Status {
    pub fn blocked(self) -> bool {
        matches!(self, Status::Sleeping | Status::WaitSync | Status::WaitArbiter)
    }
}

/// a SVC que pôs a thread para esperar, diz como entregar o resultado
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitKind {
    Sync1,
    SyncN,
    Arbiter,
    Sleep,
}

/// o que uma troca de thread salva: o Context da ABI e os registradores VFP para os quais ele aponta
pub struct Cpu {
    pub ctx: Context,
    pub vfp: [u32; 32],
    pub fpscr: u32,
}

/// um Context novo, campo a campo como ref/abi/src/lib.rs:79-125 e ref/zakuro/recompiled.rs:543-579
/// nada emprestado ao código: tick_at e wait/release_at em NO_TICKS, held_floor em NOTHING_HELD
pub fn new_cpu(entry: u32, stack_top: u32, arg: u32, tls: u32, tables: (*const *mut u8, *const *mut u8), host: *const Host) -> *mut Cpu {
    let mut r = [0u32; 16];
    r[0] = arg;
    r[13] = stack_top;
    r[14] = THREAD_EXIT_MAGIC;
    r[15] = entry & !1;
    let cpu = Box::new(Cpu {
        ctx: Context {
            r,
            n: 0,
            z: 0,
            c: 0,
            v: 0,
            q: 0,
            thumb: (entry & 1) as u8,
            ge: 0,
            exclusive: 0,
            budget: 0,
            exit: 0,
            svc: 0,
            depth: 0,
            exclusive_address: 0,
            tls,
            read_pages: tables.0,
            write_pages: tables.1,
            vfp: std::ptr::null_mut(),
            fpscr: std::ptr::null_mut(),
            host,
            user: std::ptr::null_mut::<c_void>(),
            stack_limit: 0,
            tick_end: 0,
            tick_last: 0,
            tick_floor: i32::MAX,
            tick_cost: 0,
            tick_at: NO_TICKS,
            ticks: 0,
            wait_at: NO_TICKS,
            release_at: NO_TICKS,
            held: 0,
            holding: 0,
            held_floor: NOTHING_HELD,
            done: 0,
            trail: [0; TRAIL],
        },
        vfp: [0; 32],
        fpscr: 0,
    });
    let raw = Box::into_raw(cpu);
    // seguro: raw acabou de sair de um Box, os ponteiros apontam para dentro do mesmo bloco, que não se move
    unsafe {
        (*raw).ctx.vfp = (*raw).vfp.as_mut_ptr();
        (*raw).ctx.fpscr = std::ptr::addr_of_mut!((*raw).fpscr);
    }
    raw
}

pub struct Thread {
    pub name: String,
    /// o que svcGetThreadId dá
    pub guest_id: u32,
    cpu: *mut Cpu,
    pub priority: u32,
    pub status: Status,
    pub tls: u32,
    pub entry: u32,
    pub processor: i32,
    pub wait_objects: Vec<ObjectId>,
    pub wait_all: bool,
    pub wakeup_at: Option<u64>,
    pub wait_kind: Option<WaitKind>,
    pub wait_address: u32,
    /// tick em que começou a rodar depois da última espera, e se esperou desde então
    pub running_since: u64,
    pub waited: bool,
}

impl Drop for Thread {
    fn drop(&mut self) {
        if !self.cpu.is_null() {
            // seguro: cpu veio de Box::into_raw em new_cpu e só esta Thread o tem
            unsafe { drop(Box::from_raw(self.cpu)) };
        }
    }
}

impl Thread {
    /// o Context da thread, num bloco que não se move enquanto ela existir
    pub fn ctx(&self) -> *mut Context {
        // seguro: cpu é válido enquanto a Thread existe
        unsafe { std::ptr::addr_of_mut!((*self.cpu).ctx) }
    }

    pub fn regs(&self) -> [u32; 16] {
        // seguro: ver ctx
        unsafe { (*self.ctx()).r }
    }

    pub fn set_reg(&self, index: usize, value: u32) {
        // seguro: ver ctx; nada mais segura uma referência para o Context aqui
        unsafe { (*self.ctx()).r[index] = value };
    }

    pub fn runnable(&self) -> bool {
        self.status == Status::Ready
    }

    fn clear_wait(&mut self) {
        self.wait_objects.clear();
        self.wait_all = false;
        self.wakeup_at = None;
        self.wait_kind = None;
        self.wait_address = 0;
    }
}

pub struct Kernel {
    pub objects: Objects,
    pub handles: Handles,
    pub threads: Vec<Thread>,
    pub current: Option<usize>,
    thread_objects: HashMap<usize, ObjectId>,
    process_object: Option<ObjectId>,
    next_tls: u32,
    free_tls: Vec<u32>,
    next_guest_id: u32,
    relief: bool,
    pub heap_top: u32,
    pub linear_base: u32,
    pub process_id: u32,
    pub program_id: u64,
    tables: (*const *mut u8, *const *mut u8),
    host: *const Host,
}

impl Kernel {
    pub fn new(tables: (*const *mut u8, *const *mut u8), host: *const Host, linear_base: u32, program_id: u64) -> Kernel {
        Kernel {
            objects: Objects::default(),
            handles: Handles::default(),
            threads: Vec::new(),
            current: None,
            thread_objects: HashMap::new(),
            process_object: None,
            next_tls: 0,
            free_tls: Vec::new(),
            next_guest_id: 0,
            relief: false,
            heap_top: crate::memory::HEAP_VADDR,
            linear_base,
            // o id que o Zakuro dá ao processo (ref/zakuro/kernel/mod.rs:80)
            process_id: 0x22,
            program_id,
            tables,
            host,
        }
    }

    /// um bloco TLS para uma thread nova, os de threads que acabaram primeiro
    fn allocate_tls(&mut self) -> u32 {
        if let Some(addr) = self.free_tls.pop() {
            return addr;
        }
        let addr = crate::memory::TLS_VADDR + self.next_tls * crate::memory::TLS_SIZE;
        self.next_tls += 1;
        addr
    }

    /// uma thread pronta; quem chama mapeia a página do TLS
    pub fn create_thread(&mut self, name: &str, entry: u32, stack_top: u32, arg: u32, priority: u32, processor: i32) -> usize {
        let tls = self.allocate_tls();
        let cpu = new_cpu(entry, stack_top, arg, tls, self.tables, self.host);
        let thread = Thread {
            name: name.to_owned(),
            guest_id: self.next_guest_id,
            cpu,
            priority: priority.min(LOWEST_PRIORITY),
            status: Status::Ready,
            tls,
            entry,
            processor,
            wait_objects: Vec::new(),
            wait_all: false,
            wakeup_at: None,
            wait_kind: None,
            wait_address: 0,
            running_since: 0,
            waited: true,
        };
        self.next_guest_id += 1;
        self.threads.push(thread);
        self.threads.len() - 1
    }

    pub fn thread_object(&mut self, id: usize) -> ObjectId {
        if let Some(&object) = self.thread_objects.get(&id) {
            return object;
        }
        let object = self.objects.insert(KObject::Thread(id));
        // o kernel segura um, a thread continua nomeável depois que o jogo fecha os handles
        self.objects.add_ref(object);
        self.thread_objects.insert(id, object);
        object
    }

    pub fn thread_handle(&mut self, id: usize) -> Handle {
        let object = self.thread_object(id);
        self.handles.create(&mut self.objects, object, "Thread")
    }

    fn process_object(&mut self) -> ObjectId {
        if let Some(object) = self.process_object {
            return object;
        }
        let object = self.objects.insert(KObject::Process);
        self.objects.add_ref(object);
        self.process_object = Some(object);
        object
    }

    /// resolve handles e os dois pseudo-handles
    pub fn resolve(&mut self, handle: Handle) -> Option<ObjectId> {
        match handle {
            CURRENT_THREAD => {
                let id = self.current?;
                Some(self.thread_object(id))
            }
            CURRENT_PROCESS => Some(self.process_object()),
            _ => self.handles.resolve(handle),
        }
    }

    pub fn resolve_thread(&mut self, handle: Handle) -> Option<usize> {
        if handle == CURRENT_THREAD {
            return self.current;
        }
        match self.objects.get(self.handles.resolve(handle)?) {
            Some(KObject::Thread(id)) => Some(*id),
            _ => None,
        }
    }

    pub fn create_event(&mut self, reset: ResetType, name: &str) -> (ObjectId, Handle) {
        let id = self.objects.insert(KObject::Event { name: name.to_owned(), reset, signaled: false });
        let handle = self.handles.create(&mut self.objects, id, name);
        (id, handle)
    }

    pub fn create_handle(&mut self, object: KObject, label: &str) -> (ObjectId, Handle) {
        let id = self.objects.insert(object);
        let handle = self.handles.create(&mut self.objects, id, label);
        (id, handle)
    }

    // esperas

    /// uma espera em object terminaria agora para a thread waiter (ref/zakuro/kernel/mod.rs:647-665)
    pub fn is_signaled(&self, object: ObjectId, waiter: usize) -> bool {
        match self.objects.get(object) {
            Some(KObject::Event { signaled, .. }) => *signaled,
            Some(KObject::Semaphore { count, .. }) => *count > 0,
            Some(KObject::Mutex { owner, .. }) => owner.is_none() || *owner == Some(waiter),
            Some(KObject::Thread(id)) => self.threads.get(*id).is_none_or(|t| t.status == Status::Dead),
            // os serviços respondem antes de a SVC voltar, uma sessão nunca é coisa de esperar
            Some(_) | None => true,
        }
    }

    /// consome o sinal que uma espera pegou
    fn acquire(&mut self, object: ObjectId, waiter: usize) {
        match self.objects.get_mut(object) {
            Some(KObject::Event { reset, signaled, .. }) => {
                if *reset == ResetType::OneShot {
                    *signaled = false;
                }
            }
            Some(KObject::Semaphore { count, .. }) => *count -= 1,
            Some(KObject::Mutex { owner, count }) => {
                *owner = Some(waiter);
                *count += 1;
            }
            _ => {}
        }
    }

    /// o índice que uma espera em objects acharia satisfeita agora
    pub fn satisfied(&self, objects: &[ObjectId], wait_all: bool, waiter: usize) -> Option<usize> {
        let signaled = |o: &ObjectId| self.is_signaled(*o, waiter);
        if wait_all {
            objects.iter().all(signaled).then_some(0)
        } else {
            objects.iter().position(signaled)
        }
    }

    /// pega o que uma espera satisfeita pegaria
    pub fn take(&mut self, objects: &[ObjectId], wait_all: bool, index: usize, waiter: usize) {
        if wait_all {
            for &object in objects {
                self.acquire(object, waiter);
            }
        } else if let Some(&object) = objects.get(index) {
            self.acquire(object, waiter);
        }
    }

    /// bloqueia a thread em objects; until é o tick absoluto do timeout
    pub fn begin_wait(&mut self, id: usize, objects: Vec<ObjectId>, wait_all: bool, until: Option<u64>, kind: WaitKind) {
        // o que a thread espera fica vivo enquanto espera, mesmo se o handle fechar
        for &object in &objects {
            self.objects.add_ref(object);
        }
        let thread = &mut self.threads[id];
        thread.wait_objects = objects;
        thread.wait_all = wait_all;
        thread.wakeup_at = until;
        thread.wait_kind = Some(kind);
        thread.status = Status::WaitSync;
        thread.waited = true;
    }

    pub fn sleep(&mut self, id: usize, until: u64) {
        let thread = &mut self.threads[id];
        thread.clear_wait();
        thread.wakeup_at = Some(until);
        thread.wait_kind = Some(WaitKind::Sleep);
        thread.status = Status::Sleeping;
        thread.waited = true;
    }

    pub fn wait_arbiter(&mut self, id: usize, arbiter: ObjectId, address: u32, until: Option<u64>) {
        if let Some(KObject::Arbiter { waiters }) = self.objects.get_mut(arbiter) {
            waiters.push((id, address));
        }
        let thread = &mut self.threads[id];
        thread.clear_wait();
        thread.wait_address = address;
        thread.wakeup_at = until;
        thread.wait_kind = Some(WaitKind::Arbiter);
        thread.status = Status::WaitArbiter;
        thread.waited = true;
    }

    /// acorda até count threads paradas em address (negativo: todas), por ordem de chegada (ref/zakuro/kernel/svc.rs:712-746)
    pub fn signal_arbiter(&mut self, arbiter: ObjectId, address: u32, count: i32) -> usize {
        let mut woken = Vec::new();
        let threads = &self.threads;
        if let Some(KObject::Arbiter { waiters }) = self.objects.get_mut(arbiter) {
            waiters.retain(|&(id, at)| {
                if at != address {
                    return true;
                }
                let parked = &threads[id];
                // uma que já acordou por timeout ou morreu deixou a entrada, sai sem contar
                if parked.status != Status::WaitArbiter || parked.wait_address != address || woken.contains(&id) {
                    return false;
                }
                if count < 0 || (woken.len() as i32) < count {
                    woken.push(id);
                    false
                } else {
                    true
                }
            });
        }
        for &id in &woken {
            self.wake(id, &[(0, result::SUCCESS)]);
        }
        woken.len()
    }

    /// termina a espera da thread, soltando o que segurava, e a deixa pronta com esses registradores
    fn wake(&mut self, id: usize, regs: &[(usize, u32)]) {
        for object in std::mem::take(&mut self.threads[id].wait_objects) {
            self.objects.release(object);
        }
        let thread = &mut self.threads[id];
        thread.clear_wait();
        thread.status = Status::Ready;
        for &(index, value) in regs {
            thread.set_reg(index, value);
        }
    }

    /// dá a cada thread esperando o que ficou livre, as mais urgentes primeiro
    pub fn satisfy_waits(&mut self) {
        let mut order: Vec<usize> = (0..self.threads.len()).filter(|&i| self.threads[i].status == Status::WaitSync).collect();
        order.sort_by_key(|&i| self.threads[i].priority);
        for id in order {
            let objects = self.threads[id].wait_objects.clone();
            let wait_all = self.threads[id].wait_all;
            let Some(index) = self.satisfied(&objects, wait_all, id) else { continue };
            self.take(&objects, wait_all, index, id);
            match self.threads[id].wait_kind {
                Some(WaitKind::SyncN) => self.wake(id, &[(0, result::SUCCESS), (1, index as u32)]),
                _ => self.wake(id, &[(0, result::SUCCESS)]),
            }
        }
    }

    /// acorda quem passou do prazo
    pub fn wake_timeouts(&mut self, now: u64) {
        for id in 0..self.threads.len() {
            let status = self.threads[id].status;
            let due = self.threads[id].wakeup_at.is_some_and(|at| at <= now);
            if !status.blocked() || !due {
                continue;
            }
            match status {
                Status::Sleeping => self.wake(id, &[(0, result::SUCCESS)]),
                _ => self.wake(id, &[(0, result::TIMEOUT)]),
            }
        }
    }

    /// o primeiro tick em que uma thread bloqueada quer acordar
    pub fn next_deadline(&self) -> Option<u64> {
        self.threads.iter().filter(|t| t.status.blocked()).filter_map(|t| t.wakeup_at).min()
    }

    pub fn signal_event(&mut self, object: ObjectId) {
        let pulse = match self.objects.get_mut(object) {
            Some(KObject::Event { reset, signaled, .. }) => {
                *signaled = true;
                *reset == ResetType::Pulse
            }
            _ => return,
        };
        self.satisfy_waits();
        // um pulso solta quem esperava e some, perdido se ninguém esperava
        if pulse {
            if let Some(KObject::Event { signaled, .. }) = self.objects.get_mut(object) {
                *signaled = false;
            }
        }
    }

    pub fn clear_event(&mut self, object: ObjectId) {
        if let Some(KObject::Event { signaled, .. }) = self.objects.get_mut(object) {
            *signaled = false;
        }
    }

    /// solta uma vez o mutex (recursivo); livre, vai para quem espera (ref/zakuro/kernel/svc.rs:525-541)
    pub fn release_mutex(&mut self, object: ObjectId) -> bool {
        let freed = match self.objects.get_mut(object) {
            Some(KObject::Mutex { owner, count }) => {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    *owner = None;
                }
                *count == 0
            }
            _ => return false,
        };
        if freed {
            self.satisfy_waits();
        }
        true
    }

    /// devolve a contagem anterior
    pub fn release_semaphore(&mut self, object: ObjectId, release: i32) -> Option<i32> {
        let previous = match self.objects.get_mut(object) {
            Some(KObject::Semaphore { count, max }) => {
                let previous = *count;
                *count = (*count + release).min(*max);
                previous
            }
            _ => return None,
        };
        self.satisfy_waits();
        Some(previous)
    }

    /// termina a thread; os mutex que ela segura ficam livres (ref/zakuro/kernel/mod.rs:736-762)
    pub fn end_thread(&mut self, id: usize) {
        for object in std::mem::take(&mut self.threads[id].wait_objects) {
            self.objects.release(object);
        }
        let thread = &mut self.threads[id];
        thread.clear_wait();
        thread.status = Status::Dead;
        let tls = thread.tls;
        self.free_tls.push(tls);
        let held: Vec<ObjectId> = self
            .objects
            .iter()
            .filter(|(_, o)| matches!(o, KObject::Mutex { owner: Some(owner), .. } if *owner == id))
            .map(|(o, _)| o)
            .collect();
        for object in held {
            if let Some(KObject::Mutex { owner, count }) = self.objects.get_mut(object) {
                *owner = None;
                *count = 0;
            }
        }
        if self.current == Some(id) {
            self.current = None;
        }
        self.satisfy_waits();
    }

    pub fn live_threads(&self) -> usize {
        self.threads.iter().filter(|t| t.status != Status::Dead).count()
    }

    // escalonamento

    /// escolhe quem roda agora; None quando todas esperam
    pub fn schedule(&mut self, now: u64) -> Option<usize> {
        let best = self.threads.iter().filter(|t| t.runnable()).map(|t| t.priority).min();
        let Some(best) = best else {
            self.current = None;
            return None;
        };
        let keep = self.current.filter(|&c| self.threads[c].runnable() && self.threads[c].priority <= best);
        let mut next = match keep {
            Some(current) => current,
            None => {
                // a próxima pronta de maior prioridade depois da atual, rodízio dentro da prioridade
                let count = self.threads.len();
                let start = self.current.map_or(0, |c| c + 1);
                (0..count).map(|offset| (start + offset) % count).find(|&i| self.threads[i].runnable() && self.threads[i].priority == best)?
            }
        };
        if self.threads[next].waited {
            self.threads[next].waited = false;
            self.threads[next].running_since = now;
        }
        // uma que roda há muito sem esperar dá fatia sim, fatia não às de baixo
        if now.saturating_sub(self.threads[next].running_since) > STARVATION_TICKS {
            self.relief = !self.relief;
            if self.relief {
                let chosen = next;
                let other = (0..self.threads.len())
                    .filter(|&i| i != chosen && self.threads[i].runnable())
                    .min_by_key(|&i| self.threads[i].priority);
                if let Some(other) = other {
                    next = other;
                    if self.threads[next].waited {
                        self.threads[next].waited = false;
                        self.threads[next].running_since = now;
                    }
                }
            }
        }
        if self.current != Some(next) {
            // uma reserva de ldrex nunca sobrevive a uma troca de contexto (ref/zakuro/kernel/thread.rs:76-77)
            // seguro: o Context da thread vive enquanto ela existe e ninguém o segura agora
            unsafe { (*self.threads[next].ctx()).exclusive = 0 };
        }
        self.current = Some(next);
        Some(next)
    }

    /// o que a thread espera, para o relatório
    pub fn describe_wait(&self, id: usize) -> String {
        let thread = &self.threads[id];
        let until = |at: Option<u64>| at.map_or_else(|| "para sempre".to_owned(), |at| format!("até o tick {at}"));
        match thread.status {
            Status::Ready => "pronta".to_owned(),
            Status::Dead => "terminou".to_owned(),
            Status::Sleeping => format!("dormindo {}", until(thread.wakeup_at)),
            Status::WaitArbiter => format!("no árbitro em 0x{:08X} {}", thread.wait_address, until(thread.wakeup_at)),
            Status::WaitSync => {
                let objects: Vec<String> = thread
                    .wait_objects
                    .iter()
                    .map(|&o| {
                        let kind = self.objects.get(o).map_or("sumiu", |o| o.type_name());
                        let name = match self.objects.get(o) {
                            Some(KObject::Event { name, .. }) => format!(" {name}"),
                            Some(KObject::Mutex { owner: Some(owner), .. }) => format!(" com {}", self.threads[*owner].name),
                            _ => String::new(),
                        };
                        format!("{} {kind}{name}", self.handles.label_of(o))
                    })
                    .collect();
                format!("esperando {} de [{}] {}", if thread.wait_all { "todos" } else { "um" }, objects.join(", "), until(thread.wakeup_at))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel() -> Kernel {
        Kernel::new((std::ptr::null(), std::ptr::null()), std::ptr::null(), 0x3000_0000, 0)
    }

    #[test]
    fn handles_contam_referencias() {
        let mut k = kernel();
        let (id, handle) = k.create_event(ResetType::OneShot, "e");
        let copy = k.handles.create(&mut k.objects, id, "e");
        assert_eq!(k.objects.refs(id), 2);
        assert!(k.handles.close(&mut k.objects, handle));
        assert!(k.objects.get(id).is_some());
        assert!(k.handles.close(&mut k.objects, copy));
        assert!(k.objects.get(id).is_none());
        assert!(!k.handles.close(&mut k.objects, copy));
        assert!(handle >= 0x0001_0000);
    }

    #[test]
    fn evento_acorda_quem_espera_com_o_indice() {
        let mut k = kernel();
        let main = k.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let (a, _) = k.create_event(ResetType::OneShot, "a");
        let (b, _) = k.create_event(ResetType::OneShot, "b");
        k.begin_wait(main, vec![a, b], false, None, WaitKind::SyncN);
        assert_eq!(k.schedule(0), None);
        k.signal_event(b);
        assert_eq!(k.threads[main].status, Status::Ready);
        assert_eq!(k.threads[main].regs()[0], 0);
        assert_eq!(k.threads[main].regs()[1], 1);
        // OneShot: quem pegou consumiu
        assert!(!k.is_signaled(b, main));
    }

    #[test]
    fn pulso_sem_ninguem_esperando_se_perde() {
        let mut k = kernel();
        let main = k.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let (p, _) = k.create_event(ResetType::Pulse, "p");
        k.signal_event(p);
        assert!(!k.is_signaled(p, main));
        let (s, _) = k.create_event(ResetType::Sticky, "s");
        k.signal_event(s);
        assert!(k.is_signaled(s, main));
    }

    #[test]
    fn mutex_recursivo_passa_para_quem_espera() {
        let mut k = kernel();
        let a = k.create_thread("a", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let b = k.create_thread("b", 0x0010_0000, 0x0FF0_0000, 0, 0x30, 0);
        let (m, _) = k.create_handle(KObject::Mutex { owner: None, count: 0 }, "m");
        k.take(&[m], false, 0, a);
        k.take(&[m], false, 0, a);
        assert!(!k.is_signaled(m, b));
        k.begin_wait(b, vec![m], false, None, WaitKind::Sync1);
        k.release_mutex(m);
        assert_eq!(k.threads[b].status, Status::WaitSync);
        k.release_mutex(m);
        assert_eq!(k.threads[b].status, Status::Ready);
        assert!(matches!(k.objects.get(m), Some(KObject::Mutex { owner: Some(owner), count: 1 }) if *owner == b));
    }

    #[test]
    fn timeout_devolve_o_codigo_de_timeout() {
        let mut k = kernel();
        let main = k.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let (e, _) = k.create_event(ResetType::OneShot, "e");
        k.begin_wait(main, vec![e], false, Some(1000), WaitKind::Sync1);
        assert_eq!(k.next_deadline(), Some(1000));
        k.wake_timeouts(999);
        assert_eq!(k.threads[main].status, Status::WaitSync);
        k.wake_timeouts(1000);
        assert_eq!(k.threads[main].status, Status::Ready);
        assert_eq!(k.threads[main].regs()[0], result::TIMEOUT);
        // a espera soltou a referência, fechar o único handle libera o evento
        assert_eq!(k.objects.refs(e), 1);
    }

    #[test]
    fn arbitro_acorda_por_ordem_de_chegada() {
        let mut k = kernel();
        let a = k.create_thread("a", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let b = k.create_thread("b", 0x0010_0000, 0x0FF0_0000, 0, 0x30, 0);
        let (arb, _) = k.create_handle(KObject::Arbiter { waiters: Vec::new() }, "arb");
        k.wait_arbiter(a, arb, 0x0800_0000, None);
        k.wait_arbiter(b, arb, 0x0800_0000, None);
        assert_eq!(k.signal_arbiter(arb, 0x0800_0000, 1), 1);
        assert_eq!(k.threads[a].status, Status::Ready);
        assert_eq!(k.threads[b].status, Status::WaitArbiter);
        assert_eq!(k.signal_arbiter(arb, 0x0800_0000, -1), 1);
        assert_eq!(k.threads[b].status, Status::Ready);
    }

    #[test]
    fn escalonador_respeita_prioridade_e_fim_de_thread() {
        let mut k = kernel();
        let main = k.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let worker = k.create_thread("worker", 0x0010_0000, 0x0FF0_0000, 0, 0x18, 0);
        assert_eq!(k.schedule(0), Some(worker));
        let handle = k.thread_handle(worker);
        let object = k.resolve(handle).unwrap();
        k.begin_wait(main, vec![object], false, None, WaitKind::Sync1);
        k.end_thread(worker);
        assert_eq!(k.threads[main].status, Status::Ready);
        assert_eq!(k.schedule(0), Some(main));
        assert_eq!(k.live_threads(), 1);
        // o TLS da que terminou vai para a próxima
        let tls = k.threads[worker].tls;
        let next = k.create_thread("next", 0x0010_0000, 0x0FF0_0000, 0, 0x30, 0);
        assert_eq!(k.threads[next].tls, tls);
    }

    #[test]
    fn context_novo_aponta_para_os_proprios_vfp() {
        let mut k = kernel();
        let t = k.create_thread("t", 0x0010_0001, 0x1000_0000, 7, 0x30, 0);
        let ctx = k.threads[t].ctx();
        // seguro: a thread existe
        unsafe {
            assert_eq!((*ctx).thumb, 1);
            assert_eq!((*ctx).r[15], 0x0010_0000);
            assert_eq!((*ctx).r[0], 7);
            assert_eq!((*ctx).r[14], THREAD_EXIT_MAGIC);
            assert_eq!((*ctx).held_floor, NOTHING_HELD);
            *(*ctx).vfp.add(31) = 5;
            *(*ctx).fpscr = 9;
        }
        let _ = &mut k;
    }
}
