//! Leitura e gravação de `config.toml` do Medarot Port.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Configuração persistida em `dirs::config_dir()/medarot-port/config.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigJogo {
    /// Escala interna da GPU Vulkan (1 a 4, padrão 4).
    pub resolucao: u32,
    /// Filtro de apresentação (padrão "supersampling").
    pub filtro: String,
    /// Nitidez após supersampling (0.0 a 1.0, padrão 0.2).
    pub nitidez: f32,
    /// Disposição das telas (padrão "empilhado").
    pub layout: String,
    /// Volume do áudio (0.0 a 1.0, padrão 0.4).
    pub volume: f32,
    /// Interpolação para 60 FPS na GPU (padrão true).
    pub interpolar: bool,
    /// Iniciar em tela cheia quando suportado pelo host (padrão false).
    pub tela_cheia: bool,
    /// Endereço opcional da sala de rede UDS (`host:porta`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sala: Option<String>,
    /// Apelido opcional na sala de rede.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apelido: Option<String>,
    /// Dithering da tela de cima: desligado, leve, medio ou forte (o host lê e o launcher só preserva).
    pub dithering: String,
    /// Widescreen da tela de cima: desligado, 16:9 ou 21:9 (o host lê e o launcher só preserva).
    pub widescreen: String,
    /// Tecla que mostra/esconde o painel da tela de baixo (o host lê e o launcher só preserva).
    pub atalho_painel_tecla: String,
    /// Botão do controle que mostra/esconde o painel (o host lê e o launcher só preserva).
    pub atalho_painel_botao: String,
}

impl Default for ConfigJogo {
    fn default() -> Self {
        Self {
            resolucao: 4,
            filtro: "supersampling".to_owned(),
            nitidez: 0.2,
            layout: "empilhado".to_owned(),
            volume: 0.4,
            interpolar: true,
            tela_cheia: false,
            sala: None,
            apelido: None,
            dithering: "medio".to_owned(),
            widescreen: "16:9".to_owned(),
            atalho_painel_tecla: "Tab".to_owned(),
            atalho_painel_botao: "Start".to_owned(),
        }
    }
}

impl ConfigJogo {
    /// Normaliza os limites numéricos e campos opcionais vazios.
    pub fn normalizada(mut self) -> Self {
        self.resolucao = self.resolucao.clamp(1, 4);
        self.nitidez = self.nitidez.clamp(0.0, 1.0);
        self.volume = self.volume.clamp(0.0, 1.0);
        if self.filtro.trim().is_empty() {
            self.filtro = "supersampling".to_owned();
        }
        if self.layout.trim().is_empty() {
            self.layout = "empilhado".to_owned();
        }
        self.sala = self
            .sala
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.apelido = self
            .apelido
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self
    }
}

/// Retorna `dirs::config_dir()/medarot-port/config.toml`.
pub fn caminho_config_padrao() -> Result<PathBuf, String> {
    let base = dirs::config_dir()
        .ok_or_else(|| "Não foi possível localizar a pasta de configurações do usuário.".to_owned())?;
    Ok(base.join("medarot-port").join("config.toml"))
}

/// Grava `ConfigJogo` em formato TOML no caminho indicado.
pub fn salvar_config(caminho: &Path, config: &ConfigJogo) -> Result<(), String> {
    if let Some(pai) = caminho.parent() {
        fs::create_dir_all(pai).map_err(|e| {
            format!(
                "Não foi possível criar a pasta de configuração '{}': {e}",
                pai.display()
            )
        })?;
    }
    let texto = toml::to_string_pretty(config)
        .map_err(|e| format!("Falha ao gerar TOML de configuração: {e}"))?;
    fs::write(caminho, texto).map_err(|e| {
        format!(
            "Não foi possível gravar '{}': {e}",
            caminho.display()
        )
    })
}

/// Lê `config.toml` se existir; caso contrário cria um arquivo com os valores padrão e o devolve.
pub fn carregar_ou_criar_config(caminho: &Path) -> Result<ConfigJogo, String> {
    if !caminho.exists() {
        let padrao = ConfigJogo::default();
        salvar_config(caminho, &padrao)?;
        return Ok(padrao);
    }

    let conteudo = fs::read_to_string(caminho).map_err(|e| {
        format!(
            "Não foi possível ler o arquivo de configuração '{}': {e}",
            caminho.display()
        )
    })?;
    let lida: ConfigJogo = toml::from_str(&conteudo).map_err(|e| {
        format!(
            "Arquivo de configuração '{}' contém TOML inválido: {e}",
            caminho.display()
        )
    })?;
    Ok(lida.normalizada())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cria_padrao_e_rele_config_toml() {
        let dir = std::env::temp_dir().join(format!(
            "medarot_launcher_cfg_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let arq = dir.join("medarot-port").join("config.toml");

        // Gera quando não existe
        let cfg_inicial = carregar_ou_criar_config(&arq).unwrap();
        assert_eq!(cfg_inicial, ConfigJogo::default());
        assert!(arq.is_file());

        // Edita valores customizados (incluindo sala e apelido) e relê
        let custom = ConfigJogo {
            resolucao: 3,
            filtro: "nitido".to_owned(),
            nitidez: 0.35,
            layout: "unica".to_owned(),
            volume: 0.75,
            interpolar: false,
            tela_cheia: true,
            sala: Some("127.0.0.1:24873".to_owned()),
            apelido: Some("Ikki".to_owned()),
            dithering: "forte".to_owned(),
            widescreen: "21:9".to_owned(),
            atalho_painel_tecla: "F4".to_owned(),
            atalho_painel_botao: "Select".to_owned(),
        };
        salvar_config(&arq, &custom).unwrap();
        let relida = carregar_ou_criar_config(&arq).unwrap();
        assert_eq!(relida, custom);

        // Testa normalização de limites fora da faixa
        fs::write(&arq, "resolucao = 99\nnitidez = 2.0\nvolume = -1.0\nsala = \"   \"\n").unwrap();
        let norm = carregar_ou_criar_config(&arq).unwrap();
        assert_eq!(norm.resolucao, 4);
        assert_eq!(norm.nitidez, 1.0);
        assert_eq!(norm.volume, 0.0);
        assert_eq!(norm.sala, None);
        assert_eq!(norm.filtro, "supersampling");
        assert_eq!(norm.layout, "empilhado");
        assert!(norm.interpolar);
        assert!(!norm.tela_cheia);

        let _ = fs::remove_dir_all(&dir);
    }
}
