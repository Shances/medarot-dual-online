//! Detecção do `3dsrecomp` e compilador C, instalação de `.hints` e recompilação em segundo plano.

use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HINTS_KUWAGATA_NOME: &str = "000400000009F000.hints";
const HINTS_EMBUTIDO: &[u8] = include_bytes!("../ref/000400000009F000.hints");

/// Ferramentas externas necessárias para recompilar a ROM em biblioteca nativa.
#[derive(Clone, Debug)]
pub struct FerramentasRecomp {
    pub bin_3dsrecomp: Option<PathBuf>,
    pub compilador_c: Option<PathBuf>,
}

impl FerramentasRecomp {
    pub fn completas(&self) -> bool {
        self.bin_3dsrecomp.is_some() && self.compilador_c.is_some()
    }
}

pub(crate) fn nome_executavel(base: &str) -> String {
    let ext = env::consts::EXE_EXTENSION;
    if ext.is_empty() {
        base.to_owned()
    } else {
        format!("{base}.{ext}")
    }
}

pub(crate) fn eh_executavel_valido(caminho: &Path) -> bool {
    if !caminho.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = caminho.metadata() {
            return (meta.permissions().mode() & 0o111) != 0;
        }
        false
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(crate) fn procurar_no_path(nome_base: &str) -> Option<PathBuf> {
    let nome = nome_executavel(nome_base);
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidato = dir.join(&nome);
        if eh_executavel_valido(&candidato) {
            return Some(candidato);
        }
    }
    None
}

pub(crate) fn procurar_ao_lado_do_launcher(nome_base: &str) -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidato = dir.join(nome_executavel(nome_base));
    eh_executavel_valido(&candidato).then_some(candidato)
}

/// Pasta `ferramentas/mingw/bin` ao lado do launcher (toolchain C portátil que vai no zip do Windows), se existir.
pub(crate) fn dir_mingw_ao_lado() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?.join("ferramentas").join("mingw").join("bin");
    ["gcc", "cc", "clang"]
        .iter()
        .any(|n| eh_executavel_valido(&dir.join(nome_executavel(n))))
        .then_some(dir)
}

/// `PATH` do processo com a pasta do MinGW portátil na frente (o 3dsrecomp procura `gcc` no PATH).
pub(crate) fn path_com_mingw() -> Option<std::ffi::OsString> {
    let dir = dir_mingw_ao_lado()?;
    let mut dirs = vec![dir];
    if let Some(atual) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&atual));
    }
    env::join_paths(dirs).ok()
}

/// Procura `3dsrecomp` (no PATH, ao lado do launcher e em `~/Ferramentas/src/ref-3ds/3dsrecomp/target/release/3dsrecomp`)
/// e um compilador C (`cc`, `gcc` ou `clang` no PATH).
pub fn detectar_ferramentas() -> FerramentasRecomp {
    let bin_3dsrecomp = procurar_no_path("3dsrecomp")
        .or_else(|| procurar_ao_lado_do_launcher("3dsrecomp"))
        .or_else(|| {
            let home = dirs::home_dir()?;
            let c = home
                .join("Ferramentas")
                .join("src")
                .join("ref-3ds")
                .join("3dsrecomp")
                .join("target")
                .join("release")
                .join(nome_executavel("3dsrecomp"));
            eh_executavel_valido(&c).then_some(c)
        });

    let compilador_c = dir_mingw_ao_lado()
        .and_then(|d| {
            ["gcc", "cc", "clang"]
                .iter()
                .map(|n| d.join(nome_executavel(n)))
                .find(|c| eh_executavel_valido(c))
        })
        .or_else(|| ["cc", "gcc", "clang"].into_iter().find_map(procurar_no_path));

    FerramentasRecomp {
        bin_3dsrecomp,
        compilador_c,
    }
}

/// Retorna mensagem clara em português indicando o que falta para recompilar, ou `None` se tudo estiver disponível.
pub fn aviso_ferramentas_faltantes(f: &FerramentasRecomp) -> Option<String> {
    match (&f.bin_3dsrecomp, &f.compilador_c) {
        (Some(_), Some(_)) => None,
        (None, None) => Some(
            "Aviso: faltam o executável '3dsrecomp' e um compilador C (cc, gcc ou clang no PATH) para gerar a biblioteca .so do jogo."
                .to_owned(),
        ),
        (None, Some(_)) => Some(
            "Aviso: o executável '3dsrecomp' não foi encontrado (procurado no PATH, ao lado do launcher e em ~/Ferramentas/src/ref-3ds/3dsrecomp/target/release/3dsrecomp)."
                .to_owned(),
        ),
        (Some(_), None) => Some(
            "Aviso: nenhum compilador C (cc, gcc ou clang) foi encontrado no PATH para compilar o código gerado pelo 3dsrecomp."
                .to_owned(),
        ),
    }
}

