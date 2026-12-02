//! memória do guest
//!
//! Escolha (documentada no LEIAME): cada memória física do 3DS é um `Vec<u8>` alocado uma vez,
//! zerado (`vec![0; n]` vira `calloc`, que para blocos grandes pede páginas zeradas ao sistema sob demanda),
//! e nunca realocado, então os ponteiros para dentro dele não mudam.
//! As duas tabelas de páginas da ABI (`read_pages`/`write_pages`, 2^20 entradas cada, ref/interface.md "Memory")
//! apontam direto para esses bytes; uma entrada nula manda o acesso para os callbacks do Host,
//! que caem aqui (`read8`..`write32`): página não mapeada (falha registrada, lê 0) ou só-leitura (escrita descartada).
//! Custo: 128 MiB + 6 MiB + 1 MiB de endereço virtual, residente só o que o jogo toca;
//! as tabelas custam 8 MiB cada e o mapa virtual->físico 4 MiB.

use std::collections::BTreeMap;

pub const PAGE_SIZE: u32 = 0x1000;
pub const PAGE_BITS: u32 = 12;
pub const PAGE_MASK: u32 = PAGE_SIZE - 1;
pub const PAGE_COUNT: usize = 1 << 20;

// endereços físicos, INFERÊNCIA (mapa de memória do 3DS no 3dbrew, não há cópia em ref/)
pub const FCRAM_PADDR: u32 = 0x2000_0000;
pub const FCRAM_SIZE: u32 = 0x0800_0000;
pub const VRAM_PADDR: u32 = 0x1800_0000;
pub const VRAM_SIZE: u32 = 0x0060_0000;
pub const DSP_PADDR: u32 = 0x1FF0_0000;
pub const DSP_SIZE: u32 = 0x0008_0000;
pub const AXI_PADDR: u32 = 0x1FF8_0000;
pub const AXI_SIZE: u32 = 0x0008_0000;

// endereços virtuais, INFERÊNCIA (3dbrew); a pilha termina onde começa a memória compartilhada (ref/zakuro/loader.rs:59-60)
pub const CODE_VADDR: u32 = 0x0010_0000;
pub const HEAP_VADDR: u32 = 0x0800_0000;
pub const SHARED_MEMORY_VADDR: u32 = 0x1000_0000;
pub const SHARED_MEMORY_END: u32 = 0x1400_0000;
pub const LINEAR_NEW_VADDR: u32 = 0x3000_0000;
pub const LINEAR_OLD_VADDR: u32 = 0x1400_0000;
pub const VRAM_VADDR: u32 = 0x1F00_0000;
pub const DSP_VADDR: u32 = 0x1FF0_0000;
pub const CONFIG_MEM_VADDR: u32 = 0x1FF8_0000;
pub const SHARED_PAGE_VADDR: u32 = 0x1FF8_1000;
pub const TLS_VADDR: u32 = 0x1FF8_2000;
pub const TLS_SIZE: u32 = 0x200;

/// a região BASE da FCRAM fica no fim, 20 MiB num old 3DS, INFERÊNCIA (3dbrew)
pub const BASE_REGION_SIZE: u32 = 0x0140_0000;

pub const fn align_up(value: u32, to: u32) -> u32 {
    (value + (to - 1)) & !(to - 1)
}

/// permissões como o QueryMemory devolve, R=1 W=2 X=4
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Perm(pub u32);

impl Perm {
    pub const NONE: Perm = Perm(0);
    pub const R: Perm = Perm(1);
    pub const RW: Perm = Perm(3);
    pub const RX: Perm = Perm(5);

    pub fn writable(self) -> bool {
        self.0 & 2 != 0
    }
}

/// MemoryState do kernel, valores do QueryMemory, INFERÊNCIA (3dbrew)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum State {
    Free = 0,
    Io = 2,
    Static = 3,
    Code = 4,
    Private = 5,
    Shared = 6,
    Continuous = 7,
    Aliased = 8,
    Locked = 11,
}

#[derive(Clone, Debug)]
pub struct Mapping {
    pub vaddr: u32,
    pub size: u32,
    pub paddr: u32,
    pub perm: Perm,
    pub state: State,
    pub name: String,
}

impl Mapping {
    fn end(&self) -> u64 {
        self.vaddr as u64 + self.size as u64
    }
}

