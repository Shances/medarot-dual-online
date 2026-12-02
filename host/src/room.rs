//! Módulo de gerenciamento de salas para conexão sem fio local (UDS / Download Play).
//! Uma sala atua como um servidor central TCP onde cada membro mantém uma conexão.
//! A sala distribui endereços MAC virtuais e repassa pacotes para um destino ou broadcast,
//! sem inspecionar o conteúdo transmitido.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Endereço MAC virtual de 6 bytes.
pub type Mac = [u8; 6];

/// Endereço de difusão (broadcast) para todos os membros da sala.
pub const BROADCAST: Mac = [0xFF; 6];

/// Porta padrão na qual a sala escuta conexões.
pub const DEFAULT_PORT: u16 = 24873;

/// Versão do protocolo de comunicação. Clientes e salas de versões distintas não se conectam.
pub const VERSION: u32 = 1;

/// Tamanho máximo permitido para uma mensagem enquadrada (64 KB).
pub const LARGEST: usize = 64 * 1024;

/// Tempo limite para resposta de conexão inicial.
pub const PATIENCE: Duration = Duration::from_secs(5);

/// Representação de um membro presente na sala e o jogo que está executando.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub nickname: String,
    pub mac: Mac,
    pub game: String,
}

/// Mensagens enviadas do cliente para o servidor da sala.
#[derive(Debug, Serialize, Deserialize)]
pub enum ToRoom {
    /// Saudação inicial com versão, apelido e senha opcional.
    Hello {
        version: u32,
        nickname: String,
        password: String,
    },
    /// Notificação do jogo atualmente em execução pelo membro.
    Playing(String),
    /// Pacote de dados roteado para um endereço MAC específico ou broadcast.
    Packet {
        to: Mac,
        body: Vec<u8>,
    },
    /// Pede a lista de salas abertas; o servidor responde `FromRoom::Rooms` e encerra a conexão.
    ListRooms { version: u32 },
    /// Entra numa sala pelo nome, ou a cria (`create`) com senha e limite de membros (2 a 4).
    JoinRoom {
        version: u32,
        nickname: String,
        room: String,
        password: String,
        create: bool,
        most: u8,
    },
}

/// Mensagens enviadas do servidor da sala para o cliente.
#[derive(Debug, Serialize, Deserialize)]
pub enum FromRoom {
    /// Boas-vindas confirmando entrada, entregando o MAC atribuído e nome da sala.
    Welcome {
        mac: Mac,
        name: String,
    },
    /// Recusa de entrada com motivo explicado.
    Refused(String),
    /// Lista atualizada de todos os membros presentes na sala.
    Members(Vec<Member>),
    /// Pacote de dados recebido de outro membro.
    Packet {
        from: Mac,
        body: Vec<u8>,
    },
    /// Salas abertas no servidor (resposta a `ToRoom::ListRooms`).
    Rooms(Vec<RoomInfo>),
}

/// Resumo de uma sala para a lista exibida no jogo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomInfo {
    pub name: String,
    pub members: u8,
    pub most: u8,
    /// A sala exige senha para entrar.
    pub locked: bool,
    /// Apelido do primeiro membro (o anfitrião); vazio se a sala está vazia.
    pub host: String,
}

/// Limite de salas criadas por jogadores (a sala padrão não conta).
pub const MAX_ROOMS: usize = 16;

/// Tamanho máximo do nome de uma sala.
pub const MAX_ROOM_NAME: usize = 24;

/// Serializa e escreve uma mensagem no fluxo com enquadramento de 4 bytes (u32 little-endian).
pub fn write_framed<T: Serialize>(stream: &mut impl Write, message: &T) -> std::io::Result<()> {
    let body = postcard::to_allocvec(message).map_err(std::io::Error::other)?;
    let mut framed = Vec::with_capacity(4 + body.len());
    framed.extend_from_slice(&(body.len() as u32).to_le_bytes());
    framed.extend_from_slice(&body);
    stream.write_all(&framed)
}

