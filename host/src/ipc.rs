//! buffers de comando IPC: cabeçalho, descritores de tradução e um parser que valida o pedido inteiro
//! formato como o Zakuro lê (ref/zakuro/kernel/ipc.rs:9-83); o buffer fica no TLS + 0x80, os estáticos em TLS + 0x180

use crate::memory::Memory;

/// deslocamentos no TLS, INFERÊNCIA (3dbrew; o Zakuro os importa de zakuro_common, ref/zakuro/kernel/ipc.rs:3)
pub const COMMAND_BUFFER: u32 = 0x80;
pub const STATIC_BUFFERS: u32 = 0x180;
/// palavras que cabem no buffer de comando
pub const WORDS: usize = 64;

/// a palavra de cabeçalho: comando << 16 | normais << 6 | tradução
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header(pub u32);

impl Header {
    pub const fn new(command: u16, normal: u32, translate: u32) -> Header {
        Header(((command as u32) << 16) | ((normal & 0x3F) << 6) | (translate & 0x3F))
    }

    pub const fn command(self) -> u16 {
        (self.0 >> 16) as u16
    }

    pub const fn normal(self) -> u32 {
        (self.0 >> 6) & 0x3F
    }

    pub const fn translate(self) -> u32 {
        self.0 & 0x3F
    }
}

/// um descritor da parte de tradução
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Descriptor {
    /// count handles a seguir, close move em vez de copiar
    Handles { count: u32, close: bool },
    /// o kernel põe o id do processo na palavra seguinte
    ProcessId,
    /// buffer estático do receptor
    Static { size: u32, id: u32 },
    /// janela no espaço do remetente, perm 1 leitura, 2 escrita, 3 ambos
    Mapped { size: u32, perm: u32 },
    Unknown(u32),
}

impl Descriptor {
    pub fn parse(raw: u32) -> Descriptor {
        match raw & 0xF {
            0x0 if raw & 0x20 != 0 => Descriptor::ProcessId,
            0x0 => Descriptor::Handles { count: ((raw >> 26) & 0x3F) + 1, close: raw & 0x10 != 0 },
            0x2 => Descriptor::Static { size: (raw >> 14) & 0x3_FFFF, id: (raw >> 10) & 0xF },
            0x8 | 0xA | 0xC | 0xE => Descriptor::Mapped { size: raw >> 4, perm: (raw >> 1) & 3 },
            _ => Descriptor::Unknown(raw),
        }
    }

    pub const fn handles(count: u32) -> u32 {
        (count - 1) << 26
    }

    pub const fn move_handles(count: u32) -> u32 {
        ((count - 1) << 26) | 0x10
    }

    pub const fn static_buffer(size: u32, id: u32) -> u32 {
        (size << 14) | ((id & 0xF) << 10) | 0x2
    }

    /// perm 1 leitura, 2 escrita, 3 ambos
    pub const fn mapped(size: u32, perm: u32) -> u32 {
        (size << 4) | 0x8 | ((perm & 3) << 1)
    }
}

/// um item já lido da parte de tradução
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Translate {
    Handles { close: bool, handles: Vec<u32> },
    ProcessId(u32),
    Static { id: u32, size: u32, address: u32 },
    Mapped { perm: u32, size: u32, address: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub header: Header,
    pub normal: Vec<u32>,
    pub translate: Vec<Translate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    Empty,
    /// o cabeçalho pede mais palavras do que cabem no buffer
    TooLong { words: usize },
    /// o buffer acaba antes do que o cabeçalho diz
    Truncated { needed: usize, have: usize },
    /// um descritor que não é de nenhum tipo conhecido, na palavra index
    BadDescriptor { index: usize, raw: u32 },
    /// um descritor cujos dados passam do fim da parte de tradução
    DescriptorOverrun { index: usize },
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Empty => write!(f, "buffer vazio"),
            ParseError::TooLong { words } => write!(f, "o cabeçalho pede {words} palavras, cabem {WORDS}"),
            ParseError::Truncated { needed, have } => write!(f, "precisa de {needed} palavras, tem {have}"),
            ParseError::BadDescriptor { index, raw } => write!(f, "descritor desconhecido 0x{raw:08X} na palavra {index}"),
            ParseError::DescriptorOverrun { index } => write!(f, "o descritor da palavra {index} passa do fim"),
        }
    }
}