/// faixas físicas livres de uma região, [início, fim) em ordem, alocadas por baixo ou por cima
/// como o Zakuro (ref/zakuro/loader.rs:369 allocate_top para código; kernel/svc.rs:142 allocate para o linear)
#[derive(Clone, Debug)]
pub struct Region {
    pub start: u32,
    pub end: u32,
    free: Vec<(u32, u32)>,
}

impl Region {
    pub fn new(start: u32, end: u32) -> Region {
        Region { start, end, free: vec![(start, end)] }
    }

    pub fn size(&self) -> u32 {
        self.end - self.start
    }

    pub fn used(&self) -> u32 {
        self.size() - self.free.iter().map(|&(a, b)| b - a).sum::<u32>()
    }

    /// o primeiro bloco livre de baixo para cima que caiba
    pub fn alloc_bottom(&mut self, size: u32) -> Option<u32> {
        let size = align_up(size, PAGE_SIZE);
        if size == 0 {
            return None;
        }
        let i = self.free.iter().position(|&(a, b)| b - a >= size)?;
        let (a, b) = self.free[i];
        if b - a == size {
            self.free.remove(i);
        } else {
            self.free[i].0 = a + size;
        }
        Some(a)
    }

    /// o último bloco livre, tirado do seu topo
    pub fn alloc_top(&mut self, size: u32) -> Option<u32> {
        let size = align_up(size, PAGE_SIZE);
        if size == 0 {
            return None;
        }
        let i = self.free.iter().rposition(|&(a, b)| b - a >= size)?;
        let (a, b) = self.free[i];
        if b - a == size {
            self.free.remove(i);
        } else {
            self.free[i].1 = b - size;
        }
        Some(b - size)
    }

    /// devolve [addr, addr + size), juntando com os vizinhos; fora da região é ignorado
    pub fn release(&mut self, addr: u32, size: u32) {
        let size = align_up(size, PAGE_SIZE);
        if size == 0 || addr < self.start || addr as u64 + size as u64 > self.end as u64 {
            return;
        }
        let end = addr + size;
        let i = self.free.partition_point(|&(a, _)| a < addr);
        self.free.insert(i, (addr, end));
        if i + 1 < self.free.len() && self.free[i].1 >= self.free[i + 1].0 {
            self.free[i].1 = self.free[i].1.max(self.free[i + 1].1);
            self.free.remove(i + 1);
        }
        if i > 0 && self.free[i - 1].1 >= self.free[i].0 {
            self.free[i - 1].1 = self.free[i - 1].1.max(self.free[i].1);
            self.free.remove(i);
        }
    }

    pub fn contains(&self, addr: u32) -> bool {
        (self.start..self.end).contains(&addr)
    }
}

/// o que o QueryMemory responde
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemInfo {
    pub base: u32,
    pub size: u32,
    pub perm: u32,
    pub state: u32,
}

pub struct Memory {
    fcram: Vec<u8>,
    vram: Vec<u8>,
    dsp: Vec<u8>,
    axi: Vec<u8>,
    read_pages: Vec<*mut u8>,
    write_pages: Vec<*mut u8>,
    /// físico de cada página virtual mapeada, 0 quando não mapeada (nada mapeia o físico 0)
    page_paddr: Vec<u32>,
    mappings: BTreeMap<u32, Mapping>,
    /// região APPLICATION (início da FCRAM) e BASE (fim)
    pub app: Region,
    pub base: Region,
    /// acessos a páginas sem mapeamento, os primeiros com endereço em fault_log
    pub faults: u64,
    pub protected_writes: u64,
    pub fault_log: Vec<String>,
}

/// quantas falhas vão para o log com endereço
const FAULTS_LOGGED: usize = 64;

impl Memory {
    /// app_size: bytes da região APPLICATION (64 MiB num old 3DS, INFERÊNCIA)
    pub fn new(app_size: u32) -> Memory {
        assert!(app_size <= FCRAM_SIZE - BASE_REGION_SIZE, "região de aplicação grande demais");
        Memory {
            fcram: vec![0; FCRAM_SIZE as usize],
            vram: vec![0; VRAM_SIZE as usize],
            dsp: vec![0; DSP_SIZE as usize],
            axi: vec![0; AXI_SIZE as usize],
            read_pages: vec![std::ptr::null_mut(); PAGE_COUNT],
            write_pages: vec![std::ptr::null_mut(); PAGE_COUNT],
            page_paddr: vec![0; PAGE_COUNT],
            mappings: BTreeMap::new(),
            app: Region::new(FCRAM_PADDR, FCRAM_PADDR + app_size),
            base: Region::new(FCRAM_PADDR + FCRAM_SIZE - BASE_REGION_SIZE, FCRAM_PADDR + FCRAM_SIZE),
            faults: 0,
            protected_writes: 0,
            fault_log: Vec::new(),
        }
    }

