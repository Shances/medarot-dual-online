//! Leitura e gravação de `config.toml` do Medarot Port, compatível com o launcher (`ref_gpu/config_launcher.rs`).
//! Implementado sem dependências externas além da biblioteca padrão para compilar 100% offline.

use std::fs;
use std::path::{Path, PathBuf};

use zakuro_gpu::{ScreenFilter, ScreenLayout};

/// Configuração persistida em `dirs::config_dir()/medarot-port/config.toml`.
#[derive(Clone, Debug, PartialEq)]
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
    pub sala: Option<String>,
    /// Apelido opcional na sala de rede.
    pub apelido: Option<String>,
    /// Dithering ordenado (Bayer) na tela de cima, onde ficam os modelos 3D: "desligado", "leve" (32 níveis por canal),
    /// "medio" (16) ou "forte" (8). Padrão "medio".
    pub dithering: String,
    /// Widescreen da tela de cima: "desligado", "16:9" ou "21:9" (campo de visão maior no 3D, sem esticar). Padrão "16:9".
    pub widescreen: String,
    /// Tecla do teclado que mostra/esconde o painel da tela de baixo (padrão "Tab"; "nenhuma" desliga).
    pub atalho_painel_tecla: String,
    /// Botão do controle que mostra/esconde o painel (padrão "Start"; "nenhum" desliga).
    /// O botão escolhido deixa de chegar ao jogo.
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
    /// Normaliza os limites numéricos e campos opcionais vazios (mesma regra do launcher).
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
        self.dithering = dither_para_str(dither_nivel(&self.dithering)).to_owned();
        self.widescreen = widescreen_para_str(widescreen_nivel(&self.widescreen)).to_owned();
        if self.atalho_painel_tecla.trim().is_empty() {
            self.atalho_painel_tecla = "Tab".to_owned();
        }
        if self.atalho_painel_botao.trim().is_empty() {
            self.atalho_painel_botao = "Start".to_owned();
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

    /// Serializa em TOML idêntico ao formato gerado pelo launcher (`toml::to_string_pretty`).
    pub fn para_toml(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("resolucao = {}\n", self.resolucao));
        out.push_str(&format!("filtro = \"{}\"\n", escapar_toml(&self.filtro)));
        out.push_str(&format!("nitidez = {}\n", formatar_f32(self.nitidez)));
        out.push_str(&format!("layout = \"{}\"\n", escapar_toml(&self.layout)));
        out.push_str(&format!("volume = {}\n", formatar_f32(self.volume)));
        out.push_str(&format!("interpolar = {}\n", self.interpolar));
        out.push_str(&format!("tela_cheia = {}\n", self.tela_cheia));
        out.push_str(&format!("dithering = \"{}\"\n", escapar_toml(&self.dithering)));
        out.push_str(&format!("widescreen = \"{}\"\n", escapar_toml(&self.widescreen)));
        out.push_str(&format!("atalho_painel_tecla = \"{}\"\n", escapar_toml(&self.atalho_painel_tecla)));
        out.push_str(&format!("atalho_painel_botao = \"{}\"\n", escapar_toml(&self.atalho_painel_botao)));
        if let Some(sala) = &self.sala {
            out.push_str(&format!("sala = \"{}\"\n", escapar_toml(sala)));
        }
        if let Some(apelido) = &self.apelido {
            out.push_str(&format!("apelido = \"{}\"\n", escapar_toml(apelido)));
        }
        out
    }

    /// Lê `ConfigJogo` a partir de texto TOML; chaves ausentes usam `ConfigJogo::default()`.
    pub fn de_toml(texto: &str) -> Result<ConfigJogo, String> {
        let mut cfg = ConfigJogo::default();
        for (num_linha, linha_bruta) in texto.lines().enumerate() {
            let linha = remover_comentario(linha_bruta)?.trim();
            if linha.is_empty() {
                continue;
            }
            if linha.starts_with('[') {
                return Err(format!(
                    "linha {}: seção TOML inesperada: {linha}",
                    num_linha + 1
                ));
            }
            let Some((chave, valor)) = linha.split_once('=') else {
                return Err(format!(
                    "linha {}: esperado 'chave = valor', encontrado: {linha}",
                    num_linha + 1
                ));
            };
            let chave = chave.trim();
            let valor = valor.trim();
            if chave.is_empty() || valor.is_empty() {
                return Err(format!("linha {}: atribuição incompleta", num_linha + 1));
            }
            match chave {
                "resolucao" => {
                    let limpo = valor.replace('_', "");
                    let v: u32 = limpo.parse().map_err(|_| {
                        format!("linha {}: 'resolucao' inválido: {valor}", num_linha + 1)
                    })?;
                    cfg.resolucao = v;
                }
                "filtro" => {
                    cfg.filtro = ler_string_toml(valor, num_linha + 1)?;
                }
                "nitidez" => {
                    cfg.nitidez = ler_f32_toml(valor, "nitidez", num_linha + 1)?;
                }
                "layout" => {
                    cfg.layout = ler_string_toml(valor, num_linha + 1)?;
                }
                "volume" => {
                    cfg.volume = ler_f32_toml(valor, "volume", num_linha + 1)?;
                }
                "interpolar" => {
                    cfg.interpolar = ler_bool_toml(valor, "interpolar", num_linha + 1)?;
                }
                "tela_cheia" => {
                    cfg.tela_cheia = ler_bool_toml(valor, "tela_cheia", num_linha + 1)?;
                }
                "sala" => {
                    cfg.sala = Some(ler_string_toml(valor, num_linha + 1)?);
                }
                "apelido" => {
                    cfg.apelido = Some(ler_string_toml(valor, num_linha + 1)?);
                }
                "dithering" => {
                    cfg.dithering = ler_string_toml(valor, num_linha + 1)?;
                }
                "widescreen" => {
                    cfg.widescreen = ler_string_toml(valor, num_linha + 1)?;
                }
                "atalho_painel_tecla" => {
                    cfg.atalho_painel_tecla = ler_string_toml(valor, num_linha + 1)?;
                }
                "atalho_painel_botao" => {
                    cfg.atalho_painel_botao = ler_string_toml(valor, num_linha + 1)?;
                }
                _ => {
                    // Ignora chaves desconhecidas sem falhar (compatível com #[serde(default)] sem deny_unknown_fields),
                    // mas valida sintaxe básica do literal.
                    validar_literal_toml(valor, num_linha + 1)?;
                }
            }
        }
        Ok(cfg.normalizada())
    }
}

