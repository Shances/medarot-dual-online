//! Arquivos compartilhados do sistema 3DS (NAND Shared System Data Archives),
//! baseado no emulador Zakuro (zakuro-core/src/services/system_archives.rs e zakuro-fs/src/romfs_build.rs).

use std::path::Path;

pub const ARCHIVE_NCCH: u32 = 0x2345_678A;

pub const MEDIA_NAND: u8 = 0;
pub const MEDIA_SDMC: u8 = 1;
pub const MEDIA_GAMECARD: u8 = 2;

pub const SHARED_DATA_ARCHIVE: u32 = 0x0004_009B;
pub const SYSTEM_DATA_ARCHIVE: u32 = 0x0004_00DB;

pub const SYSTEM_FILE_MII_DATA: u32 = 0x0001_0202;
pub const SYSTEM_FILE_BAD_WORD_LIST: u32 = 0x0001_0302;
pub const SYSTEM_FILE_REGION_MANIFEST: u32 = 0x0001_0402;
pub const SYSTEM_FILE_TLS_ROOT_CERTIFICATES: u32 = 0x0001_0602;
pub const SYSTEM_FILE_SHARED_FONT: u32 = 0x0001_4002;

/// Arquivo a ser inserido na imagem RomFS em construção
pub struct BuildFile {
    pub path: String,
    pub data: Vec<u8>,
}

const INVALID: u32 = 0xFFFF_FFFF;

struct Dir {
    name: String,
    parent: usize,
    children: Vec<usize>,
    files: Vec<usize>,
    offset: u32,
}

struct FileEntry {
    name: String,
    parent: usize,
    data_offset: u64,
    data_size: u64,
    offset: u32,
}

/// Constrói uma imagem RomFS nível 3 com diretório anônimo sob a raiz (formato dos arquivos de sistema)
pub fn romfs_build(files: &[BuildFile]) -> Vec<u8> {
    assemble(files, true)
}

fn assemble(files: &[BuildFile], nameless: bool) -> Vec<u8> {
    let root = Dir {
        name: String::new(),
        parent: 0,
        children: Vec::new(),
        files: Vec::new(),
        offset: 0,
    };
    let mut dirs = vec![root];
    if nameless {
        dirs[0].children.push(1);
        dirs.push(Dir {
            name: String::new(),
            parent: 0,
            children: Vec::new(),
            files: Vec::new(),
            offset: 0,
        });
    }
    let content_root = dirs.len() - 1;
    let mut entries: Vec<FileEntry> = Vec::new();
    let mut data = Vec::new();

    for file in files {
        let mut parent = content_root;
        let mut components: Vec<&str> = file.path.split('/').filter(|c| !c.is_empty()).collect();
        let Some(name) = components.pop() else {
            continue;
        };

        for component in components {
            let existing = dirs[parent]
                .children
                .iter()
                .copied()
                .find(|&child| dirs[child].name == component);
            parent = match existing {
                Some(child) => child,
                None => {
                    dirs.push(Dir {
                        name: component.to_owned(),
                        parent,
                        children: Vec::new(),
                        files: Vec::new(),
                        offset: 0,
                    });
                    let child = dirs.len() - 1;
                    dirs[parent].children.push(child);
                    child
                }
            };
        }

        while data.len() % 16 != 0 {
            data.push(0);
        }
        let data_offset = data.len() as u64;
        data.extend_from_slice(&file.data);

        entries.push(FileEntry {
            name: name.to_owned(),
            parent,
            data_offset,
            data_size: file.data.len() as u64,
            offset: 0,
        });
        let index = entries.len() - 1;
        dirs[parent].files.push(index);
    }

    let mut out = metadata(&mut dirs, &mut entries);
    out.extend_from_slice(&data);
    out
}