/// lê um pedido inteiro, checando que a parte de tradução bate com o que o cabeçalho diz
pub fn parse(words: &[u32]) -> Result<Request, ParseError> {
    let header = Header(*words.first().ok_or(ParseError::Empty)?);
    let normal = header.normal() as usize;
    let translate = header.translate() as usize;
    let needed = 1 + normal + translate;
    if needed > WORDS {
        return Err(ParseError::TooLong { words: needed });
    }
    if words.len() < needed {
        return Err(ParseError::Truncated { needed, have: words.len() });
    }
    let params = words[1..1 + normal].to_vec();
    let part = &words[1 + normal..needed];
    let mut items = Vec::new();
    let mut i = 0;
    while i < part.len() {
        let index = 1 + normal + i;
        let raw = part[i];
        match Descriptor::parse(raw) {
            Descriptor::Handles { count, close } => {
                let handles = payload(part, i, count as usize, index)?.to_vec();
                items.push(Translate::Handles { close, handles });
                i += 1 + count as usize;
            }
            Descriptor::ProcessId => {
                let pid = payload(part, i, 1, index)?[0];
                items.push(Translate::ProcessId(pid));
                i += 2;
            }
            Descriptor::Static { size, id } => {
                let address = payload(part, i, 1, index)?[0];
                items.push(Translate::Static { id, size, address });
                i += 2;
            }
            Descriptor::Mapped { size, perm } => {
                let address = payload(part, i, 1, index)?[0];
                items.push(Translate::Mapped { perm, size, address });
                i += 2;
            }
            Descriptor::Unknown(raw) => return Err(ParseError::BadDescriptor { index, raw }),
        }
    }
    Ok(Request { header, normal: params, translate: items })
}

/// as count palavras que seguem o descritor em at, ou erro se passam do fim da parte de tradução
fn payload(part: &[u32], at: usize, count: usize, index: usize) -> Result<&[u32], ParseError> {
    part.get(at + 1..at + 1 + count).ok_or(ParseError::DescriptorOverrun { index })
}

/// o buffer de comando de uma thread, lido e escrito pela memória do guest
#[derive(Debug, Clone, Copy)]
pub struct CommandBuffer {
    pub tls: u32,
    pub base: u32,
}

impl CommandBuffer {
    pub fn new(tls: u32) -> CommandBuffer {
        CommandBuffer { tls, base: tls + COMMAND_BUFFER }
    }

    pub fn get(&self, memory: &mut Memory, index: u32) -> u32 {
        memory.read32(self.base + index * 4)
    }

    pub fn set(&self, memory: &mut Memory, index: u32, value: u32) {
        memory.write32(self.base + index * 4, value);
    }

    pub fn header(&self, memory: &mut Memory) -> Header {
        Header(self.get(memory, 0))
    }

    pub fn words(&self, memory: &mut Memory) -> Vec<u32> {
        (0..WORDS as u32).map(|i| self.get(memory, i)).collect()
    }

    /// resposta padrão: mesmo comando, resultado 0 e values como parâmetros normais (ref/zakuro/kernel/ipc.rs:116-126)
    pub fn reply(&self, memory: &mut Memory, command: u16, values: &[u32]) {
        self.set(memory, 0, Header::new(command, values.len() as u32 + 1, 0).0);
        self.set(memory, 1, 0);
        for (i, &value) in values.iter().enumerate() {
            self.set(memory, i as u32 + 2, value);
        }
    }

    pub fn reply_error(&self, memory: &mut Memory, command: u16, code: u32) {
        self.set(memory, 0, Header::new(command, 1, 0).0);
        self.set(memory, 1, code);
    }

    /// resposta que move um handle para quem chamou
    pub fn reply_with_handle(&self, memory: &mut Memory, command: u16, handle: u32) {
        self.set(memory, 0, Header::new(command, 1, 2).0);
        self.set(memory, 1, 0);
        self.set(memory, 2, Descriptor::move_handles(1));
        self.set(memory, 3, handle);
    }