/// Lê uma mensagem do fluxo baseada no enquadramento de 4 bytes (u32 little-endian) e desserializa via postcard.
pub fn read_framed<T: DeserializeOwned>(stream: &mut impl Read) -> std::io::Result<T> {
    let mut length_buf = [0u8; 4];
    stream.read_exact(&mut length_buf)?;
    let length = u32::from_le_bytes(length_buf) as usize;
    if length > LARGEST {
        return Err(std::io::Error::other("mensagem excede o tamanho máximo suportado"));
    }
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body)?;
    postcard::from_bytes(&body).map_err(std::io::Error::other)
}

/// Servidor autônomo que aceita conexões TCP e mantém várias salas.
/// A sala padrão (a do `Server::start`) é permanente e atende os clientes antigos (`Hello`);
/// as demais são criadas pelos jogadores e somem quando o último membro sai.
pub struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    hub: Arc<Mutex<Hub>>,
}

/// Conjunto de salas do servidor.
struct Hub {
    rooms: Vec<Arc<Mutex<Seats>>>,
}

/// Estado interno das vagas e participantes de uma sala.
struct Seats {
    name: String,
    password: String,
    most: usize,
    /// A sala padrão nunca é removida.
    permanent: bool,
    /// Membros conectados e respectivos canais de escrita com bloqueio mútuo.
    taken: Vec<(Member, Arc<Mutex<TcpStream>>)>,
    /// Contador para geração de endereços MAC virtuais sequenciais.
    next: u32,
}

impl Seats {
    fn members(&self) -> Vec<Member> {
        self.taken.iter().map(|(member, _)| member.clone()).collect()
    }

    fn info(&self) -> RoomInfo {
        RoomInfo {
            name: self.name.clone(),
            members: self.taken.len().min(255) as u8,
            most: self.most.min(255) as u8,
            locked: !self.password.is_empty(),
            host: self.taken.first().map(|(m, _)| m.nickname.clone()).unwrap_or_default(),
        }
    }

    /// Notifica todos os membros conectados sobre a lista atual de participantes.
    fn announce(&self) {
        let members = FromRoom::Members(self.members());
        for (_, stream) in &self.taken {
            if let Ok(mut stream) = stream.lock() {
                let _ = write_framed(&mut *stream, &members);
            }
        }
    }
}

impl Hub {
    fn find(&self, name: &str) -> Option<Arc<Mutex<Seats>>> {
        self.rooms.iter().find(|r| r.lock().map(|r| r.name == name).unwrap_or(false)).cloned()
    }

    fn list(&self) -> Vec<RoomInfo> {
        self.rooms.iter().filter_map(|r| r.lock().ok().map(|r| r.info())).collect()
    }
}

/// Valida e normaliza o nome de uma sala criada por jogador.
fn valid_room_name(name: &str) -> Option<String> {
    let name = name.trim();
    let n = name.chars().count();
    (n >= 1 && n <= MAX_ROOM_NAME && !name.chars().any(|c| c.is_control())).then(|| name.to_owned())
}

/// Remove do servidor a sala que ficou vazia (exceto a padrão). Ordem de bloqueio: hub, depois sala.
fn clean_up(hub: &Mutex<Hub>, room: &Arc<Mutex<Seats>>) {
    let Ok(mut hub) = hub.lock() else { return };
    let empty = room.lock().map(|r| r.taken.is_empty() && !r.permanent).unwrap_or(false);
    if empty {
        hub.rooms.retain(|r| !Arc::ptr_eq(r, room));
    }
}

impl Server {
    /// Inicia o servidor escutando na porta especificada (use 0 para porta efêmera aleatória do SO).
    /// `name`, `password` e `most` descrevem a sala padrão.
    pub fn start(port: u16, name: &str, password: &str, most: usize) -> std::io::Result<Server> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let default_room = Arc::new(Mutex::new(Seats {
            name: name.to_owned(),
            password: password.to_owned(),
            most: most.max(2),
            permanent: true,
            taken: Vec::new(),
            next: 1,
        }));
        let hub = Arc::new(Mutex::new(Hub { rooms: vec![default_room] }));
        let (stopping, shared_hub) = (stop.clone(), hub.clone());