/// Nível do dithering (0 desligado, 1 leve, 2 médio, 3 forte) a partir do texto do `config.toml`; desconhecido = médio.
pub fn dither_nivel(texto: &str) -> u8 {
    match texto.trim().to_lowercase().as_str() {
        "desligado" | "nenhum" | "off" | "0" => 0,
        "leve" | "1" => 1,
        "forte" | "3" => 3,
        _ => 2,
    }
}

pub fn dither_para_str(nivel: u8) -> &'static str {
    match nivel {
        0 => "desligado",
        1 => "leve",
        3 => "forte",
        _ => "medio",
    }
}

/// Níveis de cor por canal de cada nível de dithering (0 = sem efeito).
pub fn dither_niveis_de_cor(nivel: u8) -> i32 {
    match nivel {
        1 => 32,
        2 => 16,
        3 => 8,
        _ => 0,
    }
}

/// Nível do widescreen (0 desligado, 1 = 16:9, 2 = 21:9) a partir do texto do `config.toml`; desconhecido = 16:9.
pub fn widescreen_nivel(texto: &str) -> u8 {
    match texto.trim().to_lowercase().as_str() {
        "desligado" | "nenhum" | "off" | "0" => 0,
        "21:9" | "2" => 2,
        _ => 1,
    }
}

