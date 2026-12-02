//! Verificação da pasta de dados do jogo, montagem pura de argumentos e execução do `medarot-host`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::recomp::{
    localizar_biblioteca_em, nome_biblioteca_titulo, procurar_ao_lado_do_launcher, procurar_no_path,
};

const PROGRAM_ID_KUWAGATA: u64 = 0x0004_0000_0009_F000;

/// Caminhos resolvidos dos arquivos necessários para iniciar o `medarot-host`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaminhosJogo {
    pub so: PathBuf,
    pub code: PathBuf,
    pub romfs: PathBuf,
    pub save: PathBuf,
}

/// Retorna `dirs::data_dir()/medarot-port`.
pub fn diretorio_dados_medarot() -> Result<PathBuf, String> {
    let base = dirs::data_dir()
        .ok_or_else(|| "Não foi possível localizar a pasta de dados do usuário.".to_owned())?;
    Ok(base.join("medarot-port"))
}

/// Verifica se `dir_dados_base/jogo` contém `exefs/`, `romfs/`, `code_decompressed.bin` e a biblioteca `.so`.
pub fn verificar_dados_prontos(dir_dados_base: &Path) -> Option<CaminhosJogo> {
    let dir_jogo = dir_dados_base.join("jogo");
    let exefs = dir_jogo.join("exefs");
    let romfs = dir_jogo.join("romfs");
    let code = dir_jogo.join("code_decompressed.bin");

    if !exefs.is_dir() || !romfs.is_dir() || !code.is_file() {
        return None;
    }

    let nome_padrao = nome_biblioteca_titulo(PROGRAM_ID_KUWAGATA);
    let so = localizar_biblioteca_em(&dir_jogo, &nome_padrao)
        .or_else(|| localizar_biblioteca_em(&dir_jogo, "000400000009F000.so"))?;

    Some(CaminhosJogo {
        so,
        code,
        romfs,
        save: dir_dados_base.join("save"),
    })
}

/// Monta os argumentos de linha de comando para o `medarot-host` de forma pura e determinística.
/// Resolução, filtro, nitidez, layout, volume, interpolação, tela cheia, sala e apelido NÃO vão como
/// flags: o host os lê do `config.toml` (`--config`), que o menu do Esc também grava. Uma flag explícita
/// venceria o arquivo e as escolhas do jogador não voltariam na abertura seguinte.
pub fn montar_argumentos_host(caminhos: &CaminhosJogo, caminho_config: &Path) -> Vec<String> {
    vec![
        "--so".to_owned(),
        caminhos.so.to_string_lossy().into_owned(),
        "--code".to_owned(),
        caminhos.code.to_string_lossy().into_owned(),
        "--romfs".to_owned(),
        caminhos.romfs.to_string_lossy().into_owned(),
        "--save".to_owned(),
        caminhos.save.to_string_lossy().into_owned(),
        "--quadros".to_owned(),
        "100000000".to_owned(),
        "--vulkan".to_owned(),
        "--ajustar".to_owned(),
        "--som".to_owned(),
        "--janela-gpu".to_owned(),
        "--escala".to_owned(),
        "2".to_owned(),
        "--config".to_owned(),
        caminho_config.to_string_lossy().into_owned(),
    ]
}

/// Procura o executável `medarot-host` ao lado do launcher ou no `PATH`.
pub fn localizar_medarot_host() -> Option<PathBuf> {
    procurar_ao_lado_do_launcher("medarot-host").or_else(|| procurar_no_path("medarot-host"))
}

/// Inicia o processo `medarot-host` com os argumentos derivados da configuração.
pub fn iniciar_medarot_host(
    bin_host: &Path,
    caminhos: &CaminhosJogo,
    caminho_config: &Path,
) -> Result<(), String> {
    fs::create_dir_all(&caminhos.save).map_err(|e| {
        format!(
            "Não foi possível criar a pasta de salvamento '{}': {e}",
            caminhos.save.display()
        )
    })?;

    let args = montar_argumentos_host(caminhos, caminho_config);
    iniciar_com_argumentos(bin_host, &args)
}