        std::thread::Builder::new()
            .name("servidor-sala".into())
            .spawn(move || {
                while !stopping.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, address)) => {
                            let (stopping, hub) = (stopping.clone(), shared_hub.clone());
                            let _ = std::thread::Builder::new()
                                .name("atendente-membro".into())
                                .spawn(move || seat(stream, address.to_string(), &hub, &stopping));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        Err(error) => {
                            eprintln!("[servidor] A sala parou de receber membros: {error}");
                            break;
                        }
                    }
                }
            })?;

        println!("[servidor] Sala padrão \"{}\" aberta na porta {}", name, port);
        Ok(Server { port, stop, hub })
    }

    /// Retorna a porta TCP em que o servidor está escutando.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Membros atuais da sala padrão.
    pub fn members(&self) -> Vec<Member> {
        self.hub
            .lock()
            .ok()
            .and_then(|hub| hub.rooms.first().cloned())
            .and_then(|r| r.lock().ok().map(|r| r.members()))
            .unwrap_or_default()
    }

    /// Lista as salas abertas (a padrão primeiro).
    pub fn rooms(&self) -> Vec<RoomInfo> {
        self.hub.lock().map(|hub| hub.list()).unwrap_or_default()
    }

    /// Solicita o encerramento do servidor.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(hub) = self.hub.lock() {
            for room in &hub.rooms {
                if let Ok(room) = room.lock() {
                    for (_, stream) in &room.taken {
                        if let Ok(stream) = stream.lock() {
                            let _ = stream.shutdown(Shutdown::Both);
                        }
                    }
                }
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// O que o cliente pediu na primeira mensagem.
enum Request {
    /// `Hello` dos clientes antigos: sala padrão.
    Legacy { version: u32, nickname: String, password: String },
    Join { version: u32, nickname: String, room: String, password: String, create: bool, most: u8 },
}

/// Atendimento de um cliente desde a conexão até a desconexão.
fn seat(mut stream: TcpStream, address: String, hub: &Mutex<Hub>, stop: &AtomicBool) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(PATIENCE));

    let request = match read_framed::<ToRoom>(&mut stream) {
        Ok(ToRoom::Hello { version, nickname, password }) => Request::Legacy { version, nickname, password },
        Ok(ToRoom::JoinRoom { version, nickname, room, password, create, most }) => {
            Request::Join { version, nickname, room, password, create, most }
        }
        Ok(ToRoom::ListRooms { version }) => {
            let reply = if version != VERSION {
                FromRoom::Refused("o servidor utiliza outra versão do protocolo".to_owned())
            } else {
                FromRoom::Rooms(hub.lock().map(|h| h.list()).unwrap_or_default())
            };
            let _ = write_framed(&mut stream, &reply);
            return;
        }
        _ => return,
    };

    let _ = stream.set_read_timeout(None);
    let Ok(writer) = stream.try_clone() else { return };
    let writer = Arc::new(Mutex::new(writer));

    let (version, nickname, password) = match &request {
        Request::Legacy { version, nickname, password } => (*version, nickname.clone(), password.clone()),
        Request::Join { version, nickname, password, .. } => (*version, nickname.clone(), password.clone()),
    };

    let admitted: Result<(Arc<Mutex<Seats>>, Mac, String), String> = (|| {
        if version != VERSION {
            return Err("o servidor utiliza outra versão do protocolo".to_owned());
        }
        let mut hub = hub.lock().map_err(|_| "erro interno do servidor".to_owned())?;
        let room_arc = match &request {
            Request::Legacy { .. } => hub.rooms.first().cloned().ok_or("sem sala padrão")?,
            Request::Join { room, create, most, password, .. } => match hub.find(room.trim()) {
                Some(_) if *create => return Err("já existe uma sala com este nome".to_owned()),
                Some(found) => found,
                None if *create => {
                    let name = valid_room_name(room).ok_or_else(|| {
                        format!("nome de sala inválido (1 a {MAX_ROOM_NAME} caracteres, sem controles)")
                    })?;
                    if hub.rooms.len() > MAX_ROOMS {
                        return Err("o servidor atingiu o limite de salas abertas".to_owned());
                    }
                    let created = Arc::new(Mutex::new(Seats {
                        name,
                        password: password.clone(),
                        most: (*most as usize).clamp(2, 4),
                        permanent: false,
                        taken: Vec::new(),
                        next: 1,
                    }));
                    hub.rooms.push(created.clone());
                    created
                }
                None => return Err("sala não encontrada".to_owned()),
            },
        };
        let mut room = room_arc.lock().map_err(|_| "erro interno do servidor".to_owned())?;
        let refusal = if !room.password.is_empty() && password != room.password {
            Some("a senha informada está incorreta")
        } else if room.taken.len() >= room.most {
            Some("a sala já está cheia")
        } else if room.taken.iter().any(|(member, _)| member.nickname == nickname) {
            Some("já existe um membro na sala com este apelido")
        } else {
            None
        };
        if let Some(reason) = refusal {
            let empty = room.taken.is_empty() && !room.permanent;
            drop(room);
            if empty {
                hub.rooms.retain(|r| !Arc::ptr_eq(r, &room_arc));
            }
            return Err(reason.to_owned());
        }

        // Endereço administrado localmente (bit 0x02), 0x5A ('Z'), 0x4B ('K') e sequência de 24 bits
        let number = room.next;
        room.next += 1;
        let mac: Mac = [0x02, 0x5A, 0x4B, (number >> 16) as u8, (number >> 8) as u8, number as u8];
        let name = room.name.clone();
        if write_framed(&mut stream, &FromRoom::Welcome { mac, name: name.clone() }).is_err() {
            let empty = room.taken.is_empty() && !room.permanent;
            drop(room);
            if empty {
                hub.rooms.retain(|r| !Arc::ptr_eq(r, &room_arc));
            }
            return Err("a conexão caiu durante a entrada".to_owned());
        }
        room.taken.push((Member { nickname: nickname.clone(), mac, game: String::new() }, writer));
        room.announce();
        drop(room);
        Ok((room_arc.clone(), mac, name))
    })();

    let (seats, mac, room_name) = match admitted {
        Ok(ok) => ok,
        Err(reason) => {
            let _ = write_framed(&mut stream, &FromRoom::Refused(reason));
            return;
        }
    };

    println!("[servidor] \"{}\" entrou na sala \"{}\" a partir de {}", nickname, room_name, address);

    while !stop.load(Ordering::Relaxed) {
        let Ok(message) = read_framed::<ToRoom>(&mut stream) else {
            break;
        };

        let Ok(mut room) = seats.lock() else { break };
        match message {
            ToRoom::Packet { to, body } => {
                let packet = FromRoom::Packet { from: mac, body };
                for (member, dest_stream) in &room.taken {
                    if member.mac != mac && (to == BROADCAST || member.mac == to) {
                        if let Ok(mut dest_stream) = dest_stream.lock() {
                            let _ = write_framed(&mut *dest_stream, &packet);
                        }
                    }
                }
            }
            ToRoom::Playing(game) => {
                if let Some((member, _)) = room.taken.iter_mut().find(|(m, _)| m.mac == mac) {
                    member.game = game;
                }
                room.announce();
            }
            ToRoom::Hello { .. } | ToRoom::JoinRoom { .. } | ToRoom::ListRooms { .. } => {}
        }
    }

    if let Ok(mut room) = seats.lock() {
        room.taken.retain(|(member, _)| member.mac != mac);
        room.announce();
    }
    clean_up(hub, &seats);
    println!("[servidor] \"{}\" saiu da sala \"{}\"", nickname, room_name);
}