fn metadata(dirs: &mut [Dir], entries: &mut [FileEntry]) -> Vec<u8> {
    let mut dir_meta_size = 0u32;
    for dir in dirs.iter_mut() {
        dir.offset = dir_meta_size;
        dir_meta_size += dir_entry_size(&dir.name);
    }
    let mut file_meta_size = 0u32;
    for file in entries.iter_mut() {
        file.offset = file_meta_size;
        file_meta_size += file_entry_size(&file.name);
    }

    let mut next_dir = vec![INVALID; dirs.len()];
    let mut next_file = vec![INVALID; entries.len()];
    for dir in dirs.iter() {
        for pair in dir.children.windows(2) {
            next_dir[pair[0]] = dirs[pair[1]].offset;
        }
        for pair in dir.files.windows(2) {
            next_file[pair[0]] = entries[pair[1]].offset;
        }
    }

    let dir_buckets = bucket_count(dirs.len());
    let file_buckets = bucket_count(entries.len());
    let mut dir_hash = vec![INVALID; dir_buckets];
    let mut file_hash = vec![INVALID; file_buckets];

    let mut dir_meta = Vec::with_capacity(dir_meta_size as usize);
    for (index, dir) in dirs.iter().enumerate() {
        let parent = dirs[dir.parent].offset;
        let next_sibling = next_dir[index];
        let first_child = dir.children.first().map_or(INVALID, |&c| dirs[c].offset);
        let first_file = dir.files.first().map_or(INVALID, |&f| entries[f].offset);

        let bucket = hash(parent, &dir.name) as usize % dir_buckets;
        let next_hash = dir_hash[bucket];
        dir_hash[bucket] = dir.offset;

        dir_meta.extend_from_slice(&parent.to_le_bytes());
        dir_meta.extend_from_slice(&next_sibling.to_le_bytes());
        dir_meta.extend_from_slice(&first_child.to_le_bytes());
        dir_meta.extend_from_slice(&first_file.to_le_bytes());
        dir_meta.extend_from_slice(&next_hash.to_le_bytes());
        write_name(&mut dir_meta, &dir.name);
    }

    let mut file_meta = Vec::with_capacity(file_meta_size as usize);
    for (index, file) in entries.iter().enumerate() {
        let parent = dirs[file.parent].offset;
        let next_sibling = next_file[index];

        let bucket = hash(parent, &file.name) as usize % file_buckets;
        let next_hash = file_hash[bucket];
        file_hash[bucket] = file.offset;

        file_meta.extend_from_slice(&parent.to_le_bytes());
        file_meta.extend_from_slice(&next_sibling.to_le_bytes());
        file_meta.extend_from_slice(&file.data_offset.to_le_bytes());
        file_meta.extend_from_slice(&file.data_size.to_le_bytes());
        file_meta.extend_from_slice(&next_hash.to_le_bytes());
        write_name(&mut file_meta, &file.name);
    }

    const HEADER_SIZE: u32 = 0x28;
    let dir_hash_offset = HEADER_SIZE;
    let dir_hash_size = (dir_hash.len() * 4) as u32;
    let dir_meta_offset = dir_hash_offset + dir_hash_size;
    let file_hash_offset = dir_meta_offset + dir_meta_size;
    let file_hash_size = (file_hash.len() * 4) as u32;
    let file_meta_offset = file_hash_offset + file_hash_size;
    let file_data_offset = align_up(file_meta_offset + file_meta_size, 16);

    let mut out = Vec::with_capacity(file_data_offset as usize);
    for value in [
        HEADER_SIZE,
        dir_hash_offset,
        dir_hash_size,
        dir_meta_offset,
        dir_meta_size,
        file_hash_offset,
        file_hash_size,
        file_meta_offset,
        file_meta_size,
        file_data_offset,
    ] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for value in &dir_hash {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&dir_meta);
    for value in &file_hash {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&file_meta);
    out.resize(file_data_offset as usize, 0);
    out
}

fn dir_entry_size(name: &str) -> u32 {
    0x18 + align_up(name_bytes(name).len() as u32, 4)
}