/// Igual a `iniciar_medarot_host`, com argumentos a mais no fim (sala, poke e rota do lobby online).
pub fn iniciar_medarot_host_com_extras(
    bin_host: &Path,
    caminhos: &CaminhosJogo,
    caminho_config: &Path,
    extras: &[String],
) -> Result<(), String> {
    fs::create_dir_all(&caminhos.save).map_err(|e| {
        format!(
            "Não foi possível criar a pasta de salvamento '{}': {e}",
            caminhos.save.display()
        )
    })?;
    let mut args = montar_argumentos_host(caminhos, caminho_config);
    args.extend(extras.iter().cloned());
    iniciar_com_argumentos(bin_host, &args)
}

/// Modo de desenvolvimento: um script próprio (por exemplo `jogar_gpu.sh`) abre o jogo; recebe só os argumentos extras.
pub fn iniciar_comando_externo(comando: &Path, extras: &[String]) -> Result<(), String> {
    iniciar_com_argumentos(comando, extras)
}

fn iniciar_com_argumentos(bin_host: &Path, args: &[String]) -> Result<(), String> {
    Command::new(bin_host)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            format!(
                "Não foi possível iniciar o jogo ('{}'): {e}",
                bin_host.display()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caminhos_exemplo() -> CaminhosJogo {
        CaminhosJogo {
            so: PathBuf::from("/dados/medarot-port/jogo/000400000009F000.so"),
            code: PathBuf::from("/dados/medarot-port/jogo/code_decompressed.bin"),
            romfs: PathBuf::from("/dados/medarot-port/jogo/romfs"),
            save: PathBuf::from("/dados/medarot-port/save"),
        }
    }

    #[test]
    fn argumentos_levam_so_caminhos_e_config() {
        let caminhos = caminhos_exemplo();
        let cfg = PathBuf::from("/home/u/.config/medarot-port/config.toml");
        let args = montar_argumentos_host(&caminhos, &cfg);
        assert_eq!(args[..8], [
            "--so", "/dados/medarot-port/jogo/000400000009F000.so",
            "--code", "/dados/medarot-port/jogo/code_decompressed.bin",
            "--romfs", "/dados/medarot-port/jogo/romfs",
            "--save", "/dados/medarot-port/save",
        ]);
        assert!(args.windows(2).any(|w| w == ["--config", "/home/u/.config/medarot-port/config.toml"]));
        assert!(args.iter().any(|a| a == "--janela-gpu"));
    }

    #[test]
    fn argumentos_nao_fixam_o_que_o_menu_grava() {
        // se estas flags fossem passadas, venceriam o config.toml e a escolha do jogador se perderia
        let args = montar_argumentos_host(&caminhos_exemplo(), Path::new("/c.toml"));
        for proibida in ["--resolucao", "--filtro", "--nitidez", "--layout", "--volume", "--interpolar", "--tela-cheia", "--sala", "--apelido"] {
            assert!(!args.iter().any(|a| a == proibida), "{proibida} não deve ir como flag");
        }
    }

    #[test]
    fn verifica_dados_prontos_exige_todos_os_quatro_itens() {
        let tmp = std::env::temp_dir().join(format!(
            "medarot_launcher_pronto_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let jogo = tmp.join("jogo");
        fs::create_dir_all(jogo.join("exefs")).unwrap();
        fs::create_dir_all(jogo.join("romfs")).unwrap();
        fs::write(jogo.join("code_decompressed.bin"), b"codigo").unwrap();

        // Falta o .so -> desabilitado
        assert!(verificar_dados_prontos(&tmp).is_none());

        // Com o .so -> habilitado
        fs::write(jogo.join("000400000009F000.so"), b"elf").unwrap();
        let pronto = verificar_dados_prontos(&tmp).expect("deve estar pronto");
        assert_eq!(pronto.save, tmp.join("save"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