    /// as tabelas que vão no Context
    pub fn tables(&self) -> (*const *mut u8, *const *mut u8) {
        (self.read_pages.as_ptr(), self.write_pages.as_ptr())
    }

    /// ponteiro do host para len bytes físicos a partir de paddr, todos no mesmo backing
    pub fn phys_ptr(&mut self, paddr: u32, len: u32) -> Option<*mut u8> {
        let inside = |start: u32, size: u32| paddr >= start && (paddr - start) as u64 + len as u64 <= size as u64;
        let (backing, start) = if inside(FCRAM_PADDR, FCRAM_SIZE) {
            (&mut self.fcram, FCRAM_PADDR)
        } else if inside(VRAM_PADDR, VRAM_SIZE) {
            (&mut self.vram, VRAM_PADDR)
        } else if inside(DSP_PADDR, DSP_SIZE) {
            (&mut self.dsp, DSP_PADDR)
        } else if inside(AXI_PADDR, AXI_SIZE) {
            (&mut self.axi, AXI_PADDR)
        } else {
            return None;
        };
        // seguro: inside garante que o deslocamento mais len cabe no Vec
        Some(unsafe { backing.as_mut_ptr().add((paddr - start) as usize) })
    }

    /// mapeia [vaddr, vaddr + size) sobre o físico paddr, o que já estava ali sai antes
    pub fn map(&mut self, vaddr: u32, paddr: u32, size: u32, perm: Perm, state: State, name: &str) -> bool {
        let size = align_up(size, PAGE_SIZE);
        if vaddr & PAGE_MASK != 0 || paddr & PAGE_MASK != 0 || size == 0 {
            warn!("map desalinhado ou vazio: {name} v=0x{vaddr:08X} p=0x{paddr:08X} 0x{size:X}");
            return false;
        }
        if vaddr as u64 + size as u64 > 1 << 32 {
            warn!("map passa do fim do espaço: {name} v=0x{vaddr:08X} 0x{size:X}");
            return false;
        }
        let Some(host) = self.phys_ptr(paddr, size) else {
            warn!("map sem memória física por trás: {name} p=0x{paddr:08X} 0x{size:X}");
            return false;
        };
        if self.overlaps(vaddr, size) {
            warn!("map de {name} em 0x{vaddr:08X} cobre um mapeamento existente, que sai");
            self.unmap(vaddr, size);
        }
        for i in 0..size / PAGE_SIZE {
            let page = ((vaddr >> PAGE_BITS) + i) as usize;
            // seguro: phys_ptr validou o bloco inteiro
            let at = unsafe { host.add((i * PAGE_SIZE) as usize) };
            self.read_pages[page] = at;
            self.write_pages[page] = if perm.writable() { at } else { std::ptr::null_mut() };
            self.page_paddr[page] = paddr + i * PAGE_SIZE;
        }
        self.mappings.insert(vaddr, Mapping { vaddr, size, paddr, perm, state, name: name.to_owned() });
        debug!("mapeado {name}: v=0x{vaddr:08X} p=0x{paddr:08X} 0x{size:X} perm {} estado {:?}", perm.0, state);
        true
    }

    fn overlaps(&self, vaddr: u32, size: u32) -> bool {
        let end = vaddr as u64 + size as u64;
        self.mappings.values().any(|m| (m.vaddr as u64) < end && m.end() > vaddr as u64)
    }

