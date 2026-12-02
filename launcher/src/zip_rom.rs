//! Aceita um `.zip` ou `.7z` no lugar do dump: tira só a ROM (`.3ds` ou `.cci`) para uma pasta temporária.
//! O nome gravado é sempre só o nome do arquivo (nunca o caminho de dentro do zip), então um zip
//! malicioso com `../` não escreve fora da pasta temporária.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Limite do que se aceita gravar (um dump de 3DS tem no máximo 4 GiB).
const LIMITE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Pasta temporária apagada quando sai de escopo, em qualquer caminho de saída (erro ou sucesso).
pub struct PastaTemporaria(PathBuf);

impl PastaTemporaria {
    pub fn caminho(&self) -> &Path {
        &self.0
    }
}

impl Drop for PastaTemporaria {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tem_extensao(caminho: &Path, ext: &str) -> bool {
    caminho
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

pub fn eh_zip(caminho: &Path) -> bool {
    tem_extensao(caminho, "zip")
}

pub fn eh_7z(caminho: &Path) -> bool {
    tem_extensao(caminho, "7z")
}

/// `.zip` ou `.7z`: o launcher precisa tirar a ROM de dentro antes de prepará-la.
pub fn eh_arquivo_compactado(caminho: &Path) -> bool {
    eh_zip(caminho) || eh_7z(caminho)
}

/// Escolhe o leitor pela extensão e extrai a ROM para uma pasta temporária.
pub fn extrair_rom_do_arquivo(
    caminho: &Path,
    base: &Path,
    progresso: impl FnMut(f32, &str),
) -> Result<(PastaTemporaria, PathBuf), String> {
    if eh_7z(caminho) {
        extrair_rom_do_7z(caminho, base, progresso)
    } else {
        extrair_rom_do_zip(caminho, base, progresso)
    }
}

fn criar_pasta_temporaria(base: &Path) -> Result<PastaTemporaria, String> {
    let dir = base.join("zip-temporario");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Não foi possível criar a pasta temporária '{}': {e}", dir.display()))?;
    Ok(PastaTemporaria(dir))
}

/// Copia `origem` para `destino` em pedaços, com limite de tamanho e progresso.
fn copiar_limitado(
    origem: &mut dyn Read,
    destino: &Path,
    total: u64,
    rotulo: &str,
    progresso: &mut dyn FnMut(f32, &str),
) -> Result<(), String> {
    let mut saida = File::create(destino)
        .map_err(|e| format!("Não foi possível gravar '{}': {e}", destino.display()))?;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut gravado = 0u64;
    loop {
        let n = origem.read(&mut buf).map_err(|e| format!("Falha ao ler {rotulo}: {e}"))?;
        if n == 0 {
            break;
        }
        saida.write_all(&buf[..n]).map_err(|e| format!("Falha ao gravar a ROM: {e}"))?;
        gravado += n as u64;
        if gravado > LIMITE_BYTES {
            return Err("A ROM dentro do arquivo passou do limite de tamanho.".to_owned());
        }
        if total > 0 && (gravado / (1024 * 1024)) % 16 == 0 {
            progresso(gravado as f32 / total as f32, "Extraindo o dump do arquivo compactado...");
        }
    }
    saida.flush().map_err(|e: io::Error| format!("Falha ao finalizar a ROM: {e}"))
}

fn so_o_nome(nome: &str) -> Result<String, String> {
    Path::new(nome)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .ok_or_else(|| "Nome inválido dentro do arquivo compactado.".to_owned())
}

/// Extrai a ROM de um `.7z` (LZMA/LZMA2) para `<base>/zip-temporario`, em streaming.
pub fn extrair_rom_do_7z(
    caminho: &Path,
    base: &Path,
    mut progresso: impl FnMut(f32, &str),
) -> Result<(PastaTemporaria, PathBuf), String> {
    let arq = File::open(caminho)
        .map_err(|e| format!("Não foi possível abrir o arquivo '{}': {e}", caminho.display()))?;
    let mut leitor = sevenz_rust2::ArchiveReader::new(arq, sevenz_rust2::Password::empty())
        .map_err(|e| format!("O arquivo não parece ser um .7z válido (ou tem senha): {e}"))?;
    let pasta = criar_pasta_temporaria(base)?;
    let mut resultado: Option<Result<PathBuf, String>> = None;
    leitor
        .for_each_entries(|entrada, dados| {
            if entrada.is_directory() || !eh_rom(entrada.name()) {
                return Ok(true);
            }
            let r = (|| {
                if entrada.size() > LIMITE_BYTES {
                    return Err("A ROM dentro do arquivo é grande demais para ser um dump de 3DS.".to_owned());
                }
                let destino = pasta.caminho().join(so_o_nome(entrada.name())?);
                copiar_limitado(dados, &destino, entrada.size(), "o .7z", &mut progresso)?;
                Ok(destino)
            })();
            resultado = Some(r);
            Ok(false) // já temos a ROM: não decodifica o resto
        })
        .map_err(|e| format!("Falha ao ler o .7z: {e}"))?;
    match resultado {
        Some(Ok(rom)) => Ok((pasta, rom)),
        Some(Err(e)) => Err(e),
        None => Err("O arquivo não contém um .3ds ou .cci.".to_owned()),
    }
}

fn eh_rom(nome: &str) -> bool {
    let n = nome.to_ascii_lowercase();
    n.ends_with(".3ds") || n.ends_with(".cci")
}

/// Extrai a ROM do zip para `<base>/zip-temporario`. Devolve a pasta temporária e o caminho da ROM.
pub fn extrair_rom_do_zip(
    zip_caminho: &Path,
    base: &Path,
    mut progresso: impl FnMut(f32, &str),
) -> Result<(PastaTemporaria, PathBuf), String> {
    let arq = File::open(zip_caminho)
        .map_err(|e| format!("Não foi possível abrir o zip '{}': {e}", zip_caminho.display()))?;
    let mut zip = zip::ZipArchive::new(arq)
        .map_err(|e| format!("O arquivo não parece ser um zip válido: {e}"))?;

    let mut indice = None;
    for i in 0..zip.len() {
        let entrada = zip.by_index(i).map_err(|e| format!("Entrada ilegível no zip: {e}"))?;
        if entrada.is_file() && eh_rom(entrada.name()) {
            indice = Some(i);
            break;
        }
    }
    let indice = indice.ok_or_else(|| {
        "O zip não contém um arquivo .3ds ou .cci. Se for .7z, extraia antes e escolha a ROM.".to_owned()
    })?;

    let pasta = criar_pasta_temporaria(base)?;
    let mut entrada = zip.by_index(indice).map_err(|e| format!("Entrada ilegível no zip: {e}"))?;
    let total = entrada.size();
    if total > LIMITE_BYTES {
        return Err("A ROM dentro do zip é grande demais para ser um dump de 3DS.".to_owned());
    }
    let destino = pasta.caminho().join(so_o_nome(entrada.name())?);
    copiar_limitado(&mut entrada, &destino, total, "o zip", &mut progresso)?;
    Ok((pasta, destino))
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::io::Write;

    fn tmp(nome: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("medarot_zip_{nome}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn zip_com(caminho: &Path, itens: &[(&str, &[u8])]) {
        let f = File::create(caminho).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let op = zip::write::SimpleFileOptions::default();
        for (nome, dados) in itens {
            z.start_file(*nome, op).unwrap();
            z.write_all(dados).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn reconhece_zip_pela_extensao() {
        assert!(eh_zip(Path::new("a.ZIP")));
        assert!(eh_zip(Path::new("/x/y.zip")));
        assert!(!eh_zip(Path::new("a.3ds")));
        assert!(!eh_zip(Path::new("a.7z")));
    }

    #[test]
    fn extrai_a_rom_e_ignora_o_resto() {
        let d = tmp("ok");
        let z = d.join("jogo.zip");
        zip_com(&z, &[("leia-me.txt", b"oi"), ("Jogo (Japan).cci", b"DADOS-DA-ROM")]);
        let (pasta, rom) = extrair_rom_do_zip(&z, &d, |_, _| {}).unwrap();
        assert_eq!(fs::read(&rom).unwrap(), b"DADOS-DA-ROM");
        assert!(rom.starts_with(pasta.caminho()));
        let p = pasta.caminho().to_path_buf();
        drop(pasta);
        assert!(!p.exists(), "a pasta temporária some ao terminar");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn zip_sem_rom_da_erro_claro() {
        let d = tmp("sem");
        let z = d.join("a.zip");
        zip_com(&z, &[("foto.png", b"x")]);
        let erro = extrair_rom_do_zip(&z, &d, |_, _| {}).err().unwrap();
        assert!(erro.contains(".3ds ou .cci"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn caminho_com_ponto_ponto_nao_escapa() {
        let d = tmp("esc");
        let base = d.join("base");
        fs::create_dir_all(&base).unwrap();
        let z = d.join("m.zip");
        zip_com(&z, &[("../../fora.3ds", b"MAU")]);
        let (pasta, rom) = extrair_rom_do_zip(&z, &base, |_, _| {}).unwrap();
        assert!(rom.starts_with(pasta.caminho()));
        assert!(!d.join("fora.3ds").exists());
        assert!(!d.parent().unwrap().join("fora.3ds").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn arquivo_que_nao_e_zip_da_erro() {
        let d = tmp("nz");
        let z = d.join("a.zip");
        fs::write(&z, b"isto nao e zip").unwrap();
        assert!(extrair_rom_do_zip(&z, &d, |_, _| {}).is_err());
        let _ = fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod testes_7z {
    use super::*;
    use std::process::Command;

    fn tmp(nome: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("medarot_7z_{nome}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reconhece_7z_pela_extensao() {
        assert!(eh_7z(Path::new("a.7Z")));
        assert!(!eh_7z(Path::new("a.zip")));
        assert!(eh_arquivo_compactado(Path::new("a.zip")) && eh_arquivo_compactado(Path::new("a.7z")));
        assert!(!eh_arquivo_compactado(Path::new("a.3ds")));
    }

    #[test]
    fn arquivo_que_nao_e_7z_da_erro() {
        let d = tmp("nao");
        let f = d.join("a.7z");
        fs::write(&f, b"isto nao e 7z").unwrap();
        assert!(extrair_rom_do_7z(&f, &d, |_, _| {}).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    /// Cria um .7z pequeno com o `7z` do sistema; se ele não existir, o teste não se aplica.
    #[test]
    fn extrai_rom_de_7z_pequeno() {
        let d = tmp("peq");
        fs::write(d.join("leia.txt"), b"oi").unwrap();
        fs::write(d.join("Jogo (Japan).cci"), b"DADOS-7Z").unwrap();
        let sete = d.join("a.7z");
        let ok = Command::new("7z")
            .current_dir(&d)
            .args(["a", "-bso0", "-bsp0", "a.7z", "leia.txt", "Jogo (Japan).cci"])
            .status();
        if !matches!(ok, Ok(s) if s.success()) {
            eprintln!("7z indisponível: teste ignorado");
            let _ = fs::remove_dir_all(&d);
            return;
        }
        let (pasta, rom) = extrair_rom_do_7z(&sete, &d, |_, _| {}).unwrap();
        assert_eq!(fs::read(&rom).unwrap(), b"DADOS-7Z");
        let p = pasta.caminho().to_path_buf();
        drop(pasta);
        assert!(!p.exists());
        let _ = fs::remove_dir_all(&d);
    }

    /// Com o .7z real do Kabuto (se estiver em ~/Downloads): extrai e confere o cabeçalho NCSD/NCCH.
    #[test]
    fn extrai_o_kabuto_real_se_existir() {
        let Some(home) = dirs::home_dir() else { return };
        let arq = home.join("Downloads/Medarot Dual - Kabuto Ver. (Japan).7z");
        if !arq.is_file() {
            return;
        }
        let d = tmp("kabuto");
        let (pasta, rom) = extrair_rom_do_arquivo(&arq, &d, |_, _| {}).unwrap();
        assert_eq!(fs::metadata(&rom).unwrap().len(), 536_870_912);
        let mut f = File::open(&rom).unwrap();
        let cab = crate::extracao::validar_cabecalho(&mut f).expect("cabeçalho válido");
        assert_eq!(cab.program_id, 0x0004_0000_0009_EF00);
        drop(pasta);
        let _ = fs::remove_dir_all(&d);
    }
}