pub fn widescreen_para_str(nivel: u8) -> &'static str {
    match nivel {
        0 => "desligado",
        2 => "21:9",
        _ => "16:9",
    }
}

/// Proporção da tela de cima de cada nível (None = 5:3 original).
pub fn widescreen_aspecto(nivel: u8) -> Option<f32> {
    match nivel {
        1 => Some(16.0 / 9.0),
        2 => Some(21.0 / 9.0),
        _ => None,
    }
}

/// nível mais próximo de uma proporção (para o menu a partir do `Config`)
pub fn widescreen_nivel_de_aspecto(aspecto: Option<f32>) -> u8 {
    match aspecto {
        None => 0,
        Some(a) if a >= 2.0 => 2,
        Some(_) => 1,
    }
}

/// Converte nome textual do filtro para `ScreenFilter`.
pub fn parse_filtro(texto: &str) -> Result<ScreenFilter, String> {
    match texto.trim().to_lowercase().as_str() {
        "nenhum" => Ok(ScreenFilter::Pixels),
        "suave" => Ok(ScreenFilter::Smooth),
        "nitido" | "nítido" => Ok(ScreenFilter::Sharp),
        "fxaa" => Ok(ScreenFilter::Fxaa),
        "supersampling" | "area" => Ok(ScreenFilter::Supersampling),
        outro => Err(format!(
            "filtro desconhecido: {outro} (esperado: nenhum, suave, nitido, fxaa, supersampling, area)"
        )),
    }
}

/// Nome canônico do `ScreenFilter` no `config.toml` do launcher.
pub fn filtro_para_str(filtro: ScreenFilter) -> &'static str {
    match filtro {
        ScreenFilter::Pixels => "nenhum",
        ScreenFilter::Smooth => "suave",
        ScreenFilter::Sharp => "nitido",
        ScreenFilter::Fxaa => "fxaa",
        ScreenFilter::Supersampling => "supersampling",
    }
}

/// Converte nome textual do layout para `ScreenLayout`.
pub fn parse_layout(texto: &str) -> Result<ScreenLayout, String> {
    match texto.trim().to_lowercase().as_str() {
        "empilhado" => Ok(ScreenLayout::Stacked),
        "lado-a-lado" | "lado a lado" => Ok(ScreenLayout::SideBySide),
        "topo-grande" | "topo grande" => Ok(ScreenLayout::LargeTop),
        "unica" | "única" => Ok(ScreenLayout::Single),
        outro => Err(format!(
            "layout desconhecido: {outro} (esperado: empilhado, lado-a-lado, topo-grande, unica)"
        )),
    }
}

/// Nome canônico do `ScreenLayout` no `config.toml` do launcher.
pub fn layout_para_str(layout: ScreenLayout) -> &'static str {
    match layout {
        ScreenLayout::Stacked => "empilhado",
        ScreenLayout::SideBySide => "lado-a-lado",
        ScreenLayout::LargeTop => "topo-grande",
        ScreenLayout::Single | ScreenLayout::TopOnly | ScreenLayout::BottomOnly => "unica",
    }
}

/// Retorna `dirs::config_dir()/medarot-port/config.toml` seguindo a convenção da plataforma:
/// - Linux/BSD: `$XDG_CONFIG_HOME/medarot-port/config.toml` ou `$HOME/.config/medarot-port/config.toml`
/// - Windows: `%APPDATA%\medarot-port\config.toml`
/// - macOS: `$HOME/Library/Application Support/medarot-port/config.toml`
pub fn caminho_config_padrao() -> Result<PathBuf, String> {
    let base = diretorio_config_sistema()
        .ok_or_else(|| "Não foi possível localizar a pasta de configurações do usuário.".to_owned())?;
    Ok(base.join("medarot-port").join("config.toml"))
}

fn diretorio_config_sistema() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            })
    }
}