fn file_entry_size(name: &str) -> u32 {
    0x20 + align_up(name_bytes(name).len() as u32, 4)
}

fn name_bytes(name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() * 2);
    for unit in name.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn write_name(out: &mut Vec<u8>, name: &str) {
    let bytes = name_bytes(name);
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&bytes);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn hash(parent: u32, name: &str) -> u32 {
    let mut hash = parent ^ 123_456_789;
    for unit in name.encode_utf16() {
        hash = hash.rotate_right(5);
        hash ^= unit as u32;
    }
    hash
}

fn bucket_count(entries: usize) -> usize {
    let mut count = entries.max(1) as u32;
    if count < 3 {
        count = 3;
    } else if count < 19 {
        count |= 1;
    } else {
        while count.is_multiple_of(2)
            || count.is_multiple_of(3)
            || count.is_multiple_of(5)
            || count.is_multiple_of(7)
            || count.is_multiple_of(11)
            || count.is_multiple_of(13)
            || count.is_multiple_of(17)
        {
            count += 1;
        }
    }
    count as usize
}

fn align_up(value: u32, align: u32) -> u32 {
    value.div_ceil(align) * align
}

// =========================================================================
// Geradores dos System Archives
// =========================================================================

const REGIONS: [&str; 6] = ["CN", "EU", "JP", "KR", "TW", "US"];

const COUNTRIES: [(&str, u8, &str); 6] = [
    ("CN", 160, "China"),
    ("EU", 110, "United Kingdom"),
    ("JP", 1, "Japan"),
    ("KR", 136, "Korea"),
    ("TW", 128, "Taiwan"),
    ("US", 49, "United States"),
];

const NAME_SLOTS: usize = 16;
const NAME_SIZE: usize = 0x80;

/// Constrói o archive de region manifest (países e regiões)
pub fn region_manifest() -> Vec<u8> {
    let mut files = Vec::new();

    for region in REGIONS {
        let countries: Vec<(u8, &str)> = COUNTRIES
            .iter()
            .filter(|(r, _, _)| *r == region)
            .map(|(_, id, name)| (*id, *name))
            .collect();

        files.push(BuildFile {
            path: format!("{region}/country_LZ.bin"),
            data: lz11_store(&country_list(&countries)),
        });

        for (id, name) in countries {
            files.push(BuildFile {
                path: format!("{region}/{id}_LZ.bin"),
                data: lz11_store(&division_list(id, name)),
            });
        }
    }

    romfs_build(&files)
}

/// Constrói o archive de bad word list (filtro de profanidade)
pub fn bad_word_list() -> Vec<u8> {
    let mut files = vec![BuildFile {
        path: "badwordlist_ver.txt".into(),
        data: vec![0u8; 8],
    }];
    let mut words = Vec::new();
    for unit in "\u{FEFF}qzxqzxqzxqzx\n".encode_utf16() {
        words.extend_from_slice(&unit.to_le_bytes());
    }
    for language in 0..16 {
        files.push(BuildFile {
            path: format!("{language}.txt"),
            data: words.clone(),
        });
    }
    romfs_build(&files)
}

const MII_RESOURCE_PATHS: &[&str] = &["sysdata/CFL_Res.dat", "CFL_Res.dat"];

/// Constrói o archive de dados de Mii
pub fn mii_data(data_dir: Option<&Path>) -> Vec<u8> {
    let dumped = MII_RESOURCE_PATHS
        .iter()
        .map(std::path::PathBuf::from)
        .chain(MII_RESOURCE_PATHS.iter().filter_map(|path| Some(data_dir?.join(path))))
        .find_map(|path| std::fs::read(path).ok().filter(|data| !data.is_empty()));
    let data = dumped.unwrap_or_else(|| vec![0u8; 0x1000]);
    romfs_build(&[BuildFile { path: "CFL_Res.dat".into(), data }])
}

