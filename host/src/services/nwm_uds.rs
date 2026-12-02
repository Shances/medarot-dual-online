// Portado do emulador Zakuro (MIT License - Copyright (c) 2024 Zakuro Authors)
// Adaptado para o host nativo do Medarot Dual (medarot-host).
//! nwm::UDS: serviço de comunicação sem fio local do 3DS.
//! Permite que os consoles descubram redes locais criadas por outros consoles, entrem nelas
//! e troquem pacotes de dados através de uma sala de rede (room).
//! Sem uma sala conectada, o serviço responde como se o rádio sem fio estivesse desligado.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use zakuro_common::result::{Level, Module, ResultCode, Summary};

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::{KObject, ObjectId, ResetType};
use crate::room::{Mac, BROADCAST};

// Estados retornados por GetConnectionStatus
pub const NOT_CONNECTED: u32 = 3;
pub const HOST: u32 = 6;
pub const CONNECTING: u32 = 7;
pub const CLIENT: u32 = 9;
pub const SPECTATOR: u32 = 10;

// Motivos da última mudança de estado
pub const ESTABLISHED: u32 = 1;
pub const LOST: u32 = 4;

pub const NETWORK_SIZE: usize = 0x108;
pub const NODE_SIZE: usize = 0x28;
pub const MAX_NODES: usize = 16;
pub const BROADCAST_NODE: u16 = 0xFFFF;
pub const HOST_NODE: u16 = 1;
pub const DEFAULT_CHANNEL: u8 = 11;
pub const APPLICATION_DATA: usize = 0xC8;

/// O beacon do host é transmitido a cada 100 unidades de tempo de 1,024 ms (102,4 ms)
pub const BEACON_NANOS: u64 = 102_400_000;
/// Uma busca (scan) leva aproximadamente este tempo no console
pub const SCAN_NANOS: u64 = 300_000_000;
/// Conexão aguarda este tempo pela resposta do host
pub const JOIN_NANOS: u64 = 5_000_000_000;
pub const MAX_BINDS: usize = 16;
pub const MIN_RECEIVE_BUFFER: u32 = 0x5F4;
pub const MAX_SEND: u32 = 0x5C6;
/// Beacons mantidos entre buscas, um por host
pub const MAX_BEACONS: usize = 15;
pub const NINTENDO_OUI: [u8; 3] = [0x00, 0x1F, 0x32];
pub const FIRST_TAG_DATA: usize = 0xFA;

// Códigos de erro do UDS
pub const TOO_LARGE: u32 = 1001;
pub const NOT_AUTHORIZED: u32 = 1002;
pub const OUT_OF_MEMORY: u32 = 1011;
pub const NOT_FOUND: u32 = 1018;
pub const TIMEOUT: u32 = 1022;
pub const WRONG_STATUS: u32 = 490;

pub fn result(description: u32, summary: Summary, level: Level) -> u32 {
    ResultCode::new(level, summary, Module::Uds, description).0
}

/// Mensagens trocadas entre consoles através da sala
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Wireless {
    /// Beacon do host, como o título lê em uma busca
    Beacon { channel: u8, frame: Vec<u8> },
    /// Console solicita entrada na rede que o host abriu
    Join { network_id: u32, spectator: bool, passphrase: Vec<u8>, node: Vec<u8> },
    /// O host aceita a entrada como nó
    Welcome { node_id: u16, network: Vec<u8>, peers: Vec<Peer> },
    /// O host recusa a entrada
    Refused,
    /// Membros presentes na rede, atualizado a cada alteração
    Peers(Vec<Peer>),
    /// Cliente sai ou o host finaliza/expulsa cliente
    Leave,
    /// Pacote de dados para um nó específico ou para todos
    Data { network_id: u32, channel: u8, from: u16, to: u16, payload: Vec<u8> },
}

/// Nó de uma rede, seu endereço e informações descritas pelo jogo
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Peer {
    pub node_id: u16,
    pub mac: Mac,
    pub node: Vec<u8>,
}

/// Estado retornado por GetConnectionStatus
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Status {
    pub status: u32,
    pub reason: u32,
    pub node_id: u16,
    pub changed: u16,
    pub nodes: [u16; MAX_NODES],
    pub total: u8,
    pub max: u8,
    pub bitmask: u16,
}

impl Status {
    pub fn words(&self) -> [u32; 12] {
        let mut bytes = [0u8; 0x30];
        bytes[0..4].copy_from_slice(&self.status.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.reason.to_le_bytes());
        bytes[8..10].copy_from_slice(&self.node_id.to_le_bytes());
        bytes[10..12].copy_from_slice(&self.changed.to_le_bytes());
        for (i, node) in self.nodes.iter().enumerate() {
            bytes[12 + i * 2..14 + i * 2].copy_from_slice(&node.to_le_bytes());
        }
        bytes[0x2C] = self.total;
        bytes[0x2D] = self.max;
        bytes[0x2E..0x30].copy_from_slice(&self.bitmask.to_le_bytes());
        std::array::from_fn(|i| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
    }

    pub fn take_peers(&mut self, peers: &[Peer]) {
        let before = self.bitmask;
        self.nodes = [0; MAX_NODES];
        self.bitmask = 0;
        for peer in peers.iter().filter(|peer| (1..=MAX_NODES as u16).contains(&peer.node_id)) {
            let index = peer.node_id as usize - 1;
            self.nodes[index] = peer.node_id;
            self.bitmask |= 1 << index;
        }
        self.total = self.bitmask.count_ones() as u8;
        self.changed |= before ^ self.bitmask;
    }
}

#[derive(Debug)]
pub struct Bind {
    pub id: u32,
    pub channel: u8,
    pub from: u16,
    pub event: ObjectId,
    pub queue: VecDeque<(u16, Vec<u8>)>,
}

#[derive(Debug)]
pub struct Beacon {
    pub mac: Mac,
    pub channel: u8,
    pub frame: Vec<u8>,
}

#[derive(Debug)]
pub struct Joining {
    pub thread: usize,
    pub event: ObjectId,
    pub until: u64,
    pub spectator: bool,
}

#[derive(Debug, Default)]
pub struct UdsState {
    pub initialized: bool,
    pub status_event: Option<ObjectId>,
    pub node: Vec<u8>,
    pub status: Status,
    pub network: Vec<u8>,
    pub host: Option<Mac>,
    pub passphrase: Vec<u8>,
    pub peers: Vec<Peer>,
    pub binds: Vec<Bind>,
    pub beacons: VecDeque<Beacon>,
    pub next_beacon: Option<u64>,
    pub joining: Option<Joining>,
    /// Diagnóstico (MEDAROT_PERDA / MEDAROT_ATRASO_QUADROS): pacotes de dados retidos até o quadro indicado
    pub atrasados: VecDeque<(u64, Mac, Vec<u8>)>,
    /// Estado do gerador pseudoaleatório da injeção de perda (determinístico por semente)
    pub sorteio: u64,
    pub perdidos: u64,
}

impl UdsState {
    pub fn network_id(&self) -> u32 {
        self.network.get(0x18..0x1C).map_or(0, |id| u32::from_be_bytes(id.try_into().unwrap()))
    }