    /// tira [vaddr, vaddr + size), partindo os mapeamentos que só cobre em parte; devolve os pedaços físicos que saíram
    pub fn unmap(&mut self, vaddr: u32, size: u32) -> Vec<(u32, u32)> {
        let size = align_up(size, PAGE_SIZE);
        let start = vaddr as u64;
        let end = start + size as u64;
        let hit: Vec<u32> = self
            .mappings
            .values()
            .filter(|m| (m.vaddr as u64) < end && m.end() > start)
            .map(|m| m.vaddr)
            .collect();
        let mut freed = Vec::new();
        for key in hit {
            let m = self.mappings.remove(&key).expect("mapeamento listado");
            let cut_start = start.max(m.vaddr as u64);
            let cut_end = end.min(m.end());
            freed.push((m.paddr + (cut_start - m.vaddr as u64) as u32, (cut_end - cut_start) as u32));
            if (m.vaddr as u64) < cut_start {
                let left = Mapping { size: (cut_start - m.vaddr as u64) as u32, ..m.clone() };
                self.mappings.insert(left.vaddr, left);
            }
            if cut_end < m.end() {
                let offset = (cut_end - m.vaddr as u64) as u32;
                let right = Mapping {
                    vaddr: cut_end as u32,
                    size: (m.end() - cut_end) as u32,
                    paddr: m.paddr + offset,
                    ..m.clone()
                };
                self.mappings.insert(right.vaddr, right);
            }
        }
        for i in 0..size / PAGE_SIZE {
            let page = ((vaddr >> PAGE_BITS) as u64 + i as u64) as usize;
            if page >= PAGE_COUNT {
                break;
            }
            self.read_pages[page] = std::ptr::null_mut();
            self.write_pages[page] = std::ptr::null_mut();
            self.page_paddr[page] = 0;
        }
        freed
    }

    pub fn mapping_at(&self, vaddr: u32) -> Option<&Mapping> {
        self.mappings.range(..=vaddr).next_back().map(|(_, m)| m).filter(|m| (vaddr as u64) < m.end())
    }

    pub fn mappings(&self) -> impl Iterator<Item = &Mapping> {
        self.mappings.values()
    }

    /// a página (de `len` bytes a partir do endereço) pode ser lida / escrita (para o código de DSP do Zakuro)
    pub fn is_readable(&self, vaddr: u32, _len: u32) -> bool {
        !self.read_pages[(vaddr >> PAGE_BITS) as usize].is_null()
    }

    pub fn is_writable(&self, vaddr: u32, _len: u32) -> bool {
        !self.write_pages[(vaddr >> PAGE_BITS) as usize].is_null()
    }

    pub fn is_mapped(&self, vaddr: u32) -> bool {
        !self.read_pages[(vaddr >> PAGE_BITS) as usize].is_null()
    }

    /// o físico por trás de um endereço virtual
    pub fn virt_to_phys(&self, vaddr: u32) -> Option<u32> {
        let paddr = self.page_paddr[(vaddr >> PAGE_BITS) as usize];
        (paddr != 0).then(|| paddr + (vaddr & PAGE_MASK))
    }

    /// o que o svcQueryMemory responde para vaddr: o mapeamento que o contém, ou o buraco livre em volta
    pub fn query(&self, vaddr: u32) -> MemInfo {
        if let Some(m) = self.mapping_at(vaddr) {
            return MemInfo { base: m.vaddr, size: m.size, perm: m.perm.0, state: m.state as u32 };
        }
        let below = self.mappings.range(..=vaddr).next_back().map_or(0, |(_, m)| m.end());
        let above = self.mappings.range(vaddr..).next().map_or(1u64 << 32, |(_, m)| m.vaddr as u64);
        let base = below & !(PAGE_MASK as u64);
        MemInfo { base: base as u32, size: (above - base).min(u32::MAX as u64) as u32 & !PAGE_MASK, perm: 0, state: State::Free as u32 }
    }

    fn fault(&mut self, write: bool, address: u32, len: u32) {
        self.faults += 1;
        if self.fault_log.len() < FAULTS_LOGGED {
            let what = if write { "escrita" } else { "leitura" };
            let line = format!("{what} de {len} byte(s) em 0x{address:08X} sem mapeamento");
            warn!("{line}");
            self.fault_log.push(line);
        }
    }

    fn protected(&mut self, address: u32, len: u32) {
        self.protected_writes += 1;
        if self.protected_writes <= 16 {
            warn!("escrita de {len} byte(s) em 0x{address:08X}, página só-leitura, descartada");
        }
    }

    #[inline]
    fn read_ptr(&self, address: u32) -> *mut u8 {
        let page = self.read_pages[(address >> PAGE_BITS) as usize];
        if page.is_null() {
            page
        } else {
            // seguro: a página tem PAGE_SIZE bytes
            unsafe { page.add((address & PAGE_MASK) as usize) }
        }
    }