fn country_list(countries: &[(u8, &str)]) -> Vec<u8> {
    let mut out = Vec::new();

    for _section in 0..2 {
        out.extend_from_slice(&(countries.len() as u32).to_le_bytes());
        for (index, (_id, name)) in countries.iter().enumerate() {
            out.extend_from_slice(&[0, 0, 0, countries[index].0]);
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            write_names(&mut out, name);
            write_sort(&mut out, index as u8);
            out.extend_from_slice(&[0u8; 0x20]);
        }
    }

    for (index, _) in countries.iter().enumerate() {
        write_sort(&mut out, index as u8);
    }
    write_lock_bitmap(&mut out, countries.len());
    out
}

fn division_list(country: u8, name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let divisions = 1usize;

    for section in 0..2 {
        let stored = if section == 0 {
            divisions as u32 - 1
        } else {
            divisions as u32
        };
        out.extend_from_slice(&stored.to_le_bytes());
        for division in 0..divisions {
            out.extend_from_slice(&[0, 0, division as u8, country]);
            write_names(&mut out, name);
            write_sort(&mut out, division as u8);
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
    }

    for division in 0..divisions {
        write_sort(&mut out, division as u8);
    }
    write_lock_bitmap(&mut out, divisions);
    out
}

fn write_names(out: &mut Vec<u8>, name: &str) {
    let mut encoded = Vec::with_capacity(NAME_SIZE);
    for unit in name.encode_utf16() {
        encoded.extend_from_slice(&unit.to_le_bytes());
    }
    encoded.resize(NAME_SIZE, 0);

    for _ in 0..NAME_SLOTS {
        out.extend_from_slice(&encoded);
    }
}

fn write_sort(out: &mut Vec<u8>, index: u8) {
    out.extend_from_slice(&[index; NAME_SLOTS]);
}

fn write_lock_bitmap(out: &mut Vec<u8>, entries: usize) {
    for _ in 0..(entries / 32 + 1) {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
}

fn lz11_store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 8 + 8);
    out.push(0x11);
    let size = data.len() as u32;
    out.extend_from_slice(&size.to_le_bytes()[..3]);

    for chunk in data.chunks(8) {
        out.push(0);
        out.extend_from_slice(chunk);
    }
    out
}

/// Conteúdo simulado para shared data archive da NAND
pub fn system_archive_data(high_program_id: u32, low_program_id: u32) -> Option<Vec<u8>> {
    match (high_program_id, low_program_id) {
        (SHARED_DATA_ARCHIVE, SYSTEM_FILE_REGION_MANIFEST) => Some(region_manifest()),
        (SYSTEM_DATA_ARCHIVE, SYSTEM_FILE_BAD_WORD_LIST) => Some(bad_word_list()),
        (SHARED_DATA_ARCHIVE, SYSTEM_FILE_MII_DATA) => Some(mii_data(None)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_word_list_builds_valid_romfs_image() {
        let image = bad_word_list();
        assert!(image.len() > 0x28);
        assert_eq!(u32::from_le_bytes(image[0..4].try_into().unwrap()), 0x28);
    }

    #[test]
    fn region_manifest_builds_valid_romfs_image() {
        let image = region_manifest();
        assert!(image.len() > 0x28);
        assert_eq!(u32::from_le_bytes(image[0..4].try_into().unwrap()), 0x28);
    }

    #[test]
    fn system_archive_data_routes_known_archives() {
        assert!(system_archive_data(SYSTEM_DATA_ARCHIVE, SYSTEM_FILE_BAD_WORD_LIST).is_some());
        assert!(system_archive_data(SHARED_DATA_ARCHIVE, SYSTEM_FILE_REGION_MANIFEST).is_some());
        assert!(system_archive_data(SHARED_DATA_ARCHIVE, SYSTEM_FILE_MII_DATA).is_some());
        assert!(system_archive_data(0x1234, 0x5678).is_none());
    }
}