/// Grava `ConfigJogo` em formato TOML no caminho indicado.
pub fn salvar_config(caminho: &Path, config: &ConfigJogo) -> Result<(), String> {
    if let Some(pai) = caminho.parent() {
        if !pai.as_os_str().is_empty() {
            fs::create_dir_all(pai).map_err(|e| {
                format!(
                    "Não foi possível criar a pasta de configuração '{}': {e}",
                    pai.display()
                )
            })?;
        }
    }
    let normalizado = config.clone().normalizada();
    let texto = normalizado.para_toml();
    fs::write(caminho, texto)
        .map_err(|e| format!("Não foi possível gravar '{}': {e}", caminho.display()))
}

/// Lê `config.toml` apenas se o arquivo existir; devolve `Ok(None)` quando ausente.
pub fn carregar_config_se_existir(caminho: &Path) -> Result<Option<ConfigJogo>, String> {
    if !caminho.exists() {
        return Ok(None);
    }
    let conteudo = fs::read_to_string(caminho).map_err(|e| {
        format!(
            "Não foi possível ler o arquivo de configuração '{}': {e}",
            caminho.display()
        )
    })?;
    let cfg = ConfigJogo::de_toml(&conteudo).map_err(|e| {
        format!(
            "Arquivo de configuração '{}' contém TOML inválido: {e}",
            caminho.display()
        )
    })?;
    Ok(Some(cfg))
}

/// Lê `config.toml` se existir; caso contrário cria um arquivo com os valores padrão e o devolve.
pub fn carregar_ou_criar_config(caminho: &Path) -> Result<ConfigJogo, String> {
    if let Some(cfg) = carregar_config_se_existir(caminho)? {
        return Ok(cfg);
    }
    let padrao = ConfigJogo::default();
    salvar_config(caminho, &padrao)?;
    Ok(padrao)
}

fn formatar_f32(v: f32) -> String {
    let arredondado = ((v as f64) * 10_000.0).round() / 10_000.0;
    let arredondado = if arredondado == -0.0 { 0.0 } else { arredondado };
    let mut s = format!("{arredondado}");
    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
        s.push_str(".0");
    }
    s
}

fn escapar_toml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn remover_comentario(linha: &str) -> Result<&str, String> {
    let mut em_aspas_duplas = false;
    let mut em_aspas_simples = false;
    let mut escape = false;
    for (idx, ch) in linha.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if em_aspas_duplas {
            if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                em_aspas_duplas = false;
            }
        } else if em_aspas_simples {
            if ch == '\'' {
                em_aspas_simples = false;
            }
        } else {
            match ch {
                '"' => em_aspas_duplas = true,
                '\'' => em_aspas_simples = true,
                '#' => return Ok(&linha[..idx]),
                _ => {}
            }
        }
    }
    if em_aspas_duplas || em_aspas_simples {
        return Err("string TOML não fechada".to_owned());
    }
    Ok(linha)
}

fn ler_string_toml(valor: &str, linha: usize) -> Result<String, String> {
    if let Some(interno) = valor.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(interno.len());
        let mut chars = interno.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(outro) => {
                        return Err(format!("linha {linha}: escape inválido \\{outro}"));
                    }
                    None => return Err(format!("linha {linha}: escape incompleto")),
                }
            } else if ch == '"' {
                return Err(format!("linha {linha}: aspas inesperadas no meio da string"));
            } else {
                out.push(ch);
            }
        }
        Ok(out)
    } else if let Some(interno) = valor.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        if interno.contains('\'') {
            return Err(format!("linha {linha}: apóstrofo inesperado na string literal"));
        }
        Ok(interno.to_owned())
    } else {
        Err(format!("linha {linha}: esperado texto entre aspas, recebido {valor}"))
    }
}

fn ler_f32_toml(valor: &str, campo: &str, linha: usize) -> Result<f32, String> {
    let limpo = valor.replace('_', "");
    let v: f32 = limpo
        .parse()
        .map_err(|_| format!("linha {linha}: '{campo}' espera número decimal, recebeu {valor}"))?;
    if !v.is_finite() {
        return Err(format!("linha {linha}: '{campo}' precisa ser finito"));
    }
    Ok(v)
}