    /// n bytes little endian, um a um, o caminho lento dos callbacks (atravessa páginas)
    fn read_le(&mut self, address: u32, n: u32) -> u32 {
        let mut value = 0u32;
        let mut missing = false;
        for i in 0..n {
            let at = self.read_ptr(address.wrapping_add(i));
            let byte = if at.is_null() {
                missing = true;
                0
            } else {
                // seguro: read_ptr deu um ponteiro dentro de uma página mapeada
                unsafe { *at }
            };
            value |= (byte as u32) << (8 * i);
        }
        if missing {
            self.fault(false, address, n);
        }
        value
    }

    fn write_le(&mut self, address: u32, n: u32, value: u32) {
        let mut missing = false;
        let mut readonly = false;
        for i in 0..n {
            let at = address.wrapping_add(i);
            let page = (at >> PAGE_BITS) as usize;
            let host = self.write_pages[page];
            if host.is_null() {
                if self.read_pages[page].is_null() {
                    missing = true;
                } else {
                    readonly = true;
                }
                continue;
            }
            // seguro: página gravável mapeada, deslocamento dentro dela
            unsafe { *host.add((at & PAGE_MASK) as usize) = (value >> (8 * i)) as u8 };
        }
        if missing {
            self.fault(true, address, n);
        } else if readonly {
            self.protected(address, n);
        }
    }

    pub fn read8(&mut self, address: u32) -> u8 {
        self.read_le(address, 1) as u8
    }

    pub fn read16(&mut self, address: u32) -> u16 {
        self.read_le(address, 2) as u16
    }

    pub fn read32(&mut self, address: u32) -> u32 {
        self.read_le(address, 4)
    }

    pub fn write8(&mut self, address: u32, value: u8) {
        self.write_le(address, 1, value as u32)
    }

    pub fn write16(&mut self, address: u32, value: u16) {
        self.write_le(address, 2, value as u32)
    }

    pub fn write32(&mut self, address: u32, value: u32) {
        self.write_le(address, 4, value)
    }

    /// copia de memória do guest, página a página; o que não está mapeado sai 0
    pub fn read_bytes(&mut self, address: u32, out: &mut [u8]) {
        let mut done = 0usize;
        while done < out.len() {
            let at = address.wrapping_add(done as u32);
            let offset = (at & PAGE_MASK) as usize;
            let n = (PAGE_SIZE as usize - offset).min(out.len() - done);
            let page = self.read_pages[(at >> PAGE_BITS) as usize];
            if page.is_null() {
                out[done..done + n].fill(0);
                self.fault(false, at, n as u32);
            } else {
                // seguro: n não passa do fim da página
                unsafe { std::ptr::copy_nonoverlapping(page.add(offset), out[done..].as_mut_ptr(), n) };
            }
            done += n;
        }
    }

    /// escreve na memória do guest respeitando a permissão de escrita
    pub fn write_bytes(&mut self, address: u32, data: &[u8]) {
        let mut done = 0usize;
        while done < data.len() {
            let at = address.wrapping_add(done as u32);
            let offset = (at & PAGE_MASK) as usize;
            let n = (PAGE_SIZE as usize - offset).min(data.len() - done);
            let index = (at >> PAGE_BITS) as usize;
            let page = self.write_pages[index];
            if page.is_null() {
                if self.read_pages[index].is_null() {
                    self.fault(true, at, n as u32);
                } else {
                    self.protected(at, n as u32);
                }
            } else {
                // seguro: n não passa do fim da página
                unsafe { std::ptr::copy_nonoverlapping(data[done..].as_ptr(), page.add(offset), n) };
            }
            done += n;
        }
    }

    pub fn read_vec(&mut self, address: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        self.read_bytes(address, &mut out);
        out
    }