    pub fn connected(&self) -> bool {
        matches!(self.status.status, HOST | CLIENT | SPECTATOR)
    }
}

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    // Sem sala a rede sem fio está desligada, a menos que o título já tenha sido inicializado numa sala aberta
    if !emu.services.uds.initialized && emu.services.room.as_ref().is_none_or(|room| !room.open()) {
        return false;
    }
    let command = header.command();
    let word = |emu: &mut Emu, index: u32| buffer.get(&mut emu.mem, index);
    match command {
        // Initialize(size, node, block) / InitializeWithVersion(size, node, version, block)
        0x0001 | 0x001B => {
            let node: Vec<u8> = (2..12).flat_map(|i| word(emu, i).to_le_bytes()).collect();
            let event = initialize(emu, node);
            let handle = emu.kernel.handles.create(&mut emu.kernel.objects, event, "UDS status event");
            buffer.set(&mut emu.mem, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut emu.mem, 1, 0);
            buffer.set(&mut emu.mem, 2, Descriptor::handles(1));
            buffer.set(&mut emu.mem, 3, handle);
        }
        // Scrap / Finalize
        0x0002 | 0x0003 => {
            leave(emu);
            let uds = &mut emu.services.uds;
            uds.initialized = false;
            uds.binds.clear();
            uds.beacons.clear();
            uds.status = Status { status: NOT_CONNECTED, ..Status::default() };
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // EjectClient(node)
        0x0005 => {
            let node_id = word(emu, 1) as u16;
            if emu.services.uds.status.status == HOST {
                if let Some(peer) = emu.services.uds.peers.iter().find(|peer| peer.node_id == node_id && node_id != HOST_NODE).cloned() {
                    send(emu, peer.mac, &Wireless::Leave);
                    drop_peer(emu, peer.mac);
                }
            }
            reply_result(emu, buffer, command, 0);
        }
        // UpdateNetworkAttribute(bits, set)
        0x0007 => {
            let (bits, set) = (word(emu, 1) as u16, word(emu, 2) & 0xFF != 0);
            let uds = &mut emu.services.uds;
            if uds.status.status == HOST && uds.network.len() == NETWORK_SIZE {
                let mut attributes = u16::from_be_bytes([uds.network[0x16], uds.network[0x17]]);
                if set {
                    attributes |= bits;
                } else {
                    attributes &= !bits;
                }
                uds.network[0x16..0x18].copy_from_slice(&attributes.to_be_bytes());
            }
            reply_result(emu, buffer, command, 0);
        }
        // DestroyNetwork
        0x0008 => {
            if emu.services.uds.status.status != HOST {
                reply_result(emu, buffer, command, result(WRONG_STATUS, Summary::InvalidState, Level::Status));
                return true;
            }
            leave(emu);
            reply_result(emu, buffer, command, 0);
        }
        // DisconnectNetwork
        0x000A => {
            if emu.services.uds.status.status == HOST {
                reply_result(emu, buffer, command, result(WRONG_STATUS, Summary::InvalidState, Level::Status));
                return true;
            }
            leave(emu);
            reply_result(emu, buffer, command, 0);
        }
        // GetConnectionStatus
        0x000B => {
            let status = emu.services.uds.status;
            if std::env::var_os("MEDAROT_DEPURA_UDS").is_some() {
                eprintln!("UDS GetConnectionStatus quadro {}: {:08x?}", emu.frames, status.words());
            }
            emu.services.uds.status.changed = 0;
            buffer.reply(&mut emu.mem, command, &status.words());
        }
        // Dois valores não utilizados pelos jogos
        0x000C => buffer.reply(&mut emu.mem, command, &[0, 0]),
        // GetNodeInformation(node)
        0x000D => {
            let node_id = word(emu, 1) as u16;
            match emu.services.uds.peers.iter().find(|peer| peer.node_id == node_id) {
                Some(peer) => {
                    let node = node_bytes(peer);
                    let words: Vec<u32> = node.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
                    buffer.reply(&mut emu.mem, command, &words);
                }
                None => reply_result(emu, buffer, command, result(NOT_FOUND, Summary::WrongArgument, Level::Usage)),
            }
        }
        // StartScan(size, scan input, comm id, id8, event, buffer)
        0x000F => {
            let size = word(emu, 1);
            let mac: Vec<u8> = [4, 5].iter().flat_map(|&i| word(emu, i).to_le_bytes()).take(6).collect();
            let pointer = word(emu, 20);
            scan(emu, pointer, size, mac.try_into().unwrap());
            reply_result(emu, buffer, command, 0);
            let cur = emu.current();
            let now = emu.clock.now();
            emu.kernel.sleep(cur, now + crate::clock::nanos_to_ticks(SCAN_NANOS));
        }
        // SetApplicationData(size, data)
        0x0010 => {
            let size = word(emu, 1) as usize;
            if size > APPLICATION_DATA {
                reply_result(emu, buffer, command, result(TOO_LARGE, Summary::WrongArgument, Level::Usage));
                return true;
            }
            let pointer = word(emu, 3);
            let data = emu.mem.read_vec(pointer, size);
            let uds = &mut emu.services.uds;
            if uds.network.len() == NETWORK_SIZE {
                uds.network[0x3F] = size as u8;
                uds.network[0x40..0x40 + size].copy_from_slice(&data);
            }
            reply_result(emu, buffer, command, 0);
        }
        // GetApplicationData(size)
        0x0011 => {
            let room = word(emu, 1) as usize;
            let uds = &emu.services.uds;
            let size = uds.network.get(0x3F).map_or(0, |&size| size as usize).min(APPLICATION_DATA);
            if room < size || size == 0 {
                buffer.reply(&mut emu.mem, command, &[0]);
                return true;
            }
            let data = uds.network[0x40..0x40 + size].to_vec();
            let destination = reply_static(emu, buffer, command, &[size as u32], &data, data.len());
            debug!("uds: os dados de aplicação foram para 0x{destination:08X}");
        }
        // Bind(bind id, receive buffer size, data channel, node)
        0x0012 => {
            let (id, size, channel, from) = (word(emu, 1), word(emu, 2), word(emu, 3) as u8, word(emu, 4) as u16);
            let code = if id == 0 || channel == 0 {
                Some(result(NOT_AUTHORIZED, Summary::WrongArgument, Level::Usage))
            } else if emu.services.uds.binds.len() >= MAX_BINDS {
                Some(result(OUT_OF_MEMORY, Summary::OutOfResource, Level::Status))
            } else if size < MIN_RECEIVE_BUFFER {
                Some(result(TOO_LARGE, Summary::WrongArgument, Level::Usage))
            } else {
                None
            };
            if let Some(code) = code {
                reply_result(emu, buffer, command, code);
                return true;
            }
            let event = emu.kernel.objects.insert(KObject::Event {
                name: "UDS bind".to_owned(),
                reset: ResetType::OneShot,
                signaled: false,
            });
            emu.kernel.objects.add_ref(event);
            emu.services.uds.binds.retain(|bind| bind.id != id);
            emu.services.uds.binds.push(Bind { id, channel, from, event, queue: VecDeque::new() });
            let handle = emu.kernel.handles.create(&mut emu.kernel.objects, event, "UDS bind event");
            buffer.set(&mut emu.mem, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut emu.mem, 1, 0);
            buffer.set(&mut emu.mem, 2, Descriptor::handles(1));
            buffer.set(&mut emu.mem, 3, handle);
        }
        // Unbind(bind id)
        0x0013 => {
            let id = word(emu, 1);
            if let Some(index) = emu.services.uds.binds.iter().position(|bind| bind.id == id) {
                let bind = emu.services.uds.binds.remove(index);
                emu.kernel.objects.release(bind.event);
            }
            reply_result(emu, buffer, command, 0);
        }
        // PullPacket(bind id, buffer words, buffer size)
        0x0014 => {
            let (id, words, most) = (word(emu, 1), word(emu, 2), word(emu, 3));
            let room = (words.min(0x172) << 2) as usize;
            let uds = &mut emu.services.uds;
            let Some(bind) = uds.binds.iter_mut().find(|bind| bind.id == id).filter(|_| matches!(uds.status.status, HOST | CLIENT | SPECTATOR)) else {
                reply_result(emu, buffer, command, result(NOT_AUTHORIZED, Summary::InvalidState, Level::Status));
                return true;
            };
            match bind.queue.front() {
                Some((_, payload)) if payload.len() > most as usize => {
                    reply_result(emu, buffer, command, result(TOO_LARGE, Summary::WrongArgument, Level::Usage));
                }
                Some(_) => {
                    let (from, payload) = bind.queue.pop_front().unwrap();
                    if std::env::var_os("MEDAROT_PACOTES").is_some() {
                        eprintln!("PACOTE_ENTREGA quadro {} bind={} de={} tam={} dados={:02X?}", emu.frames, id, from, payload.len(), &payload[..payload.len().min(12)]);
                    }
                    reply_static(emu, buffer, command, &[payload.len() as u32, from as u32], &payload, room);
                }
                None => {
                    reply_static(emu, buffer, command, &[0, 0], &[], room);
                }
            }
        }
        // SendTo(?, node, data channel, buffer words, size, flags, data)
        0x0017 => {
            let (to, channel, size, flags) = (word(emu, 2) as u16, word(emu, 3) as u8, word(emu, 5), word(emu, 6) as u8);
            let pointer = word(emu, 8);
            let code = send_to(emu, to, channel, size, flags, pointer);
            reply_result(emu, buffer, command, code);
        }
        // GetChannel
        0x001A => {
            let uds = &emu.services.uds;
            let channel = if uds.connected() { uds.network.get(6).copied().filter(|&c| c != 0).unwrap_or(DEFAULT_CHANNEL) } else { 0 };
            buffer.reply(&mut emu.mem, command, &[channel as u32]);
        }
        // CreateNetwork2(passphrase size, network, passphrase)
        0x001D => {
            let pointer = word(emu, 3);
            let network = emu.mem.read_vec(pointer, NETWORK_SIZE);
            let size = word(emu, 1).min(0xFF) as usize;
            let pointer = word(emu, 5);
            let passphrase = emu.mem.read_vec(pointer, size);
            let code = host(emu, network, passphrase);
            reply_result(emu, buffer, command, code);
        }
        // ConnectNetwork2(type, passphrase size, network, passphrase)
        0x001E => {
            let spectator = word(emu, 1) & 0xFF == 2;
            let size = word(emu, 2).min(0xFF) as usize;
            let pointer = word(emu, 4);
            let network = emu.mem.read_vec(pointer, NETWORK_SIZE);
            let pointer = word(emu, 6);
            let passphrase = emu.mem.read_vec(pointer, size);
            join(emu, buffer, network, passphrase, spectator);
        }
        // GetNodeInformationList(network, tag 0, tag 1)
        0x001F => {
            let pointer = word(emu, 2);
            let network = emu.mem.read_vec(pointer, NETWORK_SIZE);
            let tag = |emu: &mut Emu, descriptor: u32, pointer: u32| {
                let size = match Descriptor::parse(descriptor) {
                    Descriptor::Static { size, .. } => size as usize,
                    _ => 0,
                };
                emu.mem.read_vec(pointer, size.min(0x100))
            };
            let (descriptor, pointer) = (word(emu, 3), word(emu, 4));
            let first = tag(emu, descriptor, pointer);
            let (descriptor, pointer) = (word(emu, 5), word(emu, 6));
            let second = tag(emu, descriptor, pointer);
            let nodes = beacon_nodes(&network, &first, &second);
            reply_static(emu, buffer, command, &[], &nodes, nodes.len());
        }
        // Configurações e no-ops aceitos (SetProbeResponseParam 0x0021, etc.)
        0x0006 | 0x0015 | 0x0016 | 0x0018 | 0x0019 | 0x001C | 0x0020 | 0x0021 | 0x0022 => {
            reply_result(emu, buffer, command, 0);
        }
        0x0023 => buffer.reply(&mut emu.mem, command, &[0]),
        _ => return false,
    }
    true
}

fn reply_result(emu: &mut Emu, buffer: &CommandBuffer, command: u16, code: u32) {
    if code == 0 {
        buffer.reply(&mut emu.mem, command, &[]);
    } else {
        buffer.reply_error(&mut emu.mem, command, code);
    }
}

/// Responde com parâmetros e bytes no primeiro buffer estático (id 0) do cliente
fn reply_static(emu: &mut Emu, buffer: &CommandBuffer, command: u16, words: &[u32], bytes: &[u8], length: usize) -> u32 {
    let (destination, capacity) = buffer.static_buffer(&mut emu.mem, 0);
    let length = length.min(capacity as usize);
    let mut out = vec![0u8; length];
    let copied = bytes.len().min(length);
    out[..copied].copy_from_slice(&bytes[..copied]);
    emu.mem.write_bytes(destination, &out);
    let normal = words.len() as u32 + 1;
    buffer.set(&mut emu.mem, 0, Header::new(command, normal, 2).0);
    buffer.set(&mut emu.mem, 1, 0);
    for (i, &value) in words.iter().enumerate() {
        buffer.set(&mut emu.mem, 2 + i as u32, value);
    }
    buffer.set(&mut emu.mem, normal + 1, Descriptor::static_buffer(length as u32, 0));
    buffer.set(&mut emu.mem, normal + 2, destination);
    destination
}

fn node_bytes(peer: &Peer) -> Vec<u8> {
    let mut node = peer.node.clone();
    node.resize(NODE_SIZE, 0);
    node[0x20..0x22].copy_from_slice(&peer.node_id.to_le_bytes());
    node
}

fn signal_status(emu: &mut Emu) {
    if let Some(event) = emu.services.uds.status_event {
        emu.kernel.signal_event(event);
    }
}

fn send(emu: &Emu, to: Mac, message: &Wireless) {
    let Some(room) = &emu.services.room else { return };
    match postcard::to_allocvec(message) {
        Ok(body) => room.send(to, body),
        Err(error) => warn!("uds: não foi possível codificar {message:?}: {error}"),
    }
}

fn initialize(emu: &mut Emu, node: Vec<u8>) -> ObjectId {
    leave(emu);
    let event = match emu.services.uds.status_event {
        Some(event) => event,
        None => {
            let event = emu.kernel.objects.insert(KObject::Event {
                name: "UDS status".to_owned(),
                reset: ResetType::OneShot,
                signaled: false,
            });
            emu.kernel.objects.add_ref(event);
            event
        }
    };
    let uds = &mut emu.services.uds;
    uds.status_event = Some(event);
    uds.node = node;
    uds.initialized = true;
    uds.status = Status { status: NOT_CONNECTED, ..Status::default() };
    uds.binds.clear();
    uds.beacons.clear();
    event
}

fn host(emu: &mut Emu, mut network: Vec<u8>, passphrase: Vec<u8>) -> u32 {
    let Some(mac) = emu.services.room.as_ref().filter(|room| room.open()).map(|room| room.mac()) else {
        return result(NOT_AUTHORIZED, Summary::InvalidState, Level::Status);
    };
    let max = network[0x1D].clamp(2, MAX_NODES as u8);
    network[0..6].copy_from_slice(&mac);
    if network[6] == 0 {
        network[6] = DEFAULT_CHANNEL;
    }
    network[0x0C..0x0F].copy_from_slice(&NINTENDO_OUI);
    network[0x0F] = 21;
    network[0x1C] = 1;
    network[0x1D] = max;
    network[0x3F] = network[0x3F].min(APPLICATION_DATA as u8);
    let tick = emu.clock.now();
    let uds = &mut emu.services.uds;
    let me = Peer { node_id: HOST_NODE, mac, node: uds.node.clone() };
    uds.peers = vec![me];
    uds.network = network;
    uds.passphrase = passphrase;
    uds.host = Some(mac);
    uds.status = Status { status: HOST, reason: ESTABLISHED, node_id: HOST_NODE, max, ..Status::default() };
    let peers = uds.peers.clone();
    uds.status.take_peers(&peers);
    uds.next_beacon = Some(tick);
    debug!("uds: hospedando rede {:08X} para até {max} nós", uds.network_id());
    signal_status(emu);
    0
}

fn join(emu: &mut Emu, buffer: &CommandBuffer, network: Vec<u8>, passphrase: Vec<u8>, spectator: bool) {
    let host: Mac = network[0..6].try_into().unwrap();
    let network_id = u32::from_be_bytes(network[0x18..0x1C].try_into().unwrap());
    reply_result(emu, buffer, 0x001E, result(TIMEOUT, Summary::Canceled, Level::Status));
    let thread = emu.current();
    if emu.services.room.as_ref().is_none_or(|room| !room.open()) {
        return;
    }
    let node = emu.services.uds.node.clone();
    send(emu, host, &Wireless::Join { network_id, spectator, passphrase, node });
    let event = emu.kernel.objects.insert(KObject::Event {
        name: "UDS join".to_owned(),
        reset: ResetType::OneShot,
        signaled: false,
    });
    emu.kernel.objects.add_ref(event);
    let tick = emu.clock.now();
    let wait = crate::clock::nanos_to_ticks(JOIN_NANOS);
    emu.kernel.begin_wait(thread, vec![event], false, Some(tick + wait), crate::kernel::WaitKind::Sync1);
    let uds = &mut emu.services.uds;
    uds.network = network;
    uds.host = Some(host);
    uds.status.status = CONNECTING;
    uds.joining = Some(Joining { thread, event, until: tick + wait, spectator });
    info!("uds: conectando à rede {network_id:08X} de {}", mac_text(&host));
}

fn leave(emu: &mut Emu) {
    let clients: Vec<Mac> = {
        let uds = &emu.services.uds;
        match uds.status.status {
            HOST => uds.peers.iter().filter(|peer| peer.node_id != HOST_NODE).map(|peer| peer.mac).collect(),
            CLIENT | SPECTATOR | CONNECTING => {
                if let Some(host) = uds.host {
                    send(emu, host, &Wireless::Leave);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    };
    for mac in clients {
        send(emu, mac, &Wireless::Leave);
    }
    let reason = emu.services.uds.status.reason;
    end(emu, NOT_CONNECTED, reason);
}

fn end(emu: &mut Emu, status: u32, reason: u32) {
    let was = emu.services.uds.status.status;
    if let Some(joining) = emu.services.uds.joining.take() {
        emu.kernel.signal_event(joining.event);
        emu.kernel.objects.release(joining.event);
    }
    let uds = &mut emu.services.uds;
    uds.peers.clear();
    uds.host = None;
    uds.next_beacon = None;
    uds.passphrase.clear();
    for bind in &mut uds.binds {
        bind.queue.clear();
    }
    let node_id = uds.status.node_id;
    uds.status = Status { status, reason, node_id, ..Status::default() };
    if was != status {
        signal_status(emu);
    }
}

fn drop_peer(emu: &mut Emu, mac: Mac) {
    let peers = {
        let uds = &mut emu.services.uds;
        let before = uds.peers.len();
        uds.peers.retain(|peer| peer.mac != mac || peer.node_id == HOST_NODE);
        if uds.peers.len() == before {
            return;
        }
        let peers = uds.peers.clone();
        uds.status.take_peers(&peers);
        let total = uds.status.total;
        if let Some(count) = uds.network.get_mut(0x1C) {
            *count = total;
        }
        peers
    };
    tell_peers(emu, &peers);
    signal_status(emu);
}

fn tell_peers(emu: &mut Emu, peers: &[Peer]) {
    for peer in peers.iter().filter(|peer| peer.node_id != HOST_NODE) {
        send(emu, peer.mac, &Wireless::Peers(peers.to_vec()));
    }
}

fn send_to(emu: &mut Emu, to: u16, channel: u8, size: u32, flags: u8, pointer: u32) -> u32 {
    let uds = &emu.services.uds;
    if !matches!(uds.status.status, HOST | CLIENT) {
        return result(NOT_AUTHORIZED, Summary::InvalidState, Level::Status);
    }
    if to == 0 || to == uds.status.node_id {
        return result(NOT_FOUND, Summary::WrongArgument, Level::Status);
    }
    if size > MAX_SEND {
        return result(TOO_LARGE, Summary::WrongArgument, Level::Usage);
    }
    let broadcast = to == BROADCAST_NODE || flags & 0x2 != 0;
    let mac = if broadcast {
        BROADCAST
    } else if to == HOST_NODE {
        match uds.host {
            Some(host) => host,
            None => return result(NOT_FOUND, Summary::WrongArgument, Level::Status),
        }
    } else {
        match uds.peers.iter().find(|peer| peer.node_id == to) {
            Some(peer) => peer.mac,
            None => return result(NOT_FOUND, Summary::WrongArgument, Level::Status),
        }
    };
    let network_id = uds.network_id();
    let node_id = uds.status.node_id;
    let payload = emu.mem.read_vec(pointer, size as usize);
    if std::env::var_os("MEDAROT_PACOTES").is_some() {
        eprintln!("PACOTE_ENVIA quadro {} de={} para={} canal={} tam={} dados={:02X?}", emu.frames, node_id, to, channel, size, &payload[..payload.len().min(0x90)]);
    }
    let message = Wireless::Data {
        network_id,
        channel,
        from: node_id,
        to: if broadcast { BROADCAST_NODE } else { to },
        payload,
    };
    // Diagnóstico de robustez, só por variável de ambiente: descarta uma fração dos pacotes de dados
    // (MEDAROT_PERDA=0.05) e/ou os retém por N quadros antes de enviar (MEDAROT_ATRASO_QUADROS=3)
    if let Some(perda) = std::env::var("MEDAROT_PERDA").ok().and_then(|v| v.parse::<f64>().ok()) {
        if sorteia(&mut emu.services.uds.sorteio) < perda {
            emu.services.uds.perdidos += 1;
            if std::env::var_os("MEDAROT_PACOTES").is_some() {
                eprintln!("PACOTE_PERDA_INJETADA quadro {} total={}", emu.frames, emu.services.uds.perdidos);
            }
            return 0;
        }
    }
    if let Some(atraso) = std::env::var("MEDAROT_ATRASO_QUADROS").ok().and_then(|v| v.parse::<u64>().ok()).filter(|&a| a > 0) {
        match postcard::to_allocvec(&message) {
            Ok(body) => emu.services.uds.atrasados.push_back((emu.frames as u64 + atraso, mac, body)),
            Err(error) => warn!("uds: não foi possível codificar {message:?}: {error}"),
        }
        return 0;
    }
    send(emu, mac, &message);
    0
}

/// xorshift64 com semente fixa (MEDAROT_SEMENTE, padrão 1): mesma sequência de perdas em toda execução
fn sorteia(estado: &mut u64) -> f64 {
    if *estado == 0 {
        *estado = std::env::var("MEDAROT_SEMENTE").ok().and_then(|v| v.parse().ok()).filter(|&v: &u64| v != 0).unwrap_or(1);
    }
    *estado ^= *estado << 13;
    *estado ^= *estado >> 7;
    *estado ^= *estado << 17;
    (*estado >> 11) as f64 / (1u64 << 53) as f64
}

fn scan(emu: &mut Emu, pointer: u32, size: u32, wanted: Mac) {
    let uds = &mut emu.services.uds;
    let mut taken = Vec::new();
    uds.beacons.retain(|beacon| {
        if wanted == BROADCAST || beacon.mac == wanted {
            taken.push((beacon.mac, beacon.channel, beacon.frame.clone()));
            false
        } else {
            true
        }
    });
    let mut out = vec![0u8; 0xC];
    let mut count = 0u32;
    for (mac, channel, frame) in taken {
        let length = 0x1C + frame.len();
        if out.len() + length > size as usize {
            break;
        }
        let mut entry = vec![0u8; 0x1C];
        entry[0..4].copy_from_slice(&(length as u32).to_le_bytes());
        entry[5] = channel;
        entry[8..14].copy_from_slice(&mac);
        entry[0x14..0x18].copy_from_slice(&(length as u32).to_le_bytes());
        entry[0x18..0x1C].copy_from_slice(&0x1Cu32.to_le_bytes());
        out.extend_from_slice(&entry);
        out.extend_from_slice(&frame);
        count += 1;
    }
    let total = out.len() as u32;
    out[0..4].copy_from_slice(&size.to_le_bytes());
    out[4..8].copy_from_slice(&total.to_le_bytes());
    out[8..12].copy_from_slice(&count.to_le_bytes());
    emu.mem.write_bytes(pointer, &out);
}

fn beacon(network: &[u8], peers: &[Peer]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(0x200);
    frame.extend_from_slice(&900_000_000u64.to_le_bytes());
    frame.extend_from_slice(&100u16.to_le_bytes());
    frame.extend_from_slice(&0x0431u16.to_le_bytes());
    frame.extend_from_slice(&[0, 8, 0, 0, 0, 0, 0, 0, 0, 0]);
    frame.extend_from_slice(&[0xDD, 7, 0x00, 0x1F, 0x32, 20, 0x0A, 0x00, 0x00]);

    let appdata = (network[0x3F] as usize).min(APPLICATION_DATA);
    let mut info = network[0x0C..0x0C + 0x1F].to_vec();
    info.extend_from_slice(&[0; 0x14]);
    info.push(appdata as u8);
    info.extend_from_slice(&network[0x40..0x40 + appdata]);
    let hash: [u8; 20] = Sha1::digest(&info).into();
    info[0x1F..0x33].copy_from_slice(&hash);
    frame.push(0xDD);
    frame.push(info.len() as u8);
    frame.extend_from_slice(&info);

    let max = (network[0x1D] as usize).min(MAX_NODES);
    let mut nodes = vec![0u8; 0x12];
    let mask = peers.iter().filter(|peer| (1..=max as u16).contains(&peer.node_id)).fold(0u16, |mask, peer| mask | 1 << (peer.node_id - 1));
    nodes[0x10..0x12].copy_from_slice(&mask.to_be_bytes());
    for index in 0..max {
        let mut entry = [0u8; 0x1E];
        if let Some(peer) = peers.iter().find(|peer| peer.node_id as usize == index + 1) {
            let node = node_bytes(peer);
            entry[0..8].copy_from_slice(&u64::from_le_bytes(node[0..8].try_into().unwrap()).to_be_bytes());
            for i in 0..10 {
                let unit = u16::from_le_bytes([node[8 + i * 2], node[9 + i * 2]]);
                entry[8 + i * 2..10 + i * 2].copy_from_slice(&unit.to_be_bytes());
            }
            entry[0x1C..0x1E].copy_from_slice(&peer.node_id.to_be_bytes());
        }
        nodes.extend_from_slice(&entry);
    }
    for (kind, part) in [(24u8, &nodes[..nodes.len().min(FIRST_TAG_DATA)]), (25, &nodes[nodes.len().min(FIRST_TAG_DATA)..])] {
        if kind == 25 && part.is_empty() {
            break;
        }
        frame.push(0xDD);
        frame.push((4 + part.len()) as u8);
        frame.extend_from_slice(&NINTENDO_OUI);
        frame.push(kind);
        frame.extend_from_slice(part);
    }
    frame
}

/// Extrai os dados de aplicação da etiqueta de informações da rede de um beacon gerado por `beacon`
fn beacon_application_data(frame: &[u8]) -> Option<Vec<u8>> {
    let mut at = 22;
    while at + 2 <= frame.len() {
        let (kind, length) = (frame[at], frame[at + 1] as usize);
        let body = frame.get(at + 2..at + 2 + length)?;
        if kind == 0xDD && length >= 0x34 && body[0..3] == NINTENDO_OUI && body[3] == 21 {
            let size = (body[0x33] as usize).min(APPLICATION_DATA);
            return body.get(0x34..0x34 + size).map(<[u8]>::to_vec);
        }
        at += 2 + length;
    }
    None
}

fn beacon_nodes(network: &[u8], first: &[u8], second: &[u8]) -> Vec<u8> {
    let mut data = first.get(4..).unwrap_or_default().to_vec();
    data.extend_from_slice(second.get(4..).unwrap_or_default());
    let max = (network[0x1D] as usize).min(MAX_NODES);
    let mut out = vec![0u8; NODE_SIZE * MAX_NODES];
    for index in 0..max {
        let Some(entry) = data.get(0x12 + index * 0x1E..0x12 + (index + 1) * 0x1E) else { break };
        let node = &mut out[index * NODE_SIZE..(index + 1) * NODE_SIZE];
        node[0..8].copy_from_slice(&u64::from_be_bytes(entry[0..8].try_into().unwrap()).to_le_bytes());
        for i in 0..10 {
            let unit = u16::from_be_bytes([entry[8 + i * 2], entry[9 + i * 2]]);
            node[8 + i * 2..10 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
        node[0x20..0x22].copy_from_slice(&u16::from_be_bytes([entry[0x1C], entry[0x1D]]).to_le_bytes());
    }
    out
}

fn mac_text(mac: &Mac) -> String {
    mac.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(":")
}

/// Executado a cada quadro para processar mensagens da sala, enviar beacons e verificar prazos
pub fn tick(emu: &mut Emu) {
    let Some(room) = emu.services.room.clone() else { return };
    for (from, body) in room.receive() {
        match postcard::from_bytes::<Wireless>(&body) {
            Ok(message) if emu.services.uds.initialized => take(emu, from, message),
            Ok(_) => {}
            Err(error) => warn!("uds: {} enviou mensagem ilegível: {error}", mac_text(&from)),
        }
    }
    if !emu.services.uds.initialized {
        return;
    }
    if !room.open() && emu.services.uds.status.status != NOT_CONNECTED {
        info!("uds: a sala fechou, encerrando a rede");
        end(emu, NOT_CONNECTED, LOST);
        return;
    }
    while emu.services.uds.atrasados.front().is_some_and(|(quando, _, _)| *quando <= emu.frames as u64) {
        if let Some((_, mac, body)) = emu.services.uds.atrasados.pop_front() {
            room.send(mac, body);
        }
    }
    let now = emu.clock.now();
    let beacon_msg = {
        let uds = &mut emu.services.uds;
        if let Some(at) = uds.next_beacon.filter(|&at| at <= now) {
            let period = crate::clock::nanos_to_ticks(BEACON_NANOS);
            uds.next_beacon = Some(at + period * ((now - at) / period + 1));
            Some(Wireless::Beacon { channel: uds.network[6], frame: beacon(&uds.network, &uds.peers) })
        } else {
            None
        }
    };
    if let Some(msg) = beacon_msg {
        send(emu, BROADCAST, &msg);
    }
    if emu.services.uds.joining.as_ref().is_some_and(|joining| joining.until <= now) {
        info!("uds: tempo limite esgotado esperando resposta do host");
        let reason = emu.services.uds.status.reason;
        end(emu, NOT_CONNECTED, reason);
    }
}

fn take(emu: &mut Emu, from: Mac, message: Wireless) {
    let status = emu.services.uds.status.status;
    match message {
        Wireless::Beacon { channel, frame } => {
            if status == HOST {
                return;
            }
            // Conectado, o console continua ouvindo os beacons do host e atualiza os dados de aplicação
            // (no 3DS real o GetApplicationData do cliente devolve os dados do beacon mais recente)
            if matches!(status, CLIENT | SPECTATOR) && emu.services.uds.host == Some(from) {
                if let Some(data) = beacon_application_data(&frame) {
                    let uds = &mut emu.services.uds;
                    if uds.network.len() == NETWORK_SIZE && (uds.network[0x3F] as usize != data.len() || uds.network[0x40..0x40 + data.len()] != data[..]) {
                        if std::env::var_os("MEDAROT_DEPURA_UDS").is_some() {
                            eprintln!("UDS dados de aplicação atualizados pelo beacon quadro {}: {:02X?}", emu.frames, &data[..data.len().min(0x20)]);
                        }
                        uds.network[0x3F] = data.len() as u8;
                        uds.network[0x40..0x40 + data.len()].copy_from_slice(&data);
                    }
                }
            }
            let beacons = &mut emu.services.uds.beacons;
            beacons.retain(|beacon| beacon.mac != from);
            if beacons.len() >= MAX_BEACONS {
                beacons.pop_front();
            }
            beacons.push_back(Beacon { mac: from, channel, frame });
        }
        Wireless::Join { network_id, spectator, passphrase, node } => {
            if status != HOST {
                return;
            }
            if network_id != emu.services.uds.network_id() || passphrase != emu.services.uds.passphrase {
                info!("uds: {} tentou conectar com rede ou senha incorretos", mac_text(&from));
                send(emu, from, &Wireless::Refused);
                return;
            }
            let node_id = {
                let uds = &emu.services.uds;
                match uds.peers.iter().find(|peer| peer.mac == from) {
                    Some(peer) => peer.node_id,
                    None if spectator => 0,
                    None => match (2..=uds.status.max as u16).find(|id| uds.peers.iter().all(|peer| peer.node_id != *id)) {
                        Some(id) => id,
                        None => {
                            info!("uds: {} tentou conectar a uma rede cheia", mac_text(&from));
                            send(emu, from, &Wireless::Refused);
                            return;
                        }
                    },
                }
            };
            let (welcome, peers) = {
                let uds = &mut emu.services.uds;
                if !uds.peers.iter().any(|peer| peer.mac == from) && node_id != 0 {
                    uds.peers.push(Peer { node_id, mac: from, node });
                    let peers = uds.peers.clone();
                    uds.status.take_peers(&peers);
                    let total = uds.status.total;
                    uds.network[0x1C] = total;
                }
                info!("uds: {} entrou como nó {node_id}", mac_text(&from));
                (
                    Wireless::Welcome { node_id, network: uds.network.clone(), peers: uds.peers.clone() },
                    uds.peers.clone(),
                )
            };
            send(emu, from, &welcome);
            tell_peers(emu, &peers);
            signal_status(emu);
        }
        Wireless::Welcome { node_id, network, peers } => {
            let uds = &mut emu.services.uds;
            let Some(joining) = uds.joining.take() else { return };
            if uds.host != Some(from) {
                uds.joining = Some(joining);
                return;
            }
            uds.network = network;
            uds.peers = peers;
            let (max, peers) = (uds.network.get(0x1D).copied().unwrap_or(0), uds.peers.clone());
            uds.status = Status {
                status: if joining.spectator { SPECTATOR } else { CLIENT },
                reason: ESTABLISHED,
                node_id,
                max,
                ..Status::default()
            };
            uds.status.take_peers(&peers);
            let tls = emu.kernel.threads[joining.thread].tls;
            CommandBuffer::new(tls).reply(&mut emu.mem, 0x001E, &[]);
            emu.kernel.signal_event(joining.event);
            emu.kernel.objects.release(joining.event);
            info!("uds: conectado como nó {node_id}");
            signal_status(emu);
        }
        Wireless::Refused => {
            if emu.services.uds.joining.is_some() && emu.services.uds.host == Some(from) {
                info!("uds: o host recusou a conexão deste console");
                end(emu, NOT_CONNECTED, ESTABLISHED);
            }
        }
        Wireless::Peers(peers) => {
            let uds = &mut emu.services.uds;
            if !matches!(status, CLIENT | SPECTATOR) || uds.host != Some(from) {
                return;
            }
            uds.peers = peers;
            let peers = uds.peers.clone();
            uds.status.take_peers(&peers);
            signal_status(emu);
        }
        Wireless::Leave => match status {
            HOST => drop_peer(emu, from),
            CLIENT | SPECTATOR | CONNECTING if emu.services.uds.host == Some(from) => {
                info!("uds: o host encerrou a rede ou desconectou este console");
                end(emu, NOT_CONNECTED, LOST);
            }
            _ => {}
        },
        Wireless::Data { network_id, channel, from: node, to, payload } => {
            let uds = &mut emu.services.uds;
            let ours = uds.peers.iter().any(|peer| peer.mac == from) || uds.host == Some(from);
            if !uds.connected() || !ours || network_id != uds.network_id() || (to != BROADCAST_NODE && to != uds.status.node_id) {
                if std::env::var_os("MEDAROT_PACOTES").is_some() {
                    eprintln!("PACOTE_DESCARTA quadro {} de={} para={} conectado={} nosso={} rede_ok={} meu_no={}", emu.frames, node, to, uds.connected(), ours, network_id == uds.network_id(), uds.status.node_id);
                }
                return;
            }
            if std::env::var_os("MEDAROT_PACOTES").is_some() {
                let atende = uds.binds.iter().filter(|b| b.channel == channel && (b.from == BROADCAST_NODE || b.from == node)).count();
                eprintln!("PACOTE_RECEBE quadro {} de={} para={} canal={} tam={} binds_que_atendem={} (binds: {:?})", emu.frames, node, to, channel, payload.len(), atende, uds.binds.iter().map(|b| (b.id, b.channel, b.from)).collect::<Vec<_>>());
            }
            let mut events = Vec::new();
            for bind in uds.binds.iter_mut().filter(|bind| bind.channel == channel && (bind.from == BROADCAST_NODE || bind.from == node)) {
                if bind.queue.len() >= 256 {
                    bind.queue.pop_front();
                }
                bind.queue.push_back((node, payload.clone()));
                events.push(bind.event);
            }
            for event in events {
                emu.kernel.signal_event(event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Link;

    fn console(link: Link) -> (Emu, CommandBuffer) {
        let mut emu = Emu::for_tests();
        emu.services.room = Some(link);
        let thread_id = emu.kernel.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        emu.kernel.current = Some(thread_id);
        let tls = emu.kernel.threads[thread_id].tls;
        let buffer = CommandBuffer::new(tls);

        let paddr = emu.mem.app.alloc_top(0x4000).unwrap();
        emu.mem.map(0x0800_0000, paddr, 0x4000, crate::memory::Perm::RW, crate::memory::State::Locked, "uds_test");

        let desc = Descriptor::static_buffer(0x1000, 0);
        emu.mem.write_bytes(tls + 0x180, &desc.to_le_bytes());
        emu.mem.write_bytes(tls + 0x184, &0x0800_3000u32.to_le_bytes());

        (emu, buffer)
    }

    fn request(emu: &mut Emu, buffer: &CommandBuffer, words: &[u32]) -> u32 {
        for (i, word) in words.iter().enumerate() {
            buffer.set(&mut emu.mem, i as u32, *word);
        }
        crate::services::handle_request(emu, "nwm::UDS", 0);
        buffer.get(&mut emu.mem, 1)
    }

    fn settle(consoles: &mut [&mut Emu]) {
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            for emu in consoles.iter_mut() {
                tick(emu);
            }
        }
    }

    fn initialize_test(emu: &mut Emu, buffer: &CommandBuffer, name: char) {
        let mut words = vec![0x001B_0302, 0x1000];
        let mut node = [0u8; 40];
        node[0..8].copy_from_slice(&0x1234_5678u64.to_le_bytes());
        node[8..10].copy_from_slice(&(name as u16).to_le_bytes());
        words.extend(node.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())));
        words.extend([0x400, 0, 0]);
        assert_eq!(request(emu, buffer, &words), 0);
    }

    #[test]
    fn dois_consoles_se_encontram_e_conversam() {
        let (first, second) = Link::pair();
        let (mut host, host_buffer) = console(first);
        let (mut client, client_buffer) = console(second);
        initialize_test(&mut host, &host_buffer, 'H');
        initialize_test(&mut client, &client_buffer, 'C');

        let mut network = vec![0u8; NETWORK_SIZE];
        network[0x10..0x14].copy_from_slice(&0xABCDu32.to_be_bytes());
        network[0x14] = 7;
        network[0x18..0x1C].copy_from_slice(&0x1122_3344u32.to_be_bytes());
        network[0x1D] = 4;
        host.mem.write_bytes(0x0800_0000, &network);
        host.mem.write_bytes(0x0800_0200, b"password");
        let passphrase = Descriptor::static_buffer(8, 0);
        assert_eq!(request(&mut host, &host_buffer, &[0x001D_0044, 8, Descriptor::static_buffer(0x108, 1), 0x0800_0000, passphrase, 0x0800_0200]), 0);
        assert_eq!(host.services.uds.status.status, HOST);

        settle(&mut [&mut host, &mut client]);
        let mut scan = vec![0x000F_0404, 0x1000];
        scan.extend([0u32; 13]);
        scan[4] = 0xFFFF_FFFF;
        scan[5] = 0xFFFF;
        scan.extend([0xABCD, 7, 0, 0, (0x1000 << 4) | 12, 0x0800_1000]);
        assert_eq!(request(&mut client, &client_buffer, &scan), 0);
        let mut reply = vec![0u8; 0x400];
        client.mem.read_bytes(0x0800_1000, &mut reply);
        assert_eq!(u32::from_le_bytes(reply[8..12].try_into().unwrap()), 1, "um beacon");
        let frame = &reply[0xC + 0x1C..];
        let info = &frame[12 + 10 + 9..];
        assert_eq!(&info[0..2], &[0xDD, 0x34]);
        assert_eq!(&info[2..6], &[0x00, 0x1F, 0x32, 21]);
        assert_eq!(&info[6..10], &0xABCDu32.to_be_bytes());
        let mut hashed = info[2..2 + 0x34].to_vec();
        hashed[0x1F..0x33].fill(0);
        let hash: [u8; 20] = Sha1::digest(&hashed).into();
        assert_eq!(&info[2 + 0x1F..2 + 0x33], &hash);

        let tag0 = &info[2 + 0x34..];
        assert_eq!(tag0[0], 0xDD);
        let tag0 = &tag0[2..2 + tag0[1] as usize];
        client.mem.write_bytes(0x0800_0400, tag0);
        let mut seen = network.clone();
        seen[0..6].copy_from_slice(&host.services.room.as_ref().unwrap().mac());
        client.mem.write_bytes(0x0800_0000, &seen);
        let words = [
            0x001F_0006,
            Descriptor::static_buffer(0x108, 1),
            0x0800_0000,
            Descriptor::static_buffer(tag0.len() as u32, 2),
            0x0800_0400,
            Descriptor::static_buffer(0, 3),
            0x0800_0600,
        ];
        assert_eq!(request(&mut client, &client_buffer, &words), 0);
        let mut nodes = [0u8; 0x80];
        client.mem.read_bytes(0x0800_3000, &mut nodes);
        assert_eq!(u64::from_le_bytes(nodes[0..8].try_into().unwrap()), 0x1234_5678);
        assert_eq!(u16::from_le_bytes([nodes[8], nodes[9]]), 'H' as u16);
        assert_eq!(u16::from_le_bytes([nodes[0x20], nodes[0x21]]), 1);

        client.mem.write_bytes(0x0800_0200, b"wrongpass");
        let wrong = [0x001E_0084, 1, 9, Descriptor::static_buffer(0x108, 1), 0x0800_0000, Descriptor::static_buffer(9, 0), 0x0800_0200];
        request(&mut client, &client_buffer, &wrong);
        settle(&mut [&mut host, &mut client]);
        assert_eq!(client.services.uds.status.status, NOT_CONNECTED);
        assert_ne!(client_buffer.get(&mut client.mem, 1), 0);

        client.mem.write_bytes(0x0800_0200, b"password");
        let connect = [0x001E_0084, 1, 8, Descriptor::static_buffer(0x108, 1), 0x0800_0000, passphrase, 0x0800_0200];
        request(&mut client, &client_buffer, &connect);
        assert_eq!(client.services.uds.status.status, CONNECTING);
        settle(&mut [&mut host, &mut client]);
        assert_eq!(client.services.uds.status.status, CLIENT);
        assert_eq!(client.services.uds.status.node_id, 2);
        assert_eq!(client_buffer.get(&mut client.mem, 1), 0, "ConnectNetwork2 teve sucesso");
        assert_eq!(host.services.uds.status.total, 2);
        let status = host.services.uds.status.words();
        assert_eq!(status[0], HOST);
        assert_eq!(status[11] >> 16, 0b11, "nós 1 e 2");

        for (emu, buffer) in [(&mut host, &host_buffer), (&mut client, &client_buffer)] {
            assert_eq!(request(emu, buffer, &[0x0012_0100, 1, 0x5F4, 1, BROADCAST_NODE as u32]), 0);
        }
        client.mem.write_bytes(0x0800_0800, b"from the client");
        assert_eq!(request(&mut client, &client_buffer, &[0x0017_0182, 0, 1, 1, 4, 15, 0, Descriptor::static_buffer(15, 0), 0x0800_0800]), 0);
        host.mem.write_bytes(0x0800_0800, b"to everyone");
        assert_eq!(request(&mut host, &host_buffer, &[0x0017_0182, 0, BROADCAST_NODE as u32, 1, 3, 11, 0, Descriptor::static_buffer(11, 0), 0x0800_0800]), 0);
        settle(&mut [&mut host, &mut client]);
        let pull = |emu: &mut Emu, buffer: &CommandBuffer| {
            assert_eq!(request(emu, buffer, &[0x0014_00C0, 1, 0x172, 0x5C8]), 0);
            let (size, from) = (buffer.get(&mut emu.mem, 2), buffer.get(&mut emu.mem, 3));
            let mut data = vec![0u8; size as usize];
            emu.mem.read_bytes(0x0800_3000, &mut data);
            (data, from)
        };
        assert_eq!(pull(&mut host, &host_buffer), (b"from the client".to_vec(), 2));
        assert_eq!(pull(&mut client, &client_buffer), (b"to everyone".to_vec(), 1));
        assert_eq!(pull(&mut client, &client_buffer).0, Vec::<u8>::new(), "nada mais na fila");

        assert_eq!(request(&mut client, &client_buffer, &[0x000A_0000]), 0);
        settle(&mut [&mut host, &mut client]);
        assert_eq!(host.services.uds.status.total, 1);
        assert_eq!(client.services.uds.status.status, NOT_CONNECTED);
    }

    #[test]
    fn sem_sala_sem_fio_desligado() {
        let mut emu = Emu::for_tests();
        let thread_id = emu.kernel.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        emu.kernel.current = Some(thread_id);
        let tls = emu.kernel.threads[thread_id].tls;
        let buffer = CommandBuffer::new(tls);

        let mut words = vec![0x001B_0302, 0x1000];
        words.extend([0u32; 10]);
        words.extend([0x400, 0, 0]);
        assert_eq!(request(&mut emu, &buffer, &words), zakuro_common::result::errors::UDS_WIRELESS_OFF.0);
    }
}
