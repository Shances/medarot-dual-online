//! Validação de cabeçalhos NCSD/NCCH, extração de ExeFS e RomFS (IVFC) e preparo idempotente por SHA-256.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::blz::descomprimir_blz;

const UNIDADE_MEDIA: u64 = 0x200;
const MARCADOR_FIM_LISTA: u32 = 0xFFFF_FFFF;
const ARQUIVO_SHA256: &str = "sha256.txt";

/// Metadados validados do cabeçalho NCSD + NCCH (partição 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cabecalho3ds {
    pub base_ncch: u64,
    pub tamanho_ncch: u64,
    pub program_id: u64,
    pub exefs_off_unidades: u64,
    pub exefs_sz_unidades: u64,
    pub romfs_off_unidades: u64,
    pub romfs_sz_unidades: u64,
}

/// Resultado do preparo idempotente da pasta de dados do jogo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultadoPreparo {
    JaPreparado { sha256: String, program_id: u64 },
    Extraido { sha256: String, program_id: u64 },
}

fn ler_exato_em(leitor: &mut (impl Read + Seek), offset: u64, buf: &mut [u8]) -> Result<(), String> {
    leitor
        .seek(SeekFrom::Start(offset))
        .map_err(|e| format!("Falha ao posicionar leitura na imagem (0x{offset:X}): {e}"))?;
    leitor
        .read_exact(buf)
        .map_err(|e| format!("Arquivo truncado ou ilegível na posição 0x{offset:X}: {e}"))
}

fn u32_le(fatia: &[u8], pos: usize) -> Result<u32, String> {
    let bytes: [u8; 4] = fatia
        .get(pos..pos + 4)
        .ok_or_else(|| "Leitura fora dos limites do cabeçalho.".to_owned())?
        .try_into()
        .map_err(|_| "Falha ao converter inteiro de 32 bits.".to_owned())?;
    Ok(u32::from_le_bytes(bytes))
}

fn u64_le(fatia: &[u8], pos: usize) -> Result<u64, String> {
    let bytes: [u8; 8] = fatia
        .get(pos..pos + 8)
        .ok_or_else(|| "Leitura fora dos limites do cabeçalho.".to_owned())?
        .try_into()
        .map_err(|_| "Falha ao converter inteiro de 64 bits.".to_owned())?;
    Ok(u64::from_le_bytes(bytes))
}

/// Valida se a imagem possui cabeçalho NCSD, partição 0 NCCH e flag NoCrypto ativa.
pub fn validar_cabecalho(leitor: &mut (impl Read + Seek)) -> Result<Cabecalho3ds, String> {
    let tamanho_total = leitor
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("Não foi possível determinar o tamanho do arquivo: {e}"))?;

    if tamanho_total < 0x400 {
        return Err(
            "Arquivo inválido: o arquivo selecionado é pequeno demais para ser um dump de Nintendo 3DS (.3ds)."
                .to_owned(),
        );
    }

    let mut ncsd = [0u8; 0x200];
    ler_exato_em(leitor, 0, &mut ncsd)?;
    if &ncsd[0x100..0x104] != b"NCSD" {
        return Err(
            "Arquivo inválido: cabeçalho NCSD não encontrado. Escolha um dump .3ds (cartucho CCI/NCSD)."
                .to_owned(),
        );
    }

    let part0_off = u32_le(&ncsd, 0x120)? as u64;
    let part0_sz = u32_le(&ncsd, 0x124)? as u64;
    if part0_sz == 0 {
        return Err("Arquivo inválido: a partição principal do NCSD está vazia.".to_owned());
    }

    let base_ncch = part0_off
        .checked_mul(UNIDADE_MEDIA)
        .ok_or_else(|| "Cabeçalho NCSD corrompido: deslocamento da partição inválido.".to_owned())?;
    let tamanho_ncch = part0_sz
        .checked_mul(UNIDADE_MEDIA)
        .ok_or_else(|| "Cabeçalho NCSD corrompido: tamanho da partição inválido.".to_owned())?;

    if base_ncch.saturating_add(0x200) > tamanho_total {
        return Err(
            "Arquivo truncado: a partição principal NCCH está fora do tamanho do arquivo."
                .to_owned(),
        );
    }

    let mut ncch = [0u8; 0x200];
    ler_exato_em(leitor, base_ncch, &mut ncch)?;
    if &ncch[0x100..0x104] != b"NCCH" {
        return Err(
            "Arquivo inválido: cabeçalho NCCH não encontrado na partição principal.".to_owned(),
        );
    }

    // Flag NoCrypto fica em flags[7] (offset 0x18F do NCCH), bit 2 (valor 0x04).
    if (ncch[0x18F] & 0x04) == 0 {
        return Err(
            "Esta ROM está criptografada. Descriptografe o seu dump (.3ds sem criptografia / NoCrypto) antes de prepará-lo."
                .to_owned(),
        );
    }

    let program_id = u64_le(&ncch, 0x118)?;
    let exefs_off = u32_le(&ncch, 0x1A0)? as u64;
    let exefs_sz = u32_le(&ncch, 0x1A4)? as u64;
    let romfs_off = u32_le(&ncch, 0x1B0)? as u64;
    let romfs_sz = u32_le(&ncch, 0x1B4)? as u64;

    if exefs_off == 0 || exefs_sz == 0 {
        return Err("Arquivo inválido: partição NCCH não contém ExeFS.".to_owned());
    }
    if romfs_off == 0 || romfs_sz == 0 {
        return Err("Arquivo inválido: partição NCCH não contém RomFS.".to_owned());
    }

    let fim_exefs = base_ncch
        .saturating_add(exefs_off.saturating_mul(UNIDADE_MEDIA))
        .saturating_add(exefs_sz.saturating_mul(UNIDADE_MEDIA));
    let fim_romfs = base_ncch
        .saturating_add(romfs_off.saturating_mul(UNIDADE_MEDIA))
        .saturating_add(romfs_sz.saturating_mul(UNIDADE_MEDIA));

    if fim_exefs > tamanho_total || fim_romfs > tamanho_total {
        return Err(
            "Arquivo truncado: as regiões ExeFS ou RomFS ultrapassam o tamanho do arquivo."
                .to_owned(),
        );
    }

    Ok(Cabecalho3ds {
        base_ncch,
        tamanho_ncch,
        program_id,
        exefs_off_unidades: exefs_off,
        exefs_sz_unidades: exefs_sz,
        romfs_off_unidades: romfs_off,
        romfs_sz_unidades: romfs_sz,
    })
}