/// Estado compartilhado entre a conexão do cliente e o manipulador Link.
struct Shared {
    mac: Mac,
    room: String,
    open: AtomicBool,
    members: Mutex<Vec<Member>>,
    /// Fila de mensagens recebidas destinadas a este cliente (remetente, bytes).
    inbox: Mutex<VecDeque<(Mac, Vec<u8>)>>,
}

/// Pergunta ao servidor quais salas estão abertas (conexão curta, sem entrar em nenhuma).
pub fn list_rooms(address: &str) -> Result<Vec<RoomInfo>, String> {
    let target = address
        .to_socket_addrs()
        .map_err(|error| format!("endereço inválido ({address}): {error}"))?
        .next()
        .ok_or_else(|| format!("endereço não resolvido: {address}"))?;
    let mut stream = TcpStream::connect_timeout(&target, PATIENCE)
        .map_err(|error| format!("não foi possível conectar a {address}: {error}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(PATIENCE));
    write_framed(&mut stream, &ToRoom::ListRooms { version: VERSION })
        .map_err(|error| format!("falha ao pedir a lista de salas: {error}"))?;
    match read_framed::<FromRoom>(&mut stream) {
        Ok(FromRoom::Rooms(rooms)) => Ok(rooms),
        Ok(FromRoom::Refused(reason)) => Err(format!("o servidor recusou: {reason}")),
        Ok(_) => Err("resposta inesperada do servidor".into()),
        Err(error) => Err(format!("o servidor não respondeu a tempo: {error}")),
    }
}

/// Conexão de um cliente com a sala.
pub struct Connection {
    stream: TcpStream,
    outbox: Sender<ToRoom>,
    shared: Arc<Shared>,
}

impl Connection {
    /// Conecta-se à sala no endereço informado (`host:porta`) usando o apelido e senha fornecidos.
    pub fn join(address: &str, nickname: &str, password: &str) -> Result<Connection, String> {
        let hello = ToRoom::Hello {
            version: VERSION,
            nickname: nickname.to_owned(),
            password: password.to_owned(),
        };
        Self::establish(address, hello)
    }

    /// Entra numa sala pelo nome, ou a cria (`create`) com senha e limite de membros (2 a 4).
    pub fn join_room(
        address: &str,
        nickname: &str,
        room: &str,
        password: &str,
        create: bool,
        most: u8,
    ) -> Result<Connection, String> {
        let join = ToRoom::JoinRoom {
            version: VERSION,
            nickname: nickname.to_owned(),
            room: room.to_owned(),
            password: password.to_owned(),
            create,
            most,
        };
        Self::establish(address, join)
    }

    fn establish(address: &str, hello: ToRoom) -> Result<Connection, String> {
        let target = address
            .to_socket_addrs()
            .map_err(|error| format!("endereço inválido ({address}): {error}"))?
            .next()
            .ok_or_else(|| format!("endereço não resolvido: {address}"))?;

        let mut stream = TcpStream::connect_timeout(&target, PATIENCE)
            .map_err(|error| format!("não foi possível conectar a {address}: {error}"))?;
        let _ = stream.set_nodelay(true);

        write_framed(&mut stream, &hello)
            .map_err(|error| format!("falha ao enviar saudação à sala: {error}"))?;

        stream
            .set_read_timeout(Some(PATIENCE))
            .map_err(|error| error.to_string())?;

        let (mac, room) = match read_framed::<FromRoom>(&mut stream) {
            Ok(FromRoom::Welcome { mac, name }) => (mac, name),
            Ok(FromRoom::Refused(reason)) => return Err(format!("a sala recusou a entrada: {reason}")),
            Ok(_) => return Err("resposta inesperada da sala".into()),
            Err(error) => return Err(format!("a sala não respondeu a tempo: {error}")),
        };

        stream.set_read_timeout(None).map_err(|error| error.to_string())?;

        let shared = Arc::new(Shared {
            mac,
            room,
            open: AtomicBool::new(true),
            members: Mutex::new(Vec::new()),
            inbox: Mutex::new(VecDeque::new()),
        });

        // Thread de envio de mensagens
        let (outbox, outgoing) = channel::<ToRoom>();
        let mut writer = stream.try_clone().map_err(|error| error.to_string())?;
        let sending = shared.clone();
        std::thread::Builder::new()
            .name("cliente-envio".into())
            .spawn(move || {
                for message in outgoing {
                    if write_framed(&mut writer, &message).is_err() {
                        sending.open.store(false, Ordering::Relaxed);
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;

        // Thread de recepção de mensagens
        let mut reader = stream.try_clone().map_err(|error| error.to_string())?;
        let receiving = shared.clone();
        std::thread::Builder::new()
            .name("cliente-recepcao".into())
            .spawn(move || {
                while let Ok(message) = read_framed::<FromRoom>(&mut reader) {
                    match message {
                        FromRoom::Members(members) => {
                            if let Ok(mut known) = receiving.members.lock() {
                                *known = members;
                            }
                        }
                        FromRoom::Packet { from, body } => {
                            if let Ok(mut inbox) = receiving.inbox.lock() {
                                if inbox.len() >= 4096 {
                                    inbox.pop_front();
                                }
                                inbox.push_back((from, body));
                            }
                        }
                        FromRoom::Welcome { .. } | FromRoom::Refused(_) | FromRoom::Rooms(_) => {}
                    }
                }
                receiving.open.store(false, Ordering::Relaxed);
            })
            .map_err(|error| error.to_string())?;

        Ok(Connection {
            stream,
            outbox,
            shared,
        })
    }

    /// Retorna o nome da sala.
    pub fn room(&self) -> &str {
        &self.shared.room
    }

    /// Retorna o MAC atribuído a este cliente.
    pub fn mac(&self) -> Mac {
        self.shared.mac
    }

    /// Indica se a conexão ainda está ativa.
    pub fn open(&self) -> bool {
        self.shared.open.load(Ordering::Relaxed)
    }

    /// Retorna a lista de membros conhecidos na sala.
    pub fn members(&self) -> Vec<Member> {
        self.shared
            .members
            .lock()
            .map(|members| members.clone())
            .unwrap_or_default()
    }

    /// Notifica a sala sobre o jogo atual em execução.
    pub fn playing(&self, game: &str) {
        let _ = self.outbox.send(ToRoom::Playing(game.to_owned()));
    }

    /// Cria um manipulador Link para enviar e receber pacotes.
    pub fn link(&self) -> Link {
        if let Ok(mut inbox) = self.shared.inbox.lock() {
            inbox.clear();
        }
        Link {
            outbox: self.outbox.clone(),
            shared: self.shared.clone(),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.open.store(false, Ordering::Relaxed);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Interface de comunicação usada pelo console/jogo para enviar e receber pacotes na sala.
#[derive(Clone)]
pub struct Link {
    outbox: Sender<ToRoom>,
    shared: Arc<Shared>,
}

impl Link {
    /// Retorna o MAC deste cliente.
    pub fn mac(&self) -> Mac {
        self.shared.mac
    }

    /// Indica se a sala ainda está acessível.
    pub fn open(&self) -> bool {
        self.shared.open.load(Ordering::Relaxed)
    }

    /// Envia um pacote de dados para um destino específico ou para broadcast.
    pub fn send(&self, to: Mac, body: Vec<u8>) {
        let _ = self.outbox.send(ToRoom::Packet { to, body });
    }

    /// Extrai todos os pacotes recebidos desde a última verificação.
    pub fn receive(&self) -> Vec<(Mac, Vec<u8>)> {
        self.shared
            .inbox
            .lock()
            .map(|mut inbox| inbox.drain(..).collect())
            .unwrap_or_default()
    }

    /// Cria um par de links virtuais sem conexão com servidor de rede, útil para testes locais na mesma instância.
    pub fn pair() -> (Link, Link) {
        let make = |mac: Mac| {
            Arc::new(Shared {
                mac,
                room: "pair".into(),
                open: AtomicBool::new(true),
                members: Mutex::new(Vec::new()),
                inbox: Mutex::new(VecDeque::new()),
            })
        };
        let (first, second) = (
            make([0x02, 0x5A, 0x4B, 0, 0, 1]),
            make([0x02, 0x5A, 0x4B, 0, 0, 2]),
        );
        let carry = |from: Arc<Shared>, to: Arc<Shared>| {
            let (outbox, outgoing) = channel::<ToRoom>();
            std::thread::spawn(move || {
                for message in outgoing {
                    if let ToRoom::Packet { to: address, body } = message {
                        if address == BROADCAST || address == to.mac {
                            if let Ok(mut inbox) = to.inbox.lock() {
                                inbox.push_back((from.mac, body));
                            }
                        }
                    }
                }
            });
            outbox
        };
        let first_link = Link {
            outbox: carry(first.clone(), second.clone()),
            shared: first.clone(),
        };
        let second_link = Link {
            outbox: carry(second.clone(), first.clone()),
            shared: second,
        };
        (first_link, second_link)
    }
}