/// Pasta onde o `3dsrecomp` procura arquivos `.hints` (`~/.local/share/3dsrecomp/` no Linux, `%APPDATA%/3dsrecomp` no Windows).
pub fn diretorio_hints_3dsrecomp() -> Result<PathBuf, String> {
    let base = dirs::data_dir()
        .ok_or_else(|| "Não foi possível determinar a pasta de dados do usuário para o 3dsrecomp.".to_owned())?;
    Ok(base.join("3dsrecomp"))
}

/// Copia `000400000009F000.hints` de `./ref` (ou do fallback embutido) para a pasta do `3dsrecomp`.
pub fn instalar_hints_em(dir_3dsrecomp: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir_3dsrecomp).map_err(|e| {
        format!(
            "Não foi possível criar a pasta de hints '{}': {e}",
            dir_3dsrecomp.display()
        )
    })?;

    let destino = dir_3dsrecomp.join(HINTS_KUWAGATA_NOME);

    let mut candidatos_origem = vec![PathBuf::from("ref").join(HINTS_KUWAGATA_NOME)];
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidatos_origem.push(dir.join("ref").join(HINTS_KUWAGATA_NOME));
            candidatos_origem.push(dir.join(HINTS_KUWAGATA_NOME));
        }
    }

    if let Some(origem) = candidatos_origem.into_iter().find(|p| p.is_file()) {
        fs::copy(&origem, &destino).map_err(|e| {
            format!(
                "Falha ao copiar '{}' para '{}': {e}",
                origem.display(),
                destino.display()
            )
        })?;
    } else {
        fs::write(&destino, HINTS_EMBUTIDO).map_err(|e| {
            format!(
                "Falha ao gravar arquivo de hints em '{}': {e}",
                destino.display()
            )
        })?;
    }

    Ok(destino)
}

/// Extrai `(concluidos, total)` de uma linha `"compiled N of M"` emitida pelo `3dsrecomp build`.
pub fn analisar_linha_progresso_recomp(linha: &str) -> Option<(usize, usize)> {
    let limpo = linha.trim();
    let resto = limpo.strip_prefix("compiled ")?;
    let (feito_str, total_str) = resto.split_once(" of ")?;
    let feito: usize = feito_str.trim().parse().ok()?;
    let total: usize = total_str.trim().parse().ok()?;
    if total == 0 {
        return None;
    }
    Some((feito.min(total), total))
}

/// Nome esperado da biblioteca gerada pelo `3dsrecomp` para um dado `program_id`.
pub fn nome_biblioteca_titulo(program_id: u64) -> String {
    format!("{program_id:016X}.{}", env::consts::DLL_EXTENSION)
}

