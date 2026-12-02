//! fs:USER e FSFile: o RomFS (arquivo 0x3 SelfNCCH, só leitura, pela imagem de romfs.rs) e o save numa pasta.
//! O fs.rs do Zakuro não foi copiado (NÃO ACHEI): ids de comando, palavras e códigos de erro são INFERÊNCIA (3dbrew),
//! conferidos só nos cabeçalhos que o oráculo mostra (ex. 0x0803 com 8 normais e 4 de tradução).

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Header};
use crate::kernel::{KObject, Session};
use crate::romfs::Romfs;
use crate::services::system_archives;

const SELF_NCCH: u32 = 0x3;
const SAVE_DATA: u32 = 0x4;
/// códigos do FS, INFERÊNCIA
const NOT_FOUND: u32 = 0xC880_4478;
const NOT_FORMATTED: u32 = 0xC8A0_4554;
const ALREADY_EXISTS: u32 = 0xC820_44BE;
const INVALID_PATH: u32 = 0xE0E0_46BE;
const BAD_HANDLE: u32 = 0xE0E0_46BF;
/// o arquivo que marca o save como formatado
const FORMATTED_MARK: &str = ".formatado";

pub enum OpenFile {
    Romfs,
    Host { file: File, path: PathBuf },
    Memory(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archive {
    SelfNcch,
    SaveData,
}

pub struct FsState {
    pub romfs: Option<Romfs>,
    pub save: PathBuf,
    pub files: HashMap<u32, OpenFile>,
    next_file: u32,
    pub archives: HashMap<u64, Archive>,
    next_archive: u64,
    pub bytes_read: u64,
}

impl FsState {
    pub fn new(save: PathBuf) -> FsState {
        FsState { romfs: None, save, files: HashMap::new(), next_file: 1, archives: HashMap::new(), next_archive: 0x1_0000_0001, bytes_read: 0 }
    }

    fn formatted(&self) -> bool {
        self.save.join(FORMATTED_MARK).is_file()
    }

    /// o caminho de um arquivo do save dentro da pasta, recusando o que sobe para fora dela
    fn save_path(&self, path: &FsPath) -> Option<PathBuf> {
        let FsPath::Text(text) = path else { return None };
        let mut out = self.save.clone();
        for component in Path::new(text.trim_start_matches('/')).components() {
            match component {
                Component::Normal(part) => out.push(part),
                Component::CurDir => {}
                _ => return None,
            }
        }
        Some(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsPath {
    Empty,
    Binary(Vec<u8>),
    Text(String),
}

/// tipo 1 vazio, 2 binário, 3 ASCII, 4 UTF-16
fn read_path(emu: &mut Emu, kind: u32, size: u32, pointer: u32) -> FsPath {
    let bytes = emu.mem.read_vec(pointer, size.min(0x300) as usize);
    match kind {
        1 => FsPath::Empty,
        3 => FsPath::Text(String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_owned()),
        4 => {
            let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
            FsPath::Text(String::from_utf16_lossy(&units))
        }
        _ => FsPath::Binary(bytes),
    }
}

fn archive_of(id: u32) -> Option<Archive> {
    match id {
        SELF_NCCH => Some(Archive::SelfNcch),
        SAVE_DATA => Some(Archive::SaveData),
        _ => None,
    }
}

/// abre um arquivo; flags bit 0 leitura, 1 escrita, 2 criar
fn open(emu: &mut Emu, archive: Archive, path: &FsPath, flags: u32) -> Result<OpenFile, u32> {
    match archive {
        Archive::SelfNcch => {
            // caminho binário de 12 bytes, a primeira palavra 0 é o RomFS
            let kind = match path {
                FsPath::Binary(bytes) if bytes.len() >= 4 => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                _ => u32::MAX,
            };
            if kind == 0 && emu.services.fs.romfs.is_some() {
                Ok(OpenFile::Romfs)
            } else {
                warn!("FS: SelfNCCH caminho {path:?} não implementado (só o RomFS)");
                Err(NOT_FOUND)
            }
        }
        Archive::SaveData => {
            if !emu.services.fs.formatted() {
                return Err(NOT_FORMATTED);
            }
            let host = emu.services.fs.save_path(path).ok_or(INVALID_PATH)?;
            if !host.is_file() && flags & 4 == 0 {
                return Err(NOT_FOUND);
            }
            let file = OpenOptions::new().read(true).write(flags & 2 != 0).create(flags & 4 != 0).open(&host).map_err(|error| {
                warn!("FS: não abri {}: {error}", host.display());
                NOT_FOUND
            })?;
            Ok(OpenFile::Host { file, path: host })
        }
    }
}

fn open_ncch(
    emu: &mut Emu,
    arch_size: u32,
    arch_ptr: u32,
    file_kind: u32,
    file_size: u32,
    file_ptr: u32,
) -> Result<OpenFile, u32> {
    if arch_size < 12 {
        warn!("FS: OpenFileDirectly NCCH archive_path inválido (tamanho {arch_size})");
        return Err(INVALID_PATH);
    }
    let low_program_id = emu.mem.read32(arch_ptr);
    let high_program_id = emu.mem.read32(arch_ptr + 4);
    let media_type = emu.mem.read8(arch_ptr + 8);

    let (access_type, kind) = if file_kind == 2 && file_size >= 12 {
        (emu.mem.read32(file_ptr), emu.mem.read32(file_ptr + 8))
    } else {
        (0, 0)
    };

    if access_type != 0 {
        warn!("FS: OpenFileDirectly NCCH access_type {access_type} não implementado");
        return Err(NOT_FOUND);
    }

    match media_type {
        system_archives::MEDIA_NAND => {
            if let Some(data) = system_archives::system_archive_data(high_program_id, low_program_id) {
                info!("FS: abriu NAND shared archive 0x{high_program_id:08X}/0x{low_program_id:08X} ({} bytes)", data.len());
                Ok(OpenFile::Memory(data))
            } else {
                warn!("FS: NAND shared archive 0x{high_program_id:08X}/0x{low_program_id:08X} não implementado");
                Err(NOT_FOUND)
            }
        }
        system_archives::MEDIA_GAMECARD => {
            if kind == 0 && emu.services.fs.romfs.is_some() {
                Ok(OpenFile::Romfs)
            } else {
                warn!("FS: NCCH gamecard kind {kind} não implementado");
                Err(NOT_FOUND)
            }
        }
        _ => {
            warn!("FS: NCCH media_type {media_type} não implementado (0x{high_program_id:08X}/0x{low_program_id:08X})");
            Err(NOT_FOUND)
        }
    }
}

/// guarda o arquivo aberto e devolve o handle da sessão FSFile
fn session(emu: &mut Emu, file: OpenFile) -> u32 {
    let id = emu.services.fs.next_file;
    emu.services.fs.next_file += 1;
    emu.services.fs.files.insert(id, file);
    let (_, handle) = emu.kernel.create_handle(KObject::Session(Session { service: "FSFile".into(), sub: id }), "FSFile");
    handle
}

fn reply_open(emu: &mut Emu, buffer: &CommandBuffer, command: u16, result: Result<OpenFile, u32>, what: &str) {
    match result {
        Ok(file) => {
            let handle = session(emu, file);
            debug!("FS: abriu {what} -> 0x{handle:X}");
            buffer.reply_with_handle(&mut emu.mem, command, handle);
        }
        Err(code) => {
            info!("FS: {what} falhou com 0x{code:08X}");
            buffer.reply_error(&mut emu.mem, command, code);
        }
    }
}

pub fn handle_user(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    let w = |emu: &mut Emu, i: u32| buffer.get(&mut emu.mem, i);
    match command {
        // Initialize, InitializeWithSdkVersion, SetPriority
        0x0801 | 0x0861 | 0x0862 => buffer.reply(&mut emu.mem, command, &[]),
        // IsSdmcDetected, IsSdmcWritable, CardSlotIsInserted, CheckAuthorityToAccessExtSaveData (ref/zakuro fs.rs:621-632): sim
        0x0817 | 0x0818 | 0x0821 | 0x083D => buffer.reply(&mut emu.mem, command, &[1]),
        // GetPriority
        0x0863 => buffer.reply(&mut emu.mem, command, &[0]),
        // OpenFile(transação, arquivo u64, tipo, tamanho, flags, atributos, caminho)
        0x0802 => {
            let handle = w(emu, 2) as u64 | (w(emu, 3) as u64) << 32;
            let (kind, size, flags, pointer) = (w(emu, 4), w(emu, 5), w(emu, 6), w(emu, 9));
            let path = read_path(emu, kind, size, pointer);
            let result = match emu.services.fs.archives.get(&handle).copied() {
                Some(archive) => open(emu, archive, &path, flags),
                None => Err(BAD_HANDLE),
            };
            reply_open(emu, buffer, command, result, &format!("OpenFile {path:?}"));
        }
        // OpenFileDirectly(transação, id, tipo e tamanho do caminho do arquivo, tipo e tamanho do arquivo, flags, atributos, caminhos)
        0x0803 => {
            let (id, _arch_kind, arch_size, file_kind, file_size, flags, arch_ptr, pointer) = (
                w(emu, 2), w(emu, 3), w(emu, 4), w(emu, 5), w(emu, 6), w(emu, 7), w(emu, 10), w(emu, 12),
            );
            let path = read_path(emu, file_kind, file_size, pointer);
            let result = if id == system_archives::ARCHIVE_NCCH {
                open_ncch(emu, arch_size, arch_ptr, file_kind, file_size, pointer)
            } else {
                match archive_of(id) {
                    Some(archive) => open(emu, archive, &path, flags),
                    None => {
                        warn!("FS: arquivo 0x{id:X} não implementado");
                        Err(NOT_FOUND)
                    }
                }
            };
            reply_open(emu, buffer, command, result, &format!("OpenFileDirectly 0x{id:X} {path:?}"));
        }
        // DeleteFile(transação, arquivo u64, tipo, tamanho, caminho)
        0x0804 => {
            let handle = w(emu, 2) as u64 | (w(emu, 3) as u64) << 32;
            let (kind, size, pointer) = (w(emu, 4), w(emu, 5), w(emu, 7));
            let path = read_path(emu, kind, size, pointer);
            let code = match emu.services.fs.archives.get(&handle) {
                Some(Archive::SaveData) => match emu.services.fs.save_path(&path) {
                    Some(host) if host.is_file() => match std::fs::remove_file(&host) {
                        Ok(()) => {
                            info!("FS: apagou {}", host.display());
                            0
                        }
                        Err(error) => {
                            warn!("FS: não apaguei {}: {error}", host.display());
                            NOT_FOUND
                        }
                    },
                    Some(_) => NOT_FOUND,
                    None => INVALID_PATH,
                },
                _ => BAD_HANDLE,
            };
            if code == 0 {
                buffer.reply(&mut emu.mem, command, &[]);
            } else {
                buffer.reply_error(&mut emu.mem, command, code);
            }
        }
        // CreateFile(transação, arquivo u64, tipo, tamanho, atributos, tamanho do arquivo u64, caminho)
        0x0808 => {
            let handle = w(emu, 2) as u64 | (w(emu, 3) as u64) << 32;
            let (kind, size, length, pointer) = (w(emu, 4), w(emu, 5), w(emu, 7) as u64 | (w(emu, 8) as u64) << 32, w(emu, 10));
            let path = read_path(emu, kind, size, pointer);
            let code = match emu.services.fs.archives.get(&handle) {
                Some(Archive::SaveData) => match emu.services.fs.save_path(&path) {
                    Some(host) if host.exists() => ALREADY_EXISTS,
                    Some(host) => {
                        let made = host.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| File::create(&host)).and_then(|f| f.set_len(length));
                        match made {
                            Ok(()) => {
                                info!("FS: criou {} com 0x{length:X} bytes", host.display());
                                0
                            }
                            Err(error) => {
                                warn!("FS: não criei {}: {error}", host.display());
                                NOT_FOUND
                            }
                        }
                    }
                    None => INVALID_PATH,
                },
                _ => BAD_HANDLE,
            };
            if code == 0 {
                buffer.reply(&mut emu.mem, command, &[]);
            } else {
                buffer.reply_error(&mut emu.mem, command, code);
            }
        }
        // OpenArchive(id, tipo, tamanho, caminho) => handle u64
        0x080C => {
            let id = w(emu, 1);
            let result = match archive_of(id) {
                Some(Archive::SaveData) if !emu.services.fs.formatted() => Err(NOT_FORMATTED),
                Some(archive) => Ok(archive),
                None => {
                    warn!("FS: OpenArchive 0x{id:X} não implementado");
                    Err(NOT_FOUND)
                }
            };
            match result {
                Ok(archive) => {
                    let handle = emu.services.fs.next_archive;
                    emu.services.fs.next_archive += 1;
                    emu.services.fs.archives.insert(handle, archive);
                    info!("FS: OpenArchive 0x{id:X} -> {archive:?}");
                    buffer.reply(&mut emu.mem, command, &[handle as u32, (handle >> 32) as u32]);
                }
                Err(code) => {
                    info!("FS: OpenArchive 0x{id:X} falhou com 0x{code:08X}");
                    buffer.reply_error(&mut emu.mem, command, code);
                }
            }
        }
        // ControlArchive (o commit do save): nada a fazer, os arquivos já estão no disco
        0x080D => buffer.reply(&mut emu.mem, command, &[]),
        // CloseArchive(u64)
        0x080E => {
            let handle = w(emu, 1) as u64 | (w(emu, 2) as u64) << 32;
            emu.services.fs.archives.remove(&handle);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // FormatSaveData: cria a pasta e a marca; nada é apagado
        0x084C => {
            let save = emu.services.fs.save.clone();
            match std::fs::create_dir_all(&save).and_then(|_| File::create(save.join(FORMATTED_MARK))) {
                Ok(_) => {
                    info!("FS: save formatado em {}", save.display());
                    buffer.reply(&mut emu.mem, command, &[]);
                }
                Err(error) => {
                    error!("FS: não formatei o save em {}: {error}", save.display());
                    buffer.reply_error(&mut emu.mem, command, NOT_FOUND);
                }
            }
        }
        _ => return false,
    }
    true
}

pub fn handle_file(emu: &mut Emu, buffer: &CommandBuffer, header: Header, sub: u32) -> bool {
    let command = header.command();
    if !emu.services.fs.files.contains_key(&sub) && command != 0x0808 {
        warn!("FSFile 0x{command:04X} num arquivo que não está aberto ({sub})");
        buffer.reply_error(&mut emu.mem, command, BAD_HANDLE);
        return true;
    }
    let w = |emu: &mut Emu, i: u32| buffer.get(&mut emu.mem, i);
    match command {
        // Read(offset u64, tamanho, buffer mapeado) => lidos
        0x0802 => {
            let offset = w(emu, 1) as u64 | (w(emu, 2) as u64) << 32;
            let size = w(emu, 3).min(0x0400_0000);
            let (descriptor, pointer) = (w(emu, 4), w(emu, 5));
            let mut data = vec![0u8; size as usize];
            let read = read_file(emu, sub, offset, &mut data);
            emu.mem.write_bytes(pointer, &data[..read]);
            emu.services.fs.bytes_read += read as u64;
            trace!("FSFile Read 0x{offset:X} 0x{size:X} -> 0x{read:X}; começa com {:02X?}", &data[..read.min(16)]);
            for (i, value) in [Header::new(command, 2, 2).0, 0, read as u32, descriptor, pointer].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // Write(offset u64, tamanho, flush, buffer mapeado) => escritos
        0x0803 => {
            let offset = w(emu, 1) as u64 | (w(emu, 2) as u64) << 32;
            let size = w(emu, 3).min(0x0400_0000);
            let (descriptor, pointer) = (w(emu, 5), w(emu, 6));
            let data = emu.mem.read_vec(pointer, size as usize);
            let written = match emu.services.fs.files.get_mut(&sub) {
                Some(OpenFile::Host { file, path }) => match file.seek(SeekFrom::Start(offset)).and_then(|_| file.write_all(&data)) {
                    Ok(()) => data.len(),
                    Err(error) => {
                        warn!("FS: não escrevi em {}: {error}", path.display());
                        0
                    }
                },
                _ => {
                    warn!("FS: escrita num arquivo do RomFS");
                    0
                }
            };
            for (i, value) in [Header::new(command, 2, 2).0, 0, written as u32, descriptor, pointer].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // GetSize => u64
        0x0804 => {
            let size = match emu.services.fs.files.get(&sub) {
                Some(OpenFile::Host { file, .. }) => file.metadata().map_or(0, |m| m.len()),
                Some(OpenFile::Memory(data)) => data.len() as u64,
                _ => emu.services.fs.romfs.as_ref().map_or(0, |r| r.size()),
            };
            buffer.reply(&mut emu.mem, command, &[size as u32, (size >> 32) as u32]);
        }
        // SetSize(u64)
        0x0805 => {
            let size = w(emu, 1) as u64 | (w(emu, 2) as u64) << 32;
            if let Some(OpenFile::Host { file, .. }) = emu.services.fs.files.get(&sub) {
                let _ = file.set_len(size);
            }
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // Close
        0x0808 => {
            emu.services.fs.files.remove(&sub);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // Flush, SetPriority
        0x0809 | 0x080A => buffer.reply(&mut emu.mem, command, &[]),
        // GetPriority
        0x080B => buffer.reply(&mut emu.mem, command, &[0]),
        // OpenLinkFile => outro handle para o mesmo arquivo
        0x080C => {
            let copy = match emu.services.fs.files.get(&sub) {
                Some(OpenFile::Romfs) => Some(OpenFile::Romfs),
                Some(OpenFile::Host { file, path }) => file.try_clone().ok().map(|file| OpenFile::Host { file, path: path.clone() }),
                Some(OpenFile::Memory(data)) => Some(OpenFile::Memory(data.clone())),
                None => None,
            };
            match copy {
                Some(file) => {
                    let handle = session(emu, file);
                    buffer.reply_with_handle(&mut emu.mem, command, handle);
                }
                None => buffer.reply_error(&mut emu.mem, command, BAD_HANDLE),
            }
        }
        _ => return false,
    }
    true
}

fn read_file(emu: &mut Emu, sub: u32, offset: u64, out: &mut [u8]) -> usize {
    let fs = &mut emu.services.fs;
    match fs.files.get_mut(&sub) {
        Some(OpenFile::Romfs) => match fs.romfs.as_mut().map(|romfs| romfs.read_at(offset, out)) {
            Some(Ok(read)) => read,
            Some(Err(error)) => {
                warn!("FS: erro lendo o RomFS em 0x{offset:X}: {error}");
                0
            }
            None => 0,
        },
        Some(OpenFile::Memory(data)) => {
            if offset as usize >= data.len() {
                0
            } else {
                let to_copy = (data.len() - offset as usize).min(out.len());
                out[..to_copy].copy_from_slice(&data[offset as usize..offset as usize + to_copy]);
                to_copy
            }
        }
        Some(OpenFile::Host { file, path }) => {
            let mut read = 0;
            if file.seek(SeekFrom::Start(offset)).is_ok() {
                while read < out.len() {
                    match file.read(&mut out[read..]) {
                        Ok(0) => break,
                        Ok(n) => read += n,
                        Err(error) => {
                            warn!("FS: erro lendo {}: {error}", path.display());
                            break;
                        }
                    }
                }
            }
            read
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let count = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!("medarot_fs_test_{}_{}_{}", std::process::id(), count, name));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn formatacao_do_save() {
        let temp = TempDirGuard::new("format");
        let save_dir = temp.path.join("save_dir");
        let fs = FsState::new(save_dir.clone());

        // Pasta ainda não existe nem está formatada
        assert!(!fs.formatted());

        // Simula FormatSaveData (0x084C)
        std::fs::create_dir_all(&save_dir).unwrap();
        File::create(save_dir.join(FORMATTED_MARK)).unwrap();

        // Agora está formatada
        assert!(fs.formatted());
    }

    #[test]
    fn save_path_resolve_e_bloqueia_traversal() {
        let temp = TempDirGuard::new("path");
        let fs = FsState::new(temp.path.clone());

        let p1 = fs.save_path(&FsPath::Text("/slot0.dat".into()));
        assert_eq!(p1, Some(temp.path.join("slot0.dat")));

        let p2 = fs.save_path(&FsPath::Text("sub/data.bin".into()));
        assert_eq!(p2, Some(temp.path.join("sub/data.bin")));

        // Tentativa de path traversal
        assert_eq!(fs.save_path(&FsPath::Text("../escape.bin".into())), None);
        assert_eq!(fs.save_path(&FsPath::Text("/slot/../../escape.bin".into())), None);
        assert_eq!(fs.save_path(&FsPath::Empty), None);
    }

    #[test]
    fn ciclo_de_vida_do_save_criar_escrever_reabrir_ler_e_apagar() {
        let temp = TempDirGuard::new("lifecycle");
        let save_dir = temp.path.join("savedata");
        let fs = FsState::new(save_dir.clone());

        // 1. Antes de formatar: formatted() é false
        assert!(!fs.formatted());

        // Formata o save
        std::fs::create_dir_all(&save_dir).unwrap();
        File::create(save_dir.join(FORMATTED_MARK)).unwrap();
        assert!(fs.formatted());

        // 2. Criar arquivo no save (como 0x0808 CreateFile)
        let rel_path = FsPath::Text("/slot1.bin".into());
        let host_path = fs.save_path(&rel_path).expect("caminho válido");
        assert!(!host_path.exists());

        let initial_size = 0x200u64;
        let file = File::create(&host_path).expect("criar arquivo");
        file.set_len(initial_size).expect("definir tamanho inicial");
        drop(file);

        assert!(host_path.is_file());
        assert_eq!(host_path.metadata().unwrap().len(), initial_size);

        // 3. Abrir para escrita (como 0x0802 OpenFile com flags 2 = escrita)
        let mut open_write = OpenOptions::new().read(true).write(true).open(&host_path).expect("abrir escrita");
        let magic = b"MEDAROT_DUAL_SAVE_V1";
        open_write.seek(SeekFrom::Start(0x10)).expect("seek para offset 0x10");
        open_write.write_all(magic).expect("escrever dados");
        open_write.flush().expect("flush");
        drop(open_write);

        // 4. Reabrir para leitura (como 0x0802 OpenFile)
        let mut open_read = OpenOptions::new().read(true).open(&host_path).expect("reabrir leitura");
        assert_eq!(open_read.metadata().unwrap().len(), initial_size);

        let mut read_buf = vec![0u8; magic.len()];
        open_read.seek(SeekFrom::Start(0x10)).expect("seek para 0x10");
        open_read.read_exact(&mut read_buf).expect("ler de volta");
        assert_eq!(&read_buf, magic);
        drop(open_read);

        // 5. Apagar arquivo (como 0x0804 DeleteFile)
        assert!(host_path.is_file());
        std::fs::remove_file(&host_path).expect("apagar arquivo do save");
        assert!(!host_path.exists());

        // Tentativa de reabrir arquivo apagado falha
        assert!(OpenOptions::new().read(true).open(&host_path).is_err());
    }
}
