//! o RomFS como o jogo o lê: uma imagem de nível 3 (cabeçalho, tabelas de hash e metadados, dados) lida por offset.
//! O jogo abre o RomFS pelo arquivo SelfNCCH e interpreta as tabelas sozinho, então de uma pasta extraída
//! montamos as tabelas em memória e servimos os dados direto dos arquivos do host, só leitura.
//! Formato (cabeçalho de 0x28, entradas de diretório 0x18 + nome, de arquivo 0x20 + nome, hash com 123456789):
//! INFERÊNCIA (3dbrew "RomFS"), não há referência em ref/. Também aceita uma imagem: nível 3 crua ou IVFC.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const EMPTY: u32 = 0xFFFF_FFFF;
const HEADER: u32 = 0x28;

pub enum Romfs {
    Built(Built),
    Raw { file: File, base: u64, size: u64 },
}

pub struct Built {
    meta: Vec<u8>,
    data_start: u64,
    files: Vec<HostFile>,
    total: u64,
    /// o último arquivo lido, aberto
    cache: Option<(usize, File)>,
}

struct HostFile {
    /// absoluto na imagem
    offset: u64,
    size: u64,
    path: PathBuf,
}

impl Romfs {
    pub fn open(path: &Path) -> io::Result<Romfs> {
        if path.is_dir() {
            return Ok(Romfs::Built(build(path)?));
        }
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut header = [0u8; 0x60];
        file.read_exact(&mut header[..0x60usize.min(length as usize)])?;
        let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
        let long = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
        if &header[..4] == b"IVFC" {
            // o nível 3 começa alinhado ao bloco dele depois do cabeçalho e do hash mestre
            let master = word(0x08) as u64;
            let block = 1u64 << word(0x4C).min(31);
            let base = (0x60 + master).div_ceil(block) * block;
            let size = long(0x44);
            return Ok(Romfs::Raw { file, base, size: size.min(length.saturating_sub(base)) });
        }
        if word(0) == HEADER {
            return Ok(Romfs::Raw { file, base: 0, size: length });
        }
        Err(io::Error::new(io::ErrorKind::InvalidData, "não é uma pasta, nem imagem IVFC ou de nível 3"))
    }

    pub fn size(&self) -> u64 {
        match self {
            Romfs::Built(built) => built.total,
            Romfs::Raw { size, .. } => *size,
        }
    }

    pub fn file_count(&self) -> usize {
        match self {
            Romfs::Built(built) => built.files.len(),
            Romfs::Raw { .. } => 0,
        }
    }

    /// lê da imagem a partir de offset; devolve quantos bytes (menos no fim)
    pub fn read_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        match self {
            Romfs::Raw { file, base, size } => {
                if offset >= *size {
                    return Ok(0);
                }
                let length = (out.len() as u64).min(*size - offset) as usize;
                file.seek(SeekFrom::Start(*base + offset))?;
                file.read_exact(&mut out[..length])?;
                Ok(length)
            }
            Romfs::Built(built) => built.read_at(offset, out),
        }
    }
}

impl Built {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        let end = (offset + out.len() as u64).min(self.total);
        let mut position = offset;
        while position < end {
            let at = (position - offset) as usize;
            if position < self.data_start {
                let n = (self.data_start.min(end) - position) as usize;
                let start = position as usize;
                out[at..at + n].copy_from_slice(&self.meta[start..start + n]);
                position += n as u64;
                continue;
            }
            let index = self.files.partition_point(|f| f.offset + f.size <= position);
            match self.files.get(index) {
                Some(file) if file.offset <= position => {
                    let n = (file.offset + file.size).min(end) - position;
                    let inside = position - file.offset;
                    let host = match &mut self.cache {
                        Some((cached, host)) if *cached == index => host,
                        cache => {
                            *cache = Some((index, File::open(&file.path)?));
                            &mut cache.as_mut().unwrap().1
                        }
                    };
                    host.seek(SeekFrom::Start(inside))?;
                    host.read_exact(&mut out[at..at + n as usize])?;
                    position += n;
                }
                // alinhamento entre arquivos, zeros
                next => {
                    let stop = next.map_or(end, |f| f.offset.min(end));
                    out[at..at + (stop - position) as usize].fill(0);
                    position = stop;
                }
            }
        }
        Ok((end.saturating_sub(offset)) as usize)
    }
}

struct DirNode {
    name: Vec<u16>,
    parent: usize,
    dirs: Vec<usize>,
    files: Vec<usize>,
    off: u32,
}

struct FileNode {
    name: Vec<u16>,
    parent: usize,
    size: u64,
    path: PathBuf,
    off: u32,
    data: u64,
}

pub fn hash(parent: u32, name: &[u16]) -> u32 {
    let mut h = parent ^ 123_456_789;
    for &unit in name {
        h = h.rotate_right(5) ^ unit as u32;
    }
    h
}