/// Executa `3dsrecomp build <rom> <dir_saida_tmp>`, acompanha o progresso e instala a biblioteca `.so` em `dir_jogo`.
pub fn recompilar_rom(
    bin_3dsrecomp: &Path,
    caminho_rom: &Path,
    dir_jogo: &Path,
    program_id: u64,
    mut progresso: impl FnMut(f32, &str),
) -> Result<PathBuf, String> {
    let dir_hints = diretorio_hints_3dsrecomp()?;
    instalar_hints_em(&dir_hints)?;

    let dir_pai = dir_jogo
        .parent()
        .ok_or_else(|| "Pasta do jogo sem diretório pai.".to_owned())?;
    let dir_build_tmp = dir_pai.join(format!(".recomp_build_tmp_{}", std::process::id()));
    if dir_build_tmp.exists() {
        let _ = fs::remove_dir_all(&dir_build_tmp);
    }
    fs::create_dir_all(&dir_build_tmp).map_err(|e| {
        format!(
            "Não foi possível criar pasta temporária de recompilação '{}': {e}",
            dir_build_tmp.display()
        )
    })?;

    progresso(0.02, "Analisando ROM e gerando código C com 3dsrecomp...");

    let mut comando = Command::new(bin_3dsrecomp);
    if let Some(path) = path_com_mingw() {
        comando.env("PATH", path);
    }
    let mut filho = comando
        .arg("build")
        .arg(caminho_rom)
        .arg(&dir_build_tmp)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&dir_build_tmp);
            format!(
                "Falha ao iniciar '{}': {e}",
                bin_3dsrecomp.display()
            )
        })?;

    let stderr_handle = filho.stderr.take().map(|err_pipe| {
        std::thread::spawn(move || {
            let mut texto = String::new();
            let mut leitor = BufReader::new(err_pipe);
            let _ = std::io::Read::read_to_string(&mut leitor, &mut texto);
            texto
        })
    });

    if let Some(stdout_pipe) = filho.stdout.take() {
        let leitor = BufReader::new(stdout_pipe);
        for linha in leitor.lines() {
            let Ok(texto) = linha else {
                break;
            };
            if let Some((feito, total)) = analisar_linha_progresso_recomp(&texto) {
                let fracao = feito as f32 / total as f32;
                let msg = format!("Recompilando código do jogo ({feito} de {total})...");
                progresso(0.05 + fracao * 0.93, &msg);
            } else if texto.starts_with("wrote ") {
                progresso(0.05, "Código C gerado; compilando objetos nativos...");
            }
        }
    }

    let status = filho.wait().map_err(|e| {
        let _ = fs::remove_dir_all(&dir_build_tmp);
        format!("Erro ao aguardar o término do 3dsrecomp: {e}")
    })?;

    let stderr_texto = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        let _ = fs::remove_dir_all(&dir_build_tmp);
        let detalhe = stderr_texto.trim();
        if detalhe.is_empty() {
            return Err(format!(
                "A recompilação com 3dsrecomp falhou (código de saída: {:?}).",
                status.code()
            ));
        }
        return Err(format!("A recompilação com 3dsrecomp falhou: {detalhe}"));
    }

    let nome_esperado = nome_biblioteca_titulo(program_id);
    let lib_gerada = localizar_biblioteca_em(&dir_build_tmp, &nome_esperado).ok_or_else(|| {
        let _ = fs::remove_dir_all(&dir_build_tmp);
        format!(
            "O 3dsrecomp terminou, mas a biblioteca '{}' não foi encontrada na saída.",
            nome_esperado
        )
    })?;

    let nome_final = lib_gerada
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| nome_esperado.into());
    let destino_so = dir_jogo.join(&nome_final);
    let destino_so_tmp = dir_jogo.join(format!(".tmp_{}", nome_final.to_string_lossy()));

    fs::copy(&lib_gerada, &destino_so_tmp).map_err(|e| {
        let _ = fs::remove_dir_all(&dir_build_tmp);
        format!(
            "Falha ao copiar biblioteca recompilada para '{}': {e}",
            destino_so.display()
        )
    })?;
    fs::rename(&destino_so_tmp, &destino_so).map_err(|e| {
        let _ = fs::remove_file(&destino_so_tmp);
        let _ = fs::remove_dir_all(&dir_build_tmp);
        format!(
            "Falha ao finalizar biblioteca '{}': {e}",
            destino_so.display()
        )
    })?;

    let _ = fs::remove_dir_all(&dir_build_tmp);
    progresso(1.0, "Recompilação concluída! Jogo pronto para jogar.");
    Ok(destino_so)
}

pub(crate) fn localizar_biblioteca_em(dir: &Path, nome_preferido: &str) -> Option<PathBuf> {
    let preferido = dir.join(nome_preferido);
    if preferido.is_file() {
        return Some(preferido);
    }
    let entradas = fs::read_dir(dir).ok()?;
    for entrada in entradas.flatten() {
        let p = entrada.path();
        if !p.is_file() {
            continue;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if ext.eq_ignore_ascii_case("so")
            || ext.eq_ignore_ascii_case("dll")
            || ext.eq_ignore_ascii_case("dylib")
        {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analisa_linhas_compiled_n_of_m() {
        assert_eq!(analisar_linha_progresso_recomp("compiled 1 of 40"), Some((1, 40)));
        assert_eq!(
            analisar_linha_progresso_recomp("  compiled 20 of 40  "),
            Some((20, 40))
        );
        assert_eq!(analisar_linha_progresso_recomp("compiled 40 of 40"), Some((40, 40)));
        assert_eq!(analisar_linha_progresso_recomp("wrote 42 files, 38 MiB of C, 0 overrides"), None);
        assert_eq!(analisar_linha_progresso_recomp("compiled 0 of 0"), None);
    }

    #[test]
    fn instala_hints_em_pasta_temporaria() {
        let tmp = std::env::temp_dir().join(format!(
            "medarot_launcher_hints_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let caminho = instalar_hints_em(&tmp).unwrap();
        assert!(caminho.is_file());
        let texto = fs::read_to_string(&caminho).unwrap();
        assert!(texto.contains("00101BCD"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