fn ler_bool_toml(valor: &str, campo: &str, linha: usize) -> Result<bool, String> {
    match valor {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!(
            "linha {linha}: '{campo}' espera booleano (true/false), recebeu {valor}"
        )),
    }
}

fn validar_literal_toml(valor: &str, linha: usize) -> Result<(), String> {
    if valor.starts_with('"') || valor.starts_with('\'') {
        let _ = ler_string_toml(valor, linha)?;
        return Ok(());
    }
    if valor == "true" || valor == "false" {
        return Ok(());
    }
    if valor.replace('_', "").parse::<f64>().is_ok() {
        return Ok(());
    }
    Err(format!("linha {linha}: valor TOML inválido: {valor}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cria_padrao_e_rele_config_toml_compativel_launcher() {
        let dir = std::env::temp_dir().join(format!(
            "medarot_host_cfg_jogo_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let arq = dir.join("medarot-port").join("config.toml");

        assert_eq!(carregar_config_se_existir(&arq).unwrap(), None);

        let cfg_inicial = carregar_ou_criar_config(&arq).unwrap();
        assert_eq!(cfg_inicial, ConfigJogo::default());
        assert!(arq.is_file());

        let custom = ConfigJogo {
            resolucao: 3,
            filtro: "nitido".to_owned(),
            nitidez: 0.35,
            layout: "unica".to_owned(),
            volume: 0.75,
            interpolar: false,
            tela_cheia: true,
            sala: Some("127.0.0.1:24873".to_owned()),
            apelido: Some("Ikki \"Medafighter\"".to_owned()),
            dithering: "forte".to_owned(),
            widescreen: "21:9".to_owned(),
            atalho_painel_tecla: "F4".to_owned(),
            atalho_painel_botao: "Select".to_owned(),
        };
        salvar_config(&arq, &custom).unwrap();
        let relida = carregar_ou_criar_config(&arq).unwrap();
        assert_eq!(relida, custom);

        // Normalização de limites fora da faixa e comentários
        fs::write(
            &arq,
            "# configuração manual\nresolucao = 99 # acima do limite\nnitidez = 2.0\nvolume = -1.0\nsala = \"   \"\nchave_extra = 42\n",
        )
        .unwrap();
        let norm = carregar_ou_criar_config(&arq).unwrap();
        assert_eq!(norm.resolucao, 4);
        assert_eq!(norm.nitidez, 1.0);
        assert_eq!(norm.volume, 0.0);
        assert_eq!(norm.sala, None);
        assert_eq!(norm.apelido, None);
        assert_eq!(norm.filtro, "supersampling");
        assert_eq!(norm.layout, "empilhado");
        assert!(norm.interpolar);
        assert!(!norm.tela_cheia);

        // TOML malformado retorna erro
        fs::write(&arq, "resolucao = \"texto\"\n").unwrap();
        assert!(carregar_config_se_existir(&arq).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dithering_do_config_ida_e_volta() {
        assert_eq!(dither_nivel("desligado"), 0);
        assert_eq!(dither_nivel("Leve"), 1);
        assert_eq!(dither_nivel("medio"), 2);
        assert_eq!(dither_nivel("forte"), 3);
        assert_eq!(dither_nivel("qualquer coisa"), 2);
        assert_eq!(dither_niveis_de_cor(0), 0);
        assert_eq!(dither_niveis_de_cor(3), 8);
        let cfg = ConfigJogo { dithering: "leve".into(), ..ConfigJogo::default() };
        let lido = ConfigJogo::de_toml(&cfg.para_toml()).unwrap();
        assert_eq!(lido.dithering, "leve");
        // arquivo antigo sem a chave: padrão médio
        assert_eq!(ConfigJogo::de_toml("resolucao = 2\n").unwrap().dithering, "medio");
    }
}