fn buckets(count: usize) -> u32 {
    let count = count as u32;
    if count < 3 {
        3
    } else if count < 19 {
        count | 1
    } else {
        let mut c = count;
        while [2, 3, 5, 7, 11, 13, 17].iter().any(|p| c % p == 0) {
            c += 1;
        }
        c
    }
}

fn padded(name: &[u16]) -> u32 {
    ((name.len() as u32 * 2) + 3) & !3
}

fn scan(path: &Path, me: usize, dirs: &mut Vec<DirNode>, files: &mut Vec<FileNode>) -> io::Result<()> {
    let mut entries = std::fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name: Vec<u16> = entry.file_name().to_string_lossy().encode_utf16().collect();
        let metadata = std::fs::metadata(entry.path())?;
        if metadata.is_dir() {
            let id = dirs.len();
            dirs.push(DirNode { name, parent: me, dirs: Vec::new(), files: Vec::new(), off: 0 });
            dirs[me].dirs.push(id);
            scan(&entry.path(), id, dirs, files)?;
        } else if metadata.is_file() {
            let id = files.len();
            files.push(FileNode { name, parent: me, size: metadata.len(), path: entry.path(), off: 0, data: 0 });
            dirs[me].files.push(id);
        }
    }
    Ok(())
}

fn put32(out: &mut [u8], at: u32, value: u32) {
    out[at as usize..at as usize + 4].copy_from_slice(&value.to_le_bytes());
}

fn put64(out: &mut [u8], at: u32, value: u64) {
    out[at as usize..at as usize + 8].copy_from_slice(&value.to_le_bytes());
}

fn put_name(out: &mut [u8], at: u32, name: &[u16]) {
    for (i, unit) in name.iter().enumerate() {
        let at = at as usize + i * 2;
        out[at..at + 2].copy_from_slice(&unit.to_le_bytes());
    }
}