/// Calcula o SHA-256 em hexadecimal minúsculo lendo o arquivo em blocos.
pub fn calcular_sha256_arquivo(
    caminho: &Path,
    mut ao_progredir: impl FnMut(u64, u64),
) -> Result<String, String> {
    let mut arq = File::open(caminho)
        .map_err(|e| format!("Não foi possível abrir '{}': {e}", caminho.display()))?;
    let total = arq
        .metadata()
        .map(|m| m.len())
        .unwrap_or(0);

    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut lidos = 0u64;

    loop {
        let n = arq
            .read(&mut buf)
            .map_err(|e| format!("Erro de leitura ao calcular SHA-256: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        lidos += n as u64;
        ao_progredir(lidos, total);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn validar_nome_entrada(nome: &str) -> Result<(), String> {
    if nome.is_empty()
        || nome == "."
        || nome == ".."
        || nome.contains('/')
        || nome.contains('\\')
        || nome.contains('\0')
    {
        return Err(format!(
            "Nome de entrada inválido ou inseguro encontrado na imagem: '{nome}'."
        ));
    }
    Ok(())
}

fn decodificar_utf16le(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() % 2 != 0 {
        return Err("Nome UTF-16LE com número ímpar de bytes no RomFS.".to_owned());
    }
    let unidades: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|par| u16::from_le_bytes([par[0], par[1]]))
        .collect();
    String::from_utf16(&unidades)
        .map_err(|_| "Nome de arquivo UTF-16LE inválido no RomFS.".to_owned())
}

fn copiar_trecho_para_arquivo(
    origem: &mut (impl Read + Seek),
    offset: u64,
    tamanho: u64,
    destino: &Path,
    buf: &mut [u8],
) -> Result<(), String> {
    origem
        .seek(SeekFrom::Start(offset))
        .map_err(|e| format!("Falha ao buscar dados em 0x{offset:X}: {e}"))?;
    let mut saida = File::create(destino).map_err(|e| {
        format!(
            "Não foi possível criar o arquivo '{}': {e}",
            destino.display()
        )
    })?;

    let mut restante = tamanho;
    while restante > 0 {
        let fatia = (buf.len() as u64).min(restante) as usize;
        origem.read_exact(&mut buf[..fatia]).map_err(|e| {
            format!(
                "Falha ao ler dados para '{}': {e}",
                destino.display()
            )
        })?;
        saida.write_all(&buf[..fatia]).map_err(|e| {
            format!(
                "Falha ao gravar dados em '{}': {e}",
                destino.display()
            )
        })?;
        restante -= fatia as u64;
    }
    Ok(())
}

fn contar_arquivos_romfs(fm: &[u8]) -> usize {
    // Percorre entradas sequencialmente na tabela de metadados de arquivos para estimar progresso.
    let mut pos = 0usize;
    let mut cont = 0usize;
    while pos + 32 <= fm.len() {
        let Ok(fnl) = u32_le(fm, pos + 28) else {
            break;
        };
        let fnl = fnl as usize;
        let alinhado = (32 + fnl + 3) & !3;
        if alinhado == 0 || pos + alinhado > fm.len() {
            break;
        }
        cont += 1;
        pos += alinhado;
    }
    cont.max(1)
}

struct ContextoRomfs<'a, R: Read + Seek, F: FnMut(usize, usize)> {
    leitor: &'a mut R,
    dm: &'a [u8],
    fm: &'a [u8],
    base_dados: u64,
    fim_romfs: u64,
    buf_copia: Vec<u8>,
    dirs_visitados: HashSet<u32>,
    arqs_visitados: HashSet<u32>,
    arquivos_extraidos: usize,
    total_estimado: usize,
    progresso: &'a mut F,
}

impl<R: Read + Seek, F: FnMut(usize, usize)> ContextoRomfs<'_, R, F> {
    fn ler_dir(&self, doff: u32) -> Result<(u32, u32, u32, String), String> {
        let o = doff as usize;
        if o.saturating_add(24) > self.dm.len() {
            return Err("Tabela de diretórios do RomFS corrompida.".to_owned());
        }
        let sib = u32_le(self.dm, o + 4)?;
        let ch = u32_le(self.dm, o + 8)?;
        let fi = u32_le(self.dm, o + 12)?;
        let nl = u32_le(self.dm, o + 20)? as usize;
        if o.saturating_add(24).saturating_add(nl) > self.dm.len() {
            return Err("Nome de diretório truncado no RomFS.".to_owned());
        }
        let nome = decodificar_utf16le(&self.dm[o + 24..o + 24 + nl])?;
        Ok((sib, ch, fi, nome))
    }

    fn percorrer_dir(&mut self, doff: u32, caminho_pai: &Path) -> Result<(), String> {
        if !self.dirs_visitados.insert(doff) {
            return Err("Estrutura de diretórios cíclica detectada no RomFS.".to_owned());
        }

        let (_sib, ch, fi, nome_dir) = self.ler_dir(doff)?;
        let aqui = if doff == 0 {
            caminho_pai.to_path_buf()
        } else {
            validar_nome_entrada(&nome_dir)?;
            caminho_pai.join(&nome_dir)
        };

        fs::create_dir_all(&aqui).map_err(|e| {
            format!(
                "Não foi possível criar a pasta '{}': {e}",
                aqui.display()
            )
        })?;

        let mut f = fi;
        while f != MARCADOR_FIM_LISTA {
            if !self.arqs_visitados.insert(f) {
                return Err("Lista de arquivos cíclica detectada no RomFS.".to_owned());
            }
            let fo = f as usize;
            if fo.saturating_add(32) > self.fm.len() {
                return Err("Tabela de arquivos do RomFS corrompida.".to_owned());
            }
            let fsib = u32_le(self.fm, fo + 4)?;
            let dataoff = u64_le(self.fm, fo + 8)?;
            let datasz = u64_le(self.fm, fo + 16)?;
            let fnl = u32_le(self.fm, fo + 28)? as usize;
            if fo.saturating_add(32).saturating_add(fnl) > self.fm.len() {
                return Err("Nome de arquivo truncado no RomFS.".to_owned());
            }

            let nome_arq = decodificar_utf16le(&self.fm[fo + 32..fo + 32 + fnl])?;
            validar_nome_entrada(&nome_arq)?;

            let pos_absoluta = self
                .base_dados
                .checked_add(dataoff)
                .ok_or_else(|| "Deslocamento de arquivo inválido no RomFS.".to_owned())?;
            if pos_absoluta.saturating_add(datasz) > self.fim_romfs {
                return Err(format!(
                    "Arquivo '{}' no RomFS excede os limites da partição.",
                    nome_arq
                ));
            }

            let destino = aqui.join(&nome_arq);
            copiar_trecho_para_arquivo(
                self.leitor,
                pos_absoluta,
                datasz,
                &destino,
                &mut self.buf_copia,
            )?;

            self.arquivos_extraidos += 1;
            if self.arquivos_extraidos % 128 == 0
                || self.arquivos_extraidos == self.total_estimado
            {
                (self.progresso)(self.arquivos_extraidos, self.total_estimado);
            }

            f = fsib;
        }

        let mut c = ch;
        while c != MARCADOR_FIM_LISTA {
            self.percorrer_dir(c, &aqui)?;
            let (prox_sib, _, _, _) = self.ler_dir(c)?;
            c = prox_sib;
        }

        Ok(())
    }
}

/// Extrai `exefs/`, `romfs/` e gera `code_decompressed.bin` dentro de `dir_saida`.
pub fn extrair_rom_para_diretorio(
    caminho_rom: &Path,
    dir_saida: &Path,
    mut progresso: impl FnMut(f32, &str),
) -> Result<Cabecalho3ds, String> {
    let mut arq = File::open(caminho_rom)
        .map_err(|e| format!("Não foi possível abrir '{}': {e}", caminho_rom.display()))?;
    let cab = validar_cabecalho(&mut arq)?;

    fs::create_dir_all(dir_saida).map_err(|e| {
        format!(
            "Não foi possível criar o diretório '{}': {e}",
            dir_saida.display()
        )
    })?;

    // 1. Extrair ExeFS
    progresso(0.05, "Extraindo ExeFS...");
    let exefs_dir = dir_saida.join("exefs");
    fs::create_dir_all(&exefs_dir).map_err(|e| {
        format!(
            "Não foi possível criar a pasta ExeFS '{}': {e}",
            exefs_dir.display()
        )
    })?;

    let eb = cab.base_ncch + cab.exefs_off_unidades * UNIDADE_MEDIA;
    let fim_exefs = eb + cab.exefs_sz_unidades * UNIDADE_MEDIA;
    let mut hdr_exefs = [0u8; 0x200];
    ler_exato_em(&mut arq, eb, &mut hdr_exefs)?;

    let mut buf_copia = vec![0u8; 256 * 1024];
    for i in 0..10 {
        let base_item = i * 16;
        let bruto = &hdr_exefs[base_item..base_item + 8];
        let fim_nome = bruto.iter().rposition(|&b| b != 0).map_or(0, |p| p + 1);
        if fim_nome == 0 {
            continue;
        }
        let nome_cru = std::str::from_utf8(&bruto[..fim_nome])
            .map_err(|_| "Nome inválido na tabela do ExeFS.".to_owned())?;
        let nome_limpo = nome_cru.trim_matches('.');
        validar_nome_entrada(nome_limpo)?;

        let off_secao = u32_le(&hdr_exefs, base_item + 8)? as u64;
        let tam_secao = u32_le(&hdr_exefs, base_item + 12)? as u64;
        let inicio_dados = eb
            .saturating_add(0x200)
            .saturating_add(off_secao);
        if inicio_dados.saturating_add(tam_secao) > fim_exefs {
            return Err(format!(
                "Seção ExeFS '{nome_limpo}' ultrapassa os limites do ExeFS."
            ));
        }

        copiar_trecho_para_arquivo(
            &mut arq,
            inicio_dados,
            tam_secao,
            &exefs_dir.join(nome_limpo),
            &mut buf_copia,
        )?;
    }

    // 2. Descomprimir exefs/code com BLZ reverso
    progresso(0.15, "Descomprimindo código do jogo (BLZ)...");
    let caminho_code = exefs_dir.join("code");
    if !caminho_code.is_file() {
        return Err("ExeFS extraído não contém a seção obrigatória 'code'.".to_owned());
    }
    let code_comprimido = fs::read(&caminho_code)
        .map_err(|e| format!("Falha ao ler '{}': {e}", caminho_code.display()))?;
    let code_descomprimido = descomprimir_blz(&code_comprimido)?;
    let caminho_code_desc = dir_saida.join("code_decompressed.bin");
    fs::write(&caminho_code_desc, &code_descomprimido).map_err(|e| {
        format!(
            "Não foi possível gravar '{}': {e}",
            caminho_code_desc.display()
        )
    })?;

    // 3. Extrair RomFS (IVFC nível 3)
    progresso(0.25, "Lendo estrutura do RomFS...");
    let rb = cab.base_ncch + cab.romfs_off_unidades * UNIDADE_MEDIA;
    let fim_romfs = rb + cab.romfs_sz_unidades * UNIDADE_MEDIA;

    let mut ivfc = [0u8; 0x60];
    ler_exato_em(&mut arq, rb, &mut ivfc)?;
    if &ivfc[0..4] != b"IVFC" {
        return Err("Cabeçalho RomFS inválido: assinatura IVFC não encontrada.".to_owned());
    }

    let tam_hash_mestre = u32_le(&ivfc, 8)? as u64;
    let lvl3 = ((0x60 + tam_hash_mestre + 0xFFF) / 0x1000) * 0x1000;
    let l3 = rb.saturating_add(lvl3);

    let mut hdr_l3 = [0u8; 0x28];
    ler_exato_em(&mut arq, l3, &mut hdr_l3)?;

    let dm_off = u32_le(&hdr_l3, 12)? as u64;
    let dm_sz = u32_le(&hdr_l3, 16)? as usize;
    let fm_off = u32_le(&hdr_l3, 28)? as u64;
    let fm_sz = u32_le(&hdr_l3, 32)? as usize;
    let fdata = u32_le(&hdr_l3, 36)? as u64;

    if dm_sz > 64 * 1024 * 1024 || fm_sz > 64 * 1024 * 1024 {
        return Err("Tabelas de metadados do RomFS excedem o limite de segurança.".to_owned());
    }

    let mut dm = vec![0u8; dm_sz];
    ler_exato_em(&mut arq, l3.saturating_add(dm_off), &mut dm)?;
    let mut fm = vec![0u8; fm_sz];
    ler_exato_em(&mut arq, l3.saturating_add(fm_off), &mut fm)?;

    let total_estimado = contar_arquivos_romfs(&fm);
    let romfs_dir = dir_saida.join("romfs");

    let mut atualizar_romfs = |atual: usize, total: usize| {
        let fracao = (atual as f32 / total.max(1) as f32).clamp(0.0, 1.0);
        let pct = 0.25 + fracao * 0.75;
        let msg = format!("Extraindo RomFS ({atual} de {total} arquivos)...");
        progresso(pct, &msg);
    };

    {
        let mut ctx = ContextoRomfs {
            leitor: &mut arq,
            dm: &dm,
            fm: &fm,
            base_dados: l3.saturating_add(fdata),
            fim_romfs,
            buf_copia,
            dirs_visitados: HashSet::new(),
            arqs_visitados: HashSet::new(),
            arquivos_extraidos: 0,
            total_estimado,
            progresso: &mut atualizar_romfs,
        };
        ctx.percorrer_dir(0, &romfs_dir)?;
    }

    progresso(1.0, "Extração concluída.");
    Ok(cab)
}

/// Verifica se `dir_jogo` já possui a extração completa para o `sha256` informado.
pub fn extracao_ja_preparada(dir_jogo: &Path, sha256: &str) -> bool {
    let Ok(salvo) = fs::read_to_string(dir_jogo.join(ARQUIVO_SHA256)) else {
        return false;
    };
    if salvo.trim() != sha256.trim() {
        return false;
    }
    dir_jogo.join("exefs").join("code").is_file()
        && dir_jogo.join("romfs").is_dir()
        && dir_jogo.join("code_decompressed.bin").is_file()
}

/// Valida o dump `.3ds`, calcula o SHA-256 e prepara `dir_jogo` de forma idempotente e atômica.
///
/// Escreve em uma pasta temporária irmã e só renomeia ao término para nunca deixar `dir_jogo` meio-extraída.
pub fn preparar_jogo_idempotente(
    caminho_rom: &Path,
    dir_jogo: &Path,
    mut progresso: impl FnMut(f32, &str),
) -> Result<ResultadoPreparo, String> {
    progresso(0.0, "Validando cabeçalho do dump (.3ds)...");
    let cab = {
        let mut arq = File::open(caminho_rom).map_err(|e| {
            format!(
                "Não foi possível abrir o arquivo '{}': {e}",
                caminho_rom.display()
            )
        })?;
        validar_cabecalho(&mut arq)?
    };

    progresso(0.02, "Calculando SHA-256 do dump...");
    let sha256 = calcular_sha256_arquivo(caminho_rom, |lidos, total| {
        if total > 0 && lidos % (16 * 1024 * 1024) == 0 {
            let f = (lidos as f32 / total as f32).clamp(0.0, 1.0);
            progresso(0.02 + f * 0.18, "Calculando SHA-256 do dump...");
        }
    })?;

    if extracao_ja_preparada(dir_jogo, &sha256) {
        progresso(1.0, "Jogo já preparado (mesmo SHA-256).");
        return Ok(ResultadoPreparo::JaPreparado {
            sha256,
            program_id: cab.program_id,
        });
    }

    let dir_pai = dir_jogo.parent().ok_or_else(|| {
        format!(
            "Caminho inválido para pasta de dados do jogo: '{}'.",
            dir_jogo.display()
        )
    })?;
    fs::create_dir_all(dir_pai).map_err(|e| {
        format!(
            "Não foi possível criar a pasta base '{}': {e}",
            dir_pai.display()
        )
    })?;

    let pid = std::process::id();
    let dir_tmp = dir_pai.join(format!(".jogo_extraindo_tmp_{pid}"));
    if dir_tmp.exists() {
        fs::remove_dir_all(&dir_tmp).map_err(|e| {
            format!(
                "Não foi possível limpar pasta temporária '{}': {e}",
                dir_tmp.display()
            )
        })?;
    }

    let res_extracao = extrair_rom_para_diretorio(caminho_rom, &dir_tmp, |p, etapa| {
        progresso(0.20 + p * 0.78, etapa);
    });
    if let Err(erro) = res_extracao {
        let _ = fs::remove_dir_all(&dir_tmp);
        return Err(erro);
    }

    if let Err(e) = fs::write(dir_tmp.join(ARQUIVO_SHA256), format!("{sha256}\n")) {
        let _ = fs::remove_dir_all(&dir_tmp);
        return Err(format!("Falha ao gravar o registro SHA-256: {e}"));
    }

    progresso(0.99, "Finalizando preparação da pasta de dados...");
    trocar_diretorio_atomico(&dir_tmp, dir_jogo)?;

    progresso(1.0, "Extração concluída com sucesso.");
    Ok(ResultadoPreparo::Extraido {
        sha256,
        program_id: cab.program_id,
    })
}

fn trocar_diretorio_atomico(novo_tmp: &Path, destino: &Path) -> Result<(), String> {
    if !destino.exists() {
        return fs::rename(novo_tmp, destino).map_err(|e| {
            let _ = fs::remove_dir_all(novo_tmp);
            format!(
                "Falha ao mover pasta temporária para '{}': {e}",
                destino.display()
            )
        });
    }

    let pai = destino
        .parent()
        .ok_or_else(|| "Pasta de destino sem diretório pai.".to_owned())?;
    let backup = pai.join(format!(".jogo_antigo_bkp_{}", std::process::id()));
    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }

    fs::rename(destino, &backup).map_err(|e| {
        let _ = fs::remove_dir_all(novo_tmp);
        format!(
            "Não foi possível substituir a pasta antiga '{}': {e}",
            destino.display()
        )
    })?;

    if let Err(e) = fs::rename(novo_tmp, destino) {
        let _ = fs::rename(&backup, destino);
        let _ = fs::remove_dir_all(novo_tmp);
        return Err(format!(
            "Falha ao ativar nova pasta '{}': {e}",
            destino.display()
        ));
    }

    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicU64, Ordering};

    static CONTADOR_TESTE: AtomicU64 = AtomicU64::new(1);

    /// Monta uma imagem `.3ds` sintética mínima (NCSD + NCCH + ExeFS com code BLZ + RomFS IVFC com 1 arquivo).
    pub(crate) fn montar_rom_sintetica(criptografada: bool) -> Vec<u8> {
        // 1. Pequeno binário 'code' comprimido em BLZ reverso (16 bytes originais -> literal puro se maior? Precisa encolher!)
        // Vamos repetir 64 zeros após 8 bytes de prefixo: comprime para poucos bytes!
        let mut code_original = vec![0xA5u8; 8];
        code_original.extend_from_slice(&[0x11u8; 64]);
        // 64 bytes de 0x11: 3 bytes literais no fim + referências!
        // Mais simples: 3 literais (0x11, 0x11, 0x11) + 4 referências de 15 bytes + 1 literal = 6 símbolos num único byte de flags!
        // Vamos codificar exatamente:
        // Do fim (pos 72) até pos 8 (64 bytes de 0x11):
        // bit 7 = 0 (lit 0x11) -> pos 71
        // bit 6 = 0 (lit 0x11) -> pos 70
        // bit 5 = 0 (lit 0x11) -> pos 69
        // bit 4 = 1 (ref len=18, dist=3 -> seg = (15 << 12) | 0 = 0xF000) -> pos 51
        // bit 3 = 1 (ref len=18, dist=3 -> seg = 0xF000) -> pos 33
        // bit 2 = 1 (ref len=18, dist=3 -> seg = 0xF000) -> pos 15
        // bit 1 = 1 (ref len=7, dist=3 -> seg = (4 << 12) | 0 = 0x4000) -> pos 8 (start!)
        // flags = 0b0001_1110 = 0x1E
        let mut fluxo_rev: Vec<u8> = Vec::new();
        fluxo_rev.push(0x1E); // flags
        fluxo_rev.push(0x11); // bit 7 lit
        fluxo_rev.push(0x11); // bit 6 lit
        fluxo_rev.push(0x11); // bit 5 lit
        for seg in [0xF000u16, 0xF000, 0xF000, 0x4000] {
            fluxo_rev.push((seg >> 8) as u8);
            fluxo_rev.push((seg & 0xFF) as u8);
        }
        fluxo_rev.reverse(); // 12 bytes! (8 + 12 = 20, já múltiplo de 4!)
        let mut code_blz = vec![0xA5u8; 8];
        code_blz.extend_from_slice(&fluxo_rev);
        let tam_com_footer = code_blz.len() + 8; // 28 bytes
        let comp_len = (tam_com_footer - 8) as u32; // 20
        let header_len = 8u32;
        let footer = (header_len << 24) | comp_len;
        let extra = (code_original.len() - tam_com_footer) as u32;
        code_blz.extend_from_slice(&footer.to_le_bytes());
        code_blz.extend_from_slice(&extra.to_le_bytes());
        assert_eq!(descomprimir_blz(&code_blz).unwrap(), code_original);

        // Layout em unidades de 0x200:
        // 0x0000..0x0200 (unid 0): NCSD
        // 0x0200..0x0400 (unid 1): NCCH (part0_off = 1, part0_sz = 16)
        // ExeFS em exefs_off = 1 (abs 0x0400), exefs_sz = 2 (0x400 bytes: 0x200 hdr + 0x200 dados)
        // RomFS em romfs_off = 3 (abs 0x0800), romfs_sz = 12 (0x1800 bytes: 0x1000 IVFC + 0x800 lvl3)
        let mut rom = vec![0u8; 18 * 0x200];

        // NCSD
        rom[0x100..0x104].copy_from_slice(b"NCSD");
        rom[0x120..0x124].copy_from_slice(&1u32.to_le_bytes()); // part0 off = 1
        rom[0x124..0x128].copy_from_slice(&16u32.to_le_bytes()); // part0 sz = 16

        // NCCH em 0x200
        let ncch = &mut rom[0x200..0x400];
        ncch[0x100..0x104].copy_from_slice(b"NCCH");
        ncch[0x118..0x120].copy_from_slice(&0x0004_0000_0009_F000u64.to_le_bytes());
        ncch[0x18F] = if criptografada { 0x00 } else { 0x04 };
        ncch[0x1A0..0x1A4].copy_from_slice(&1u32.to_le_bytes()); // exefs_off
        ncch[0x1A4..0x1A8].copy_from_slice(&2u32.to_le_bytes()); // exefs_sz
        ncch[0x1B0..0x1B4].copy_from_slice(&3u32.to_le_bytes()); // romfs_off
        ncch[0x1B4..0x1B8].copy_from_slice(&12u32.to_le_bytes()); // romfs_sz

        // ExeFS em 0x400
        rom[0x400..0x405].copy_from_slice(b".code");
        rom[0x408..0x40C].copy_from_slice(&0u32.to_le_bytes());
        rom[0x40C..0x410].copy_from_slice(&(code_blz.len() as u32).to_le_bytes());
        rom[0x600..0x600 + code_blz.len()].copy_from_slice(&code_blz);

        // RomFS IVFC em 0x800
        rom[0x800..0x804].copy_from_slice(b"IVFC");
        rom[0x808..0x80C].copy_from_slice(&0x20u32.to_le_bytes()); // master hash size -> lvl3 = 0x1000
        let l3 = 0x800 + 0x1000;
        // Header nível 3 (0x28 bytes)
        rom[l3..l3 + 4].copy_from_slice(&0x28u32.to_le_bytes());
        let dm_off = 0x30u32;
        let dm_sz = 24u32; // diretório raiz sem nome (nl=0)
        let fm_off = 0x50u32;
        // Nome "ola.bin" em UTF-16LE (14 bytes, alinhado a 16 -> 32 + 16 = 48)
        let nome_utf16: Vec<u8> = "ola.bin"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let fm_sz = (32 + ((nome_utf16.len() + 3) & !3)) as u32;
        let fdata = 0x100u32;

        rom[l3 + 12..l3 + 16].copy_from_slice(&dm_off.to_le_bytes());
        rom[l3 + 16..l3 + 20].copy_from_slice(&dm_sz.to_le_bytes());
        rom[l3 + 28..l3 + 32].copy_from_slice(&fm_off.to_le_bytes());
        rom[l3 + 32..l3 + 36].copy_from_slice(&fm_sz.to_le_bytes());
        rom[l3 + 36..l3 + 40].copy_from_slice(&fdata.to_le_bytes());

        // Diretório raiz em l3 + dm_off: p=0, sib=FFFF, ch=FFFF, fi=0, nxt=FFFF, nl=0
        let d = l3 + dm_off as usize;
        rom[d..d + 4].copy_from_slice(&0u32.to_le_bytes());
        rom[d + 4..d + 8].copy_from_slice(&MARCADOR_FIM_LISTA.to_le_bytes());
        rom[d + 8..d + 12].copy_from_slice(&MARCADOR_FIM_LISTA.to_le_bytes());
        rom[d + 12..d + 16].copy_from_slice(&0u32.to_le_bytes()); // primeiro arquivo = offset 0
        rom[d + 16..d + 20].copy_from_slice(&MARCADOR_FIM_LISTA.to_le_bytes());
        rom[d + 20..d + 24].copy_from_slice(&0u32.to_le_bytes());

        // Arquivo "ola.bin" em l3 + fm_off
        let conteudo_arq = b"dados-medarot";
        let f = l3 + fm_off as usize;
        rom[f..f + 4].copy_from_slice(&0u32.to_le_bytes()); // parent = 0
        rom[f + 4..f + 8].copy_from_slice(&MARCADOR_FIM_LISTA.to_le_bytes()); // fsib = FFFF
        rom[f + 8..f + 16].copy_from_slice(&0u64.to_le_bytes()); // dataoff = 0
        rom[f + 16..f + 24].copy_from_slice(&(conteudo_arq.len() as u64).to_le_bytes());
        rom[f + 24..f + 28].copy_from_slice(&MARCADOR_FIM_LISTA.to_le_bytes());
        rom[f + 28..f + 32].copy_from_slice(&(nome_utf16.len() as u32).to_le_bytes());
        rom[f + 32..f + 32 + nome_utf16.len()].copy_from_slice(&nome_utf16);

        let pos_dados = l3 + fdata as usize;
        rom[pos_dados..pos_dados + conteudo_arq.len()].copy_from_slice(conteudo_arq);

        rom
    }

    #[test]
    fn valida_cabecalho_sintetico_correto_e_rejeita_invalidos() {
        // 1. Não é 3DS (sem NCSD)
        let lixo = vec![0u8; 0x1000];
        let err_lixo = validar_cabecalho(&mut Cursor::new(lixo)).unwrap_err();
        assert!(err_lixo.contains("NCSD"), "esperava menção a NCSD: {err_lixo}");

        // 2. NCSD válido mas sem NCCH
        let mut sem_ncch = vec![0u8; 0x1000];
        sem_ncch[0x100..0x104].copy_from_slice(b"NCSD");
        sem_ncch[0x120..0x124].copy_from_slice(&1u32.to_le_bytes());
        sem_ncch[0x124..0x128].copy_from_slice(&4u32.to_le_bytes());
        let err_ncch = validar_cabecalho(&mut Cursor::new(sem_ncch)).unwrap_err();
        assert!(err_ncch.contains("NCCH"), "esperava menção a NCCH: {err_ncch}");

        // 3. ROM criptografada
        let cripto = montar_rom_sintetica(true);
        let err_cripto = validar_cabecalho(&mut Cursor::new(cripto)).unwrap_err();
        assert!(
            err_cripto.contains("criptografada"),
            "esperava aviso de criptografia: {err_cripto}"
        );

        // 4. ROM descriptografada válida
        let valida = montar_rom_sintetica(false);
        let cab = validar_cabecalho(&mut Cursor::new(valida)).expect("cabeçalho válido");
        assert_eq!(cab.program_id, 0x0004_0000_0009_F000);
        assert_eq!(cab.base_ncch, 0x200);
    }

    #[test]
    fn preparo_idempotente_por_sha256_pula_segunda_vez() {
        let id = CONTADOR_TESTE.fetch_add(1, Ordering::Relaxed);
        let base_tmp = std::env::temp_dir().join(format!(
            "medarot_launcher_teste_idem_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&base_tmp);
        fs::create_dir_all(&base_tmp).unwrap();

        let caminho_rom = base_tmp.join("sintetico.3ds");
        fs::write(&caminho_rom, montar_rom_sintetica(false)).unwrap();
        let dir_jogo = base_tmp.join("dados").join("jogo");

        // Primeira execução: extrai
        let r1 = preparar_jogo_idempotente(&caminho_rom, &dir_jogo, |_, _| {}).unwrap();
        let sha_esperado = match r1 {
            ResultadoPreparo::Extraido { sha256, .. } => sha256,
            ResultadoPreparo::JaPreparado { .. } => panic!("primeira execução deveria extrair"),
        };
        assert_eq!(
            fs::read(dir_jogo.join("romfs").join("ola.bin")).unwrap(),
            b"dados-medarot"
        );
        assert_eq!(
            fs::read(dir_jogo.join("code_decompressed.bin"))
                .unwrap()
                .len(),
            72
        );

        // Segunda execução com mesmo arquivo: pula e diz "já preparado"
        let mut ultima_msg = String::new();
        let r2 = preparar_jogo_idempotente(&caminho_rom, &dir_jogo, |_, msg| {
            ultima_msg = msg.to_owned();
        })
        .unwrap();
        assert_eq!(
            r2,
            ResultadoPreparo::JaPreparado {
                sha256: sha_esperado,
                program_id: 0x0004_0000_0009_F000,
            }
        );
        assert!(
            ultima_msg.contains("já preparado"),
            "mensagem final deveria conter 'já preparado', obteve: {ultima_msg}"
        );

        let _ = fs::remove_dir_all(&base_tmp);
    }
}