    /// o buffer estático id que a thread publicou: (endereço, capacidade)
    pub fn static_buffer(&self, memory: &mut Memory, id: u32) -> (u32, u32) {
        let at = self.tls + STATIC_BUFFERS + id * 8;
        let descriptor = memory.read32(at);
        let pointer = memory.read32(at + 4);
        (pointer, (descriptor >> 14) & 0x3_FFFF)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cabecalho_ida_e_volta() {
        let h = Header::new(0x0001, 2, 2);
        assert_eq!((h.command(), h.normal(), h.translate()), (1, 2, 2));
        // o cabeçalho que o GetServiceHandle do srv: manda (ref/zakuro/kernel/ipc.rs:163)
        assert_eq!(Header::new(0x0005, 4, 0).0, 0x0005_0100);
        // os do oráculo: fs:USER OpenFileDirectly (8 normais, 4 tradução) e FSFile Read (3, 2)
        assert_eq!(Header(0x0803_0204).normal(), 8);
        assert_eq!(Header(0x0803_0204).translate(), 4);
        assert_eq!(Header(0x0802_00C2).normal(), 3);
        assert_eq!(Header(0x0802_00C2).translate(), 2);
    }

    #[test]
    fn descritores() {
        assert_eq!(Descriptor::parse(Descriptor::move_handles(1)), Descriptor::Handles { count: 1, close: true });
        assert_eq!(Descriptor::parse(Descriptor::handles(6)), Descriptor::Handles { count: 6, close: false });
        assert_eq!(Descriptor::parse(0x20), Descriptor::ProcessId);
        assert_eq!(Descriptor::parse(Descriptor::static_buffer(0x20, 1)), Descriptor::Static { size: 0x20, id: 1 });
        assert_eq!(Descriptor::parse(Descriptor::mapped(0x100, 2)), Descriptor::Mapped { size: 0x100, perm: 2 });
        assert_eq!(Descriptor::parse(0x0000_000C | (0x100 << 4)), Descriptor::Mapped { size: 0x100, perm: 2 });
        assert_eq!(Descriptor::parse(0x0000_0004), Descriptor::Unknown(4));
    }

    #[test]
    fn pedido_com_handles_estatico_e_mapeado() {
        // RegisterClient do srv: (0 normais, 2 tradução: pid)
        let request = parse(&[Header::new(0x0001, 0, 2).0, 0x20, 0]).unwrap();
        assert_eq!(request.translate, vec![Translate::ProcessId(0)]);
        // FSFile Read: offset u64, tamanho, buffer mapeado para escrita
        let words = [Header::new(0x0802, 3, 2).0, 0x10, 0, 0x200, Descriptor::mapped(0x200, 2), 0x0800_0000];
        let request = parse(&words).unwrap();
        assert_eq!(request.normal, vec![0x10, 0, 0x200]);
        assert_eq!(request.translate, vec![Translate::Mapped { perm: 2, size: 0x200, address: 0x0800_0000 }]);
        // GetIPCHandles da resposta do hid: 6 handles copiados
        let words = [Header::new(0x000A, 1, 7).0, 0, Descriptor::handles(6), 1, 2, 3, 4, 5, 6];
        let request = parse(&words).unwrap();
        assert_eq!(request.translate, vec![Translate::Handles { close: false, handles: vec![1, 2, 3, 4, 5, 6] }]);
        // estático com id
        let words = [Header::new(0x000D, 2, 2).0, 0x300, 0x100, Descriptor::static_buffer(0x100, 0), 0x0010_0000];
        assert_eq!(parse(&words).unwrap().translate, vec![Translate::Static { id: 0, size: 0x100, address: 0x0010_0000 }]);
    }

    #[test]
    fn pedidos_malformados() {
        assert_eq!(parse(&[]), Err(ParseError::Empty));
        assert_eq!(parse(&[Header::new(1, 2, 0).0, 0]), Err(ParseError::Truncated { needed: 3, have: 2 }));
        assert_eq!(parse(&[Header::new(1, 0x3F, 0x3F).0]), Err(ParseError::TooLong { words: 127 }));
        // diz 6 handles mas a parte de tradução só tem 3 palavras
        let words = [Header::new(1, 0, 3).0, Descriptor::handles(6), 1, 2];
        assert_eq!(parse(&words), Err(ParseError::DescriptorOverrun { index: 1 }));
        let words = [Header::new(1, 1, 2).0, 7, 0x4, 0];
        assert_eq!(parse(&words), Err(ParseError::BadDescriptor { index: 2, raw: 4 }));
    }

    #[test]
    fn buffer_de_comando_na_memoria_do_guest() {
        use crate::memory::{Perm, State, TLS_VADDR};
        let mut m = Memory::new(0x0400_0000);
        let p = m.app.alloc_top(0x1000).unwrap();
        assert!(m.map(TLS_VADDR, p, 0x1000, Perm::RW, State::Locked, "tls"));
        let buffer = CommandBuffer::new(TLS_VADDR);
        buffer.reply_with_handle(&mut m, 0x0005, 0x1234);
        assert_eq!(m.read32(TLS_VADDR + 0x80), Header::new(5, 1, 2).0);
        let request = parse(&buffer.words(&mut m)).unwrap();
        assert_eq!(request.normal, vec![0]);
        assert_eq!(request.translate, vec![Translate::Handles { close: true, handles: vec![0x1234] }]);
        m.write32(TLS_VADDR + 0x180, Descriptor::static_buffer(0x40, 0));
        m.write32(TLS_VADDR + 0x184, 0x0800_0000);
        assert_eq!(buffer.static_buffer(&mut m, 0), (0x0800_0000, 0x40));
    }
}