fn build(root: &Path) -> io::Result<Built> {
    let mut dirs = vec![DirNode { name: Vec::new(), parent: 0, dirs: Vec::new(), files: Vec::new(), off: 0 }];
    let mut files = Vec::new();
    scan(root, 0, &mut dirs, &mut files)?;

    let mut dir_meta = 0u32;
    for dir in &mut dirs {
        dir.off = dir_meta;
        dir_meta += 0x18 + padded(&dir.name);
    }
    let mut file_meta = 0u32;
    let mut data = 0u64;
    for file in &mut files {
        file.off = file_meta;
        file_meta += 0x20 + padded(&file.name);
        data = (data + 15) & !15;
        file.data = data;
        data += file.size;
    }

    let dir_buckets = buckets(dirs.len());
    let file_buckets = buckets(files.len());
    let dir_hash_at = HEADER;
    let dir_meta_at = dir_hash_at + dir_buckets * 4;
    let file_hash_at = dir_meta_at + dir_meta;
    let file_meta_at = file_hash_at + file_buckets * 4;
    let data_start = ((file_meta_at + file_meta) as u64 + 15) & !15;
    let mut meta = vec![0u8; data_start as usize];

    for (at, value) in [
        (0x00, HEADER),
        (0x04, dir_hash_at),
        (0x08, dir_buckets * 4),
        (0x0C, dir_meta_at),
        (0x10, dir_meta),
        (0x14, file_hash_at),
        (0x18, file_buckets * 4),
        (0x1C, file_meta_at),
        (0x20, file_meta),
        (0x24, data_start as u32),
    ] {
        put32(&mut meta, at, value);
    }

    // tabelas de hash, cada entrada nova vai para a cabeça do balde
    let mut dir_table = vec![EMPTY; dir_buckets as usize];
    let mut dir_next = vec![EMPTY; dirs.len()];
    for (i, dir) in dirs.iter().enumerate() {
        let bucket = (hash(dirs[dir.parent].off, &dir.name) % dir_buckets) as usize;
        dir_next[i] = dir_table[bucket];
        dir_table[bucket] = dir.off;
    }
    let mut file_table = vec![EMPTY; file_buckets as usize];
    let mut file_next = vec![EMPTY; files.len()];
    for (i, file) in files.iter().enumerate() {
        let bucket = (hash(dirs[file.parent].off, &file.name) % file_buckets) as usize;
        file_next[i] = file_table[bucket];
        file_table[bucket] = file.off;
    }
    for (i, value) in dir_table.iter().enumerate() {
        put32(&mut meta, dir_hash_at + i as u32 * 4, *value);
    }
    for (i, value) in file_table.iter().enumerate() {
        put32(&mut meta, file_hash_at + i as u32 * 4, *value);
    }

    for (i, dir) in dirs.iter().enumerate() {
        let at = dir_meta_at + dir.off;
        let siblings = &dirs[dir.parent].dirs;
        let sibling = if i == 0 {
            EMPTY
        } else {
            siblings.iter().position(|&d| d == i).and_then(|p| siblings.get(p + 1)).map_or(EMPTY, |&d| dirs[d].off)
        };
        put32(&mut meta, at, dirs[dir.parent].off);
        put32(&mut meta, at + 4, sibling);
        put32(&mut meta, at + 8, dir.dirs.first().map_or(EMPTY, |&d| dirs[d].off));
        put32(&mut meta, at + 0xC, dir.files.first().map_or(EMPTY, |&f| files[f].off));
        put32(&mut meta, at + 0x10, dir_next[i]);
        put32(&mut meta, at + 0x14, dir.name.len() as u32 * 2);
        put_name(&mut meta, at + 0x18, &dir.name);
    }
    for (i, file) in files.iter().enumerate() {
        let at = file_meta_at + file.off;
        let siblings = &dirs[file.parent].files;
        let sibling = siblings.iter().position(|&f| f == i).and_then(|p| siblings.get(p + 1)).map_or(EMPTY, |&f| files[f].off);
        put32(&mut meta, at, dirs[file.parent].off);
        put32(&mut meta, at + 4, sibling);
        put64(&mut meta, at + 8, file.data);
        put64(&mut meta, at + 0x10, file.size);
        put32(&mut meta, at + 0x18, file_next[i]);
        put32(&mut meta, at + 0x1C, file.name.len() as u32 * 2);
        put_name(&mut meta, at + 0x20, &file.name);
    }

    let hosted: Vec<HostFile> = files.into_iter().map(|f| HostFile { offset: data_start + f.data, size: f.size, path: f.path }).collect();
    Ok(Built { meta, data_start, files: hosted, total: data_start + data, cache: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("medarot-romfs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn word(image: &[u8], at: u32) -> u32 {
        u32::from_le_bytes(image[at as usize..at as usize + 4].try_into().unwrap())
    }

    /// procura um arquivo como o jogo faz: pelo balde do hash do diretório pai mais o nome
    fn find(image: &[u8], parent: u32, name: &str) -> Option<(u64, u64)> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let (table, buckets, meta) = (word(image, 0x14), word(image, 0x18) / 4, word(image, 0x1C));
        let mut at = word(image, table + (hash(parent, &units) % buckets) * 4);
        while at != EMPTY {
            let entry = meta + at;
            let length = word(image, entry + 0x1C) as usize;
            let stored: Vec<u16> =
                image[entry as usize + 0x20..entry as usize + 0x20 + length].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            if word(image, entry) == parent && stored == units {
                let data = u64::from_le_bytes(image[entry as usize + 8..entry as usize + 16].try_into().unwrap());
                let size = u64::from_le_bytes(image[entry as usize + 16..entry as usize + 24].try_into().unwrap());
                return Some((word(image, 0x24) as u64 + data, size));
            }
            at = word(image, entry + 0x18);
        }
        None
    }

    #[test]
    fn pasta_vira_imagem_que_se_le_pelas_tabelas() {
        let dir = temp("build");
        std::fs::write(dir.join("titulo.bin"), b"medarot").unwrap();
        std::fs::create_dir_all(dir.join("som")).unwrap();
        std::fs::write(dir.join("som").join("bgm.dat"), vec![7u8; 100]).unwrap();
        std::fs::write(dir.join("vazio"), b"").unwrap();
        let mut romfs = Romfs::open(&dir).unwrap();
        assert_eq!(romfs.file_count(), 3);
        let mut image = vec![0u8; romfs.size() as usize];
        assert_eq!(romfs.read_at(0, &mut image).unwrap(), image.len());
        assert_eq!(word(&image, 0), 0x28);

        let (offset, size) = find(&image, 0, "titulo.bin").unwrap();
        assert_eq!(&image[offset as usize..(offset + size) as usize], b"medarot");
        // o subdiretório: a primeira criança da raiz
        let dir_meta = word(&image, 0x0C);
        let child = word(&image, dir_meta + 8);
        assert_ne!(child, EMPTY);
        let (offset, size) = find(&image, child, "bgm.dat").unwrap();
        assert_eq!(size, 100);
        assert!(image[offset as usize..(offset + size) as usize].iter().all(|&b| b == 7));
        assert!(find(&image, 0, "nada").is_none());

        // leitura parcial no meio de um arquivo
        let mut part = [0u8; 3];
        let (offset, _) = find(&image, 0, "titulo.bin").unwrap();
        assert_eq!(romfs.read_at(offset + 2, &mut part).unwrap(), 3);
        assert_eq!(&part, b"dar");
        // depois do fim não lê nada
        assert_eq!(romfs.read_at(romfs.size() + 10, &mut part).unwrap(), 0);
        drop(romfs);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn imagem_de_nivel_3_crua() {
        let dir = temp("raw");
        let mut image = vec![0u8; 0x40];
        image[..4].copy_from_slice(&0x28u32.to_le_bytes());
        image[0x30] = 0xAB;
        let path = dir.join("romfs.bin");
        std::fs::write(&path, &image).unwrap();
        let mut romfs = Romfs::open(&path).unwrap();
        let mut byte = [0u8; 1];
        romfs.read_at(0x30, &mut byte).unwrap();
        assert_eq!(byte[0], 0xAB);
        drop(romfs);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