    /// texto terminado em zero, no máximo max bytes
    pub fn read_cstring(&mut self, address: u32, max: u32) -> String {
        let mut bytes = Vec::new();
        for i in 0..max {
            let byte = self.read8(address.wrapping_add(i));
            if byte == 0 {
                break;
            }
            bytes.push(byte);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// escreve bytes físicos (o carregador e os serviços, sem passar por permissão)
    pub fn write_phys(&mut self, paddr: u32, data: &[u8]) -> bool {
        match self.phys_ptr(paddr, data.len() as u32) {
            Some(at) => {
                // seguro: phys_ptr validou o tamanho
                unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), at, data.len()) };
                true
            }
            None => {
                warn!("escrita física fora da memória: 0x{paddr:08X} 0x{:X}", data.len());
                false
            }
        }
    }

    pub fn read_phys(&mut self, paddr: u32, out: &mut [u8]) -> bool {
        match self.phys_ptr(paddr, out.len() as u32) {
            Some(at) => {
                // seguro: phys_ptr validou o tamanho
                unsafe { std::ptr::copy_nonoverlapping(at, out.as_mut_ptr(), out.len()) };
                true
            }
            None => {
                out.fill(0);
                false
            }
        }
    }

    pub fn zero_phys(&mut self, paddr: u32, size: u32) {
        if let Some(at) = self.phys_ptr(paddr, size) {
            // seguro: phys_ptr validou o tamanho
            unsafe { std::ptr::write_bytes(at, 0, size as usize) };
        }
    }

    pub fn phys_read8(&mut self, paddr: u32) -> u8 {
        let mut b = [0u8; 1];
        self.read_phys(paddr, &mut b);
        b[0]
    }

    pub fn phys_read32(&mut self, paddr: u32) -> u32 {
        let mut b = [0u8; 4];
        self.read_phys(paddr, &mut b);
        u32::from_le_bytes(b)
    }

    pub fn phys_write8(&mut self, paddr: u32, value: u8) {
        self.write_phys(paddr, &[value]);
    }

    pub fn phys_write32(&mut self, paddr: u32, value: u32) {
        self.write_phys(paddr, &value.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Memory {
        Memory::new(0x0400_0000)
    }

    #[test]
    fn leituras_e_escritas_de_8_16_32_bits() {
        let mut m = memory();
        let p = m.app.alloc_top(0x2000).unwrap();
        assert!(m.map(0x0010_0000, p, 0x2000, Perm::RW, State::Code, "teste"));
        m.write32(0x0010_0000, 0x1122_3344);
        assert_eq!(m.read8(0x0010_0000), 0x44);
        assert_eq!(m.read16(0x0010_0002), 0x1122);
        assert_eq!(m.read32(0x0010_0000), 0x1122_3344);
        m.write16(0x0010_0004, 0xBEEF);
        m.write8(0x0010_0006, 0x7F);
        assert_eq!(m.read32(0x0010_0004), 0x007F_BEEF);
        // o mesmo byte visto pelo físico e pela tabela de páginas da ABI
        assert_eq!(m.phys_read32(p), 0x1122_3344);
        let (read, _) = m.tables();
        // seguro: a página 0x100 foi mapeada acima
        let page = unsafe { *read.add(0x100) };
        assert!(!page.is_null());
        assert_eq!(unsafe { *page }, 0x44);
        assert_eq!(m.faults, 0);
    }

    #[test]
    fn acesso_que_atravessa_paginas_junta_as_duas() {
        let mut m = memory();
        let a = m.app.alloc_top(0x1000).unwrap();
        let b = m.app.alloc_top(0x1000).unwrap();
        // duas páginas virtuais vizinhas sobre físicos que não são vizinhos
        assert!(m.map(0x0800_0000, a, 0x1000, Perm::RW, State::Private, "a"));
        assert!(m.map(0x0800_1000, b, 0x1000, Perm::RW, State::Private, "b"));
        m.write32(0x0800_0FFE, 0xAABB_CCDD);
        assert_eq!(m.read32(0x0800_0FFE), 0xAABB_CCDD);
        assert_eq!(m.phys_read8(a + 0xFFF), 0xCC);
        assert_eq!(m.phys_read8(b), 0xBB);
        assert_eq!(m.read16(0x0800_0FFF), 0xBBCC);
    }

    #[test]
    fn sem_mapeamento_le_zero_e_registra_falha() {
        let mut m = memory();
        assert_eq!(m.read32(0x0600_0000), 0);
        m.write8(0x0600_0000, 1);
        assert_eq!(m.faults, 2);
        assert_eq!(m.fault_log.len(), 2);
    }

    #[test]
    fn pagina_so_leitura_descarta_escrita() {
        let mut m = memory();
        let p = m.app.alloc_top(0x1000).unwrap();
        m.write_phys(p, &[1, 2, 3, 4]);
        assert!(m.map(0x0010_0000, p, 0x1000, Perm::RX, State::Code, "texto"));
        m.write32(0x0010_0000, 0xFFFF_FFFF);
        assert_eq!(m.read32(0x0010_0000), 0x0403_0201);
        assert_eq!(m.protected_writes, 1);
        assert_eq!(m.faults, 0);
    }

    #[test]
    fn bytes_em_bloco_e_texto() {
        let mut m = memory();
        let p = m.app.alloc_top(0x3000).unwrap();
        assert!(m.map(0x0800_0000, p, 0x3000, Perm::RW, State::Private, "heap"));
        let data: Vec<u8> = (0..0x2100u32).map(|i| i as u8).collect();
        m.write_bytes(0x0800_0F00, &data);
        assert_eq!(m.read_vec(0x0800_0F00, data.len()), data);
        m.write_bytes(0x0800_0000, b"srv:\0lixo");
        assert_eq!(m.read_cstring(0x0800_0000, 12), "srv:");
    }

    #[test]
    fn unmap_parte_o_mapeamento_e_query_ve_o_buraco() {
        let mut m = memory();
        let p = m.app.alloc_top(0x4000).unwrap();
        assert!(m.map(0x0800_0000, p, 0x4000, Perm::RW, State::Private, "heap"));
        let freed = m.unmap(0x0800_1000, 0x1000);
        assert_eq!(freed, vec![(p + 0x1000, 0x1000)]);
        assert!(m.is_mapped(0x0800_0000));
        assert!(!m.is_mapped(0x0800_1000));
        assert!(m.is_mapped(0x0800_2000));
        assert_eq!(m.virt_to_phys(0x0800_2004), Some(p + 0x2004));
        let left = m.query(0x0800_0010);
        assert_eq!((left.base, left.size, left.state), (0x0800_0000, 0x1000, State::Private as u32));
        let hole = m.query(0x0800_1800);
        assert_eq!((hole.base, hole.size, hole.state), (0x0800_1000, 0x1000, State::Free as u32));
        let right = m.query(0x0800_3FFF);
        assert_eq!((right.base, right.size), (0x0800_2000, 0x2000));
    }

    #[test]
    fn regiao_aloca_por_baixo_e_por_cima_e_junta_o_que_volta() {
        let mut r = Region::new(0x2000_0000, 0x2001_0000);
        let low = r.alloc_bottom(0x1000).unwrap();
        let high = r.alloc_top(0x2000).unwrap();
        assert_eq!(low, 0x2000_0000);
        assert_eq!(high, 0x2000_E000);
        assert_eq!(r.used(), 0x3000);
        r.release(high, 0x2000);
        r.release(low, 0x1000);
        assert_eq!(r.used(), 0);
        assert_eq!(r.alloc_bottom(0x10000), Some(0x2000_0000));
        assert_eq!(r.alloc_bottom(0x1000), None);
    }

    #[test]
    fn vram_e_dsp_tem_backing_proprio() {
        let mut m = memory();
        assert!(m.map(VRAM_VADDR, VRAM_PADDR, VRAM_SIZE, Perm::RW, State::Static, "vram"));
        assert!(m.map(DSP_VADDR, DSP_PADDR, DSP_SIZE, Perm::RW, State::Static, "dsp"));
        m.write32(VRAM_VADDR + 0x10, 7);
        m.write32(DSP_VADDR + 0x10, 9);
        assert_eq!(m.virt_to_phys(VRAM_VADDR + 0x10), Some(VRAM_PADDR + 0x10));
        assert_eq!(m.phys_read32(VRAM_PADDR + 0x10), 7);
        assert_eq!(m.phys_read32(DSP_PADDR + 0x10), 9);
        assert!(m.phys_ptr(0x1000_0000, 4).is_none());
    }
}

/// o `zakuro_cpu::Bus` sobre a nossa memória: o código de vozes e do mixer do DSP (vendorado do Zakuro) lê e escreve por ele
impl zakuro_cpu::Bus for Memory {
    fn read8(&mut self, addr: u32) -> u8 {
        Memory::read8(self, addr)
    }
    fn read16(&mut self, addr: u32) -> u16 {
        Memory::read16(self, addr)
    }
    fn read32(&mut self, addr: u32) -> u32 {
        Memory::read32(self, addr)
    }
    fn write8(&mut self, addr: u32, value: u8) {
        Memory::write8(self, addr, value)
    }
    fn write16(&mut self, addr: u32, value: u16) {
        Memory::write16(self, addr, value)
    }
    fn write32(&mut self, addr: u32, value: u32) {
        Memory::write32(self, addr, value)
    }
}
