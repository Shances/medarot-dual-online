//! Menu de opções interno da janela GPU (aberto/fechado com `Esc`), navegação por teclado e mouse,
//! persistência automática em `config.toml` e renderização unificada (Vulkan `Overlay` + RGBA em CPU).

use std::path::PathBuf;

use zakuro_gpu::{ScreenFilter, ScreenLayout};

use crate::config::Config;
use crate::config_jogo::{
    filtro_para_str, layout_para_str, salvar_config, ConfigJogo,
};
use crate::fonte_menu::{
    amostrar_glifo, atlas, largura_texto, uv_char, ALTURA_GLIFO, ATLAS_H, ATLAS_W, AVANCO_GLIFO,
    CHAR_SETA_DIR, CHAR_SETA_ESQ, LARGURA_GLIFO,
};
use crate::painel::Retangulo;

pub const TOTAL_ITENS: usize = 15;

pub const TEXTURA_MENU_BRANCA: u64 = 0x4D45_4E55_0001;
pub const TEXTURA_MENU_FONTE_NITIDA: u64 = 0x4D45_4E55_0002;
pub const TEXTURA_MENU_FONTE_SUAVE: u64 = 0x4D45_4E55_0003;

/// Os 15 itens do menu na ordem especificada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemMenu {
    ResolucaoInterna = 0,
    Filtro = 1,
    Nitidez = 2,
    Dithering = 3,
    Layout = 4,
    Widescreen = 5,
    Miniatura = 6,
    Interpolacao = 7,
    Volume = 8,
    TelaCheia = 9,
    Apelido = 10,
    JogarOnline = 11,
    JogarOnlineLiberado = 12,
    VoltarAoJogo = 13,
    SairDoJogo = 14,
}

impl ItemMenu {
    pub const TODOS: [ItemMenu; TOTAL_ITENS] = [
        ItemMenu::ResolucaoInterna,
        ItemMenu::Filtro,
        ItemMenu::Nitidez,
        ItemMenu::Dithering,
        ItemMenu::Layout,
        ItemMenu::Widescreen,
        ItemMenu::Miniatura,
        ItemMenu::Interpolacao,
        ItemMenu::Volume,
        ItemMenu::TelaCheia,
        ItemMenu::Apelido,
        ItemMenu::JogarOnline,
        ItemMenu::JogarOnlineLiberado,
        ItemMenu::VoltarAoJogo,
        ItemMenu::SairDoJogo,
    ];

    pub fn de_indice(idx: usize) -> ItemMenu {
        Self::TODOS[idx.min(TOTAL_ITENS - 1)]
    }

    pub fn rotulo(self) -> &'static str {
        match self {
            ItemMenu::ResolucaoInterna => "Resolução interna",
            ItemMenu::Filtro => "Filtro",
            ItemMenu::Nitidez => "Nitidez",
            ItemMenu::Dithering => "Dithering (modelos 3D)",
            ItemMenu::Layout => "Layout",
            ItemMenu::Widescreen => "Widescreen (tela de cima)",
            ItemMenu::Miniatura => "Miniatura da tela de baixo",
            ItemMenu::Interpolacao => "Interpolação 60 FPS",
            ItemMenu::Volume => "Volume",
            ItemMenu::TelaCheia => "Tela cheia",
            ItemMenu::Apelido => "Apelido (seu nome online)",
            ItemMenu::JogarOnline => "Jogar online com o meu save",
            ItemMenu::JogarOnlineLiberado => "Jogar online com todas as peças liberadas",
            ItemMenu::VoltarAoJogo => "Voltar ao jogo",
            ItemMenu::SairDoJogo => "Sair do jogo",
        }
    }

    pub fn vale_na_proxima_abertura(self) -> bool {
        false
    }

    pub fn eh_acao(self) -> bool {
        matches!(self, ItemMenu::JogarOnline | ItemMenu::JogarOnlineLiberado | ItemMenu::VoltarAoJogo | ItemMenu::SairDoJogo)
    }
}

/// Teclas lógicas aceitas pelo menu (já traduzidas do teclado/controle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeclaMenu {
    Cima,
    Baixo,
    Esquerda,
    Direita,
    Confirmar,
    Voltar,
}

/// Resultado de uma interação com o menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EfeitoMenu {
    Nenhum,
    /// Mudança aplicável imediatamente ao vivo (filtro, nitidez, layout, miniatura, volume, tela cheia).
    MudouAoVivo,
    /// Mudança que só vale na próxima abertura (resolução interna, interpolação 60 FPS), já gravada na config.
    MudouReinicio,
    /// O menu foi fechado (volta ao jogo).
    Fechou,
    /// O jogador confirmou "Sim, sair" no diálogo de confirmação.
    SairConfirmado,
    /// Pediu "Jogar online": liga a sala e troca o botão Story pelo 通信対戦, sem reiniciar.
    JogarOnline,
    /// Igual, mas num save separado com todas as peças liberadas (o progresso do jogador não é tocado).
    JogarOnlineLiberado,
}

pub const FILTROS_ORDEM: [ScreenFilter; 5] = [
    ScreenFilter::Pixels,
    ScreenFilter::Smooth,
    ScreenFilter::Sharp,
    ScreenFilter::Fxaa,
    ScreenFilter::Supersampling,
];

pub const LAYOUTS_ORDEM: [ScreenLayout; 4] = [
    ScreenLayout::Stacked,
    ScreenLayout::SideBySide,
    ScreenLayout::LargeTop,
    ScreenLayout::Single,
];

pub fn nome_filtro_pt(f: ScreenFilter) -> &'static str {
    match f {
        ScreenFilter::Pixels => "nenhum",
        ScreenFilter::Smooth => "suave",
        ScreenFilter::Sharp => "nítido",
        ScreenFilter::Fxaa => "fxaa",
        ScreenFilter::Supersampling => "supersampling",
    }
}

pub fn nome_layout_pt(l: ScreenLayout) -> &'static str {
    match l {
        ScreenLayout::Stacked => "empilhado",
        ScreenLayout::SideBySide => "lado a lado",
        ScreenLayout::LargeTop => "topo grande",
        ScreenLayout::Single | ScreenLayout::TopOnly | ScreenLayout::BottomOnly => "única",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValoresMenu {
    pub resolucao: u32,
    pub filtro: ScreenFilter,
    pub nitidez: f32,
    pub layout: ScreenLayout,
    pub miniatura: bool,
    pub interpolar: bool,
    pub volume: f32,
    pub tela_cheia: bool,
    /// dithering da tela de cima: 0 desligado, 1 leve, 2 médio, 3 forte
    pub dithering: u8,
    /// widescreen da tela de cima: 0 desligado, 1 = 16:9, 2 = 21:9
    pub widescreen: u8,
    pub sala: Option<String>,
    pub apelido: Option<String>,
    /// atalhos do painel: o menu só os preserva ao gravar o config.toml (edição pelo arquivo)
    pub atalho_painel_tecla: String,
    pub atalho_painel_botao: String,
    /// Valores com que a sessão atual iniciou (para destacar pendência de reinício).
    pub resolucao_ativa: u32,
    pub interpolar_ativo: bool,
}

impl ValoresMenu {
    pub fn de_config(config: &Config, miniatura: bool) -> Self {
        let layout_menu = match config.layout {
            ScreenLayout::TopOnly | ScreenLayout::BottomOnly => ScreenLayout::Single,
            outro => outro,
        };
        Self {
            resolucao: config.resolution.clamp(1, 4),
            filtro: config.filter,
            nitidez: arredondar_passo(config.sharpness.clamp(0.0, 1.0), 10.0),
            layout: layout_menu,
            miniatura,
            interpolar: config.interpolate,
            volume: config.volume.clamp(0.0, 1.0),
            tela_cheia: config.fullscreen,
            dithering: config.dithering.min(3),
            widescreen: crate::config_jogo::widescreen_nivel_de_aspecto(config.widescreen),
            sala: config.sala.clone(),
            apelido: config.apelido_config.clone(),
            atalho_painel_tecla: config.atalho_painel_tecla.clone(),
            atalho_painel_botao: config.atalho_painel_botao.clone(),
            resolucao_ativa: config.resolution.clamp(1, 4),
            interpolar_ativo: config.interpolate,
        }
    }

    pub fn para_config_jogo(&self) -> ConfigJogo {
        ConfigJogo {
            resolucao: self.resolucao.clamp(1, 4),
            filtro: filtro_para_str(self.filtro).to_owned(),
            nitidez: arredondar_passo(self.nitidez.clamp(0.0, 1.0), 10.0),
            layout: layout_para_str(self.layout).to_owned(),
            volume: arredondar_passo(self.volume.clamp(0.0, 1.0), 100.0),
            interpolar: self.interpolar,
            tela_cheia: self.tela_cheia,
            dithering: crate::config_jogo::dither_para_str(self.dithering).to_owned(),
            widescreen: crate::config_jogo::widescreen_para_str(self.widescreen).to_owned(),
            sala: self.sala.clone(),
            apelido: self.apelido.clone(),
            atalho_painel_tecla: self.atalho_painel_tecla.clone(),
            atalho_painel_botao: self.atalho_painel_botao.clone(),
        }
        .normalizada()
    }
}

fn arredondar_passo(v: f32, mult: f32) -> f32 {
    ((v * mult).round() / mult).clamp(0.0, 1.0)
}

#[derive(Debug, Clone)]
pub struct MenuOpcoes {
    pub aberto: bool,
    pub selecionado: usize,
    pub confirmando_saida: bool,
    pub sair_selecionado_sim: bool,
    pub valores: ValoresMenu,
    pub caminho_config: Option<PathBuf>,
    pub ultimo_erro_salvar: Option<String>,
    /// texto sendo digitado no item Apelido (None = não está editando)
    pub editando_apelido: Option<String>,
}

impl MenuOpcoes {
    pub fn de_config(config: &Config, miniatura: bool) -> Self {
        let mut menu = Self {
            aberto: false,
            selecionado: 0,
            confirmando_saida: false,
            sair_selecionado_sim: false,
            valores: ValoresMenu::de_config(config, miniatura),
            caminho_config: config.config_path.clone(),
            ultimo_erro_salvar: None,
            editando_apelido: None,
        };
        if let Some(k) = config.menu_item {
            menu.selecionar(k);
        }
        menu
    }

    pub fn selecionar(&mut self, idx: usize) {
        self.selecionado = idx.min(TOTAL_ITENS - 1);
    }

    pub fn item_atual(&self) -> ItemMenu {
        ItemMenu::de_indice(self.selecionado)
    }

    /// Tecla `Esc`: abre quando fechado, cancela confirmação de saída se aberta, ou fecha o menu.
    pub fn pressionar_esc(&mut self) -> EfeitoMenu {
        if self.editando_apelido.is_some() {
            self.editando_apelido = None;
            return EfeitoMenu::Nenhum;
        }
        if !self.aberto {
            self.aberto = true;
            self.confirmando_saida = false;
            self.sair_selecionado_sim = false;
            return EfeitoMenu::Nenhum;
        }
        if self.confirmando_saida {
            self.confirmando_saida = false;
            self.sair_selecionado_sim = false;
            return EfeitoMenu::Nenhum;
        }
        self.aberto = false;
        EfeitoMenu::Fechou
    }

    /// Apelido atual mostrado e usado (o configurado, ou "Jogador").
    pub fn apelido_atual(&self) -> String {
        crate::apelido::nome_para_o_jogo(self.valores.apelido.as_deref().unwrap_or(""))
    }

    /// Começa a digitar o apelido (parte do texto atual).
    pub fn iniciar_edicao_apelido(&mut self) {
        self.editando_apelido = Some(self.apelido_atual());
    }

    /// Digita texto no apelido; ignora o que o jogo não consegue mostrar e passa de 9 caracteres.
    pub fn digitar_apelido(&mut self, texto: &str) {
        if let Some(buf) = &mut self.editando_apelido {
            for c in texto.chars().filter(|c| crate::apelido::caractere_valido(*c)) {
                if buf.chars().count() < crate::apelido::MAX_CARACTERES {
                    buf.push(c);
                }
            }
        }
    }

    pub fn apagar_apelido(&mut self) {
        if let Some(buf) = &mut self.editando_apelido {
            buf.pop();
        }
    }

    /// Enter: grava o apelido no config.toml e avisa a thread do jogo para aplicá-lo (save, memória e sala).
    pub fn confirmar_apelido(&mut self) -> EfeitoMenu {
        let Some(buf) = self.editando_apelido.take() else { return EfeitoMenu::Nenhum };
        let nome = crate::apelido::nome_para_o_jogo(&buf);
        self.valores.apelido = Some(nome);
        self.salvar_se_configurado();
        APELIDO_MUDOU.store(true, std::sync::atomic::Ordering::Relaxed);
        EfeitoMenu::MudouAoVivo
    }

    /// Processa uma tecla enquanto o menu está aberto.
    pub fn tecla(&mut self, tecla: TeclaMenu) -> EfeitoMenu {
        if !self.aberto {
            return EfeitoMenu::Nenhum;
        }
        if self.confirmando_saida {
            return match tecla {
                TeclaMenu::Esquerda => {
                    self.sair_selecionado_sim = false;
                    EfeitoMenu::Nenhum
                }
                TeclaMenu::Direita => {
                    self.sair_selecionado_sim = true;
                    EfeitoMenu::Nenhum
                }
                TeclaMenu::Cima | TeclaMenu::Baixo => {
                    self.sair_selecionado_sim = !self.sair_selecionado_sim;
                    EfeitoMenu::Nenhum
                }
                TeclaMenu::Voltar => {
                    self.confirmando_saida = false;
                    self.sair_selecionado_sim = false;
                    EfeitoMenu::Nenhum
                }
                TeclaMenu::Confirmar => {
                    if self.sair_selecionado_sim {
                        EfeitoMenu::SairConfirmado
                    } else {
                        self.confirmando_saida = false;
                        EfeitoMenu::Nenhum
                    }
                }
            };
        }

        match tecla {
            TeclaMenu::Cima => {
                self.selecionado = if self.selecionado == 0 {
                    TOTAL_ITENS - 1
                } else {
                    self.selecionado - 1
                };
                EfeitoMenu::Nenhum
            }
            TeclaMenu::Baixo => {
                self.selecionado = (self.selecionado + 1) % TOTAL_ITENS;
                EfeitoMenu::Nenhum
            }
            TeclaMenu::Esquerda => self.ajustar_item(self.item_atual(), -1, false),
            TeclaMenu::Direita => self.ajustar_item(self.item_atual(), 1, false),
            TeclaMenu::Confirmar => match self.item_atual() {
                ItemMenu::Apelido => {
                    self.iniciar_edicao_apelido();
                    EfeitoMenu::Nenhum
                }
                ItemMenu::JogarOnline => {
                    self.aberto = false;
                    EfeitoMenu::JogarOnline
                }
                ItemMenu::JogarOnlineLiberado => {
                    self.aberto = false;
                    EfeitoMenu::JogarOnlineLiberado
                }
                ItemMenu::VoltarAoJogo => {
                    self.aberto = false;
                    EfeitoMenu::Fechou
                }
                ItemMenu::SairDoJogo => {
                    self.confirmando_saida = true;
                    self.sair_selecionado_sim = false;
                    EfeitoMenu::Nenhum
                }
                ItemMenu::ResolucaoInterna
                | ItemMenu::Filtro
                | ItemMenu::Dithering
                | ItemMenu::Widescreen
                | ItemMenu::Layout
                | ItemMenu::Miniatura
                | ItemMenu::Interpolacao
                | ItemMenu::TelaCheia => self.ajustar_item(self.item_atual(), 1, true),
                ItemMenu::Nitidez | ItemMenu::Volume => EfeitoMenu::Nenhum,
            },
            TeclaMenu::Voltar => {
                self.aberto = false;
                EfeitoMenu::Fechou
            }
        }
    }

    /// Ajusta um item em `direcao` (-1 ou +1). `ciclico_resolucao` permite ciclar 4x -> 1x no Enter/clique.
    pub fn ajustar_item(&mut self, item: ItemMenu, direcao: i32, ciclico_resolucao: bool) -> EfeitoMenu {
        let antes = self.valores.clone();
        match item {
            ItemMenu::ResolucaoInterna => {
                if ciclico_resolucao && direcao > 0 {
                    self.valores.resolucao = (self.valores.resolucao % 4) + 1;
                } else {
                    self.valores.resolucao = (self.valores.resolucao as i32 + direcao).clamp(1, 4) as u32;
                }
            }
            ItemMenu::Filtro => {
                let pos = FILTROS_ORDEM
                    .iter()
                    .position(|&f| f == self.valores.filtro)
                    .unwrap_or(0) as i32;
                let n = FILTROS_ORDEM.len() as i32;
                self.valores.filtro = FILTROS_ORDEM[(pos + direcao).rem_euclid(n) as usize];
            }
            ItemMenu::Nitidez => {
                let dec = (self.valores.nitidez * 10.0).round() as i32;
                let novo = (dec + direcao).clamp(0, 10);
                self.valores.nitidez = novo as f32 / 10.0;
            }
            ItemMenu::Dithering => {
                self.valores.dithering = (self.valores.dithering as i32 + direcao).rem_euclid(4) as u8;
            }
            ItemMenu::Widescreen => {
                self.valores.widescreen = (self.valores.widescreen as i32 + direcao).rem_euclid(3) as u8;
            }
            ItemMenu::Layout => {
                let pos = LAYOUTS_ORDEM
                    .iter()
                    .position(|&l| l == self.valores.layout)
                    .unwrap_or(0) as i32;
                let n = LAYOUTS_ORDEM.len() as i32;
                self.valores.layout = LAYOUTS_ORDEM[(pos + direcao).rem_euclid(n) as usize];
            }
            ItemMenu::Miniatura => {
                self.valores.miniatura = !self.valores.miniatura;
            }
            ItemMenu::Interpolacao => {
                self.valores.interpolar = !self.valores.interpolar;
            }
            ItemMenu::Volume => {
                let passo5 = (self.valores.volume * 20.0).round() as i32;
                let novo = (passo5 + direcao).clamp(0, 20);
                self.valores.volume = novo as f32 / 20.0;
            }
            ItemMenu::TelaCheia => {
                self.valores.tela_cheia = !self.valores.tela_cheia;
            }
            ItemMenu::Apelido | ItemMenu::JogarOnline | ItemMenu::JogarOnlineLiberado | ItemMenu::VoltarAoJogo | ItemMenu::SairDoJogo => return EfeitoMenu::Nenhum,
        }

        if self.valores == antes {
            return EfeitoMenu::Nenhum;
        }

        // Miniatura da tela de baixo é estado de apresentação ao vivo; os demais também persistem em config.toml.
        if item != ItemMenu::Miniatura {
            self.salvar_se_configurado();
        }

        if item.vale_na_proxima_abertura() {
            EfeitoMenu::MudouReinicio
        } else {
            EfeitoMenu::MudouAoVivo
        }
    }

    /// Grava `config.toml` se `caminho_config` estiver definido.
    pub fn salvar_se_configurado(&mut self) {
        let Some(ref caminho) = self.caminho_config else {
            return;
        };
        let cfg = self.valores.para_config_jogo();
        match salvar_config(caminho, &cfg) {
            Ok(()) => self.ultimo_erro_salvar = None,
            Err(e) => {
                crate::warn!("menu: falha ao gravar config: {e}");
                self.ultimo_erro_salvar = Some(e);
            }
        }
    }

    /// Atualiza seleção ao mover o cursor na janela de tamanho `(w, h)`.
    pub fn mover_mouse(&mut self, px: f32, py: f32, w: u32, h: u32) {
        if !self.aberto {
            return;
        }
        let geo = GeometriaMenu::calcular(w, h);
        if self.confirmando_saida {
            if geo.botao_nao.contem(px, py) {
                self.sair_selecionado_sim = false;
            } else if geo.botao_sim.contem(px, py) {
                self.sair_selecionado_sim = true;
            }
            return;
        }
        for (i, linha) in geo.linhas.iter().enumerate() {
            if linha.contem(px, py) {
                self.selecionado = i;
                break;
            }
        }
    }

    /// Clique esquerdo do mouse em `(px, py)` na janela `(w, h)`.
    pub fn clicar_mouse(&mut self, px: f32, py: f32, w: u32, h: u32) -> EfeitoMenu {
        if !self.aberto {
            return EfeitoMenu::Nenhum;
        }
        let geo = GeometriaMenu::calcular(w, h);
        if self.confirmando_saida {
            if geo.botao_sim.contem(px, py) {
                return EfeitoMenu::SairConfirmado;
            }
            if geo.botao_nao.contem(px, py) || !geo.caixa_confirmacao.contem(px, py) {
                self.confirmando_saida = false;
                self.sair_selecionado_sim = false;
            }
            return EfeitoMenu::Nenhum;
        }

        for (i, linha) in geo.linhas.iter().enumerate() {
            if !linha.contem(px, py) {
                continue;
            }
            self.selecionado = i;
            let item = ItemMenu::de_indice(i);
            if item == ItemMenu::Apelido {
                if self.editando_apelido.is_some() {
                    return self.confirmar_apelido();
                }
                self.iniciar_edicao_apelido();
                return EfeitoMenu::Nenhum;
            }
            if item == ItemMenu::JogarOnline {
                self.aberto = false;
                return EfeitoMenu::JogarOnline;
            }
            if item == ItemMenu::JogarOnlineLiberado {
                self.aberto = false;
                return EfeitoMenu::JogarOnlineLiberado;
            }
            if item == ItemMenu::VoltarAoJogo {
                self.aberto = false;
                return EfeitoMenu::Fechou;
            }
            if item == ItemMenu::SairDoJogo {
                self.confirmando_saida = true;
                self.sair_selecionado_sim = false;
                return EfeitoMenu::Nenhum;
            }
            if geo.seta_esq[i].contem(px, py) {
                return self.ajustar_item(item, -1, false);
            }
            if geo.seta_dir[i].contem(px, py) {
                return self.ajustar_item(item, 1, false);
            }
            if matches!(item, ItemMenu::Nitidez | ItemMenu::Volume) && geo.barra_slider[i].contem(px, py) {
                let b = geo.barra_slider[i];
                let t = ((px - b.x) / b.largura.max(1.0)).clamp(0.0, 1.0);
                let antes = self.valores.clone();
                if item == ItemMenu::Nitidez {
                    self.valores.nitidez = arredondar_passo(t, 10.0);
                } else {
                    self.valores.volume = arredondar_passo(t, 20.0);
                }
                if self.valores != antes {
                    self.salvar_se_configurado();
                    return EfeitoMenu::MudouAoVivo;
                }
                return EfeitoMenu::Nenhum;
            }
            // Clique sobre o restante da linha: alterna booleanos ou avança seletores
            return match item {
                ItemMenu::Nitidez => self.ajustar_item(item, 1, false),
                ItemMenu::Volume => self.ajustar_item(item, 1, false),
                _ => self.ajustar_item(item, 1, true),
            };
        }
        EfeitoMenu::Nenhum
    }

    /// Texto formatado do valor atual de cada item.
    pub fn texto_valor(&self, item: ItemMenu) -> String {
        match item {
            ItemMenu::ResolucaoInterna => format!("{}x", self.valores.resolucao),
            ItemMenu::Filtro => nome_filtro_pt(self.valores.filtro).to_owned(),
            ItemMenu::Nitidez => {
                let dec = (self.valores.nitidez * 10.0).round() as u32;
                format!("{},{dec}", dec / 10).replacen(
                    &format!("{},{dec}", dec / 10),
                    &format!("{},{}", dec / 10, dec % 10),
                    1,
                )
            }
            ItemMenu::Dithering => match self.valores.dithering {
                0 => "desligado",
                1 => "leve",
                3 => "forte",
                _ => "médio",
            }
            .to_owned(),
            ItemMenu::Widescreen => crate::config_jogo::widescreen_para_str(self.valores.widescreen).to_owned(),
            ItemMenu::Layout => nome_layout_pt(self.valores.layout).to_owned(),
            ItemMenu::Miniatura => {
                if self.valores.miniatura { "ligada" } else { "desligada" }.to_owned()
            }
            ItemMenu::Interpolacao => {
                if self.valores.interpolar { "ligada" } else { "desligada" }.to_owned()
            }
            ItemMenu::Volume => format!("{}%", (self.valores.volume * 100.0).round() as u32),
            ItemMenu::TelaCheia => {
                if self.valores.tela_cheia { "ligada" } else { "desligada" }.to_owned()
            }
            ItemMenu::Apelido => match &self.editando_apelido {
                Some(buf) => format!("{buf}_"),
                None => self.apelido_atual(),
            },
            ItemMenu::JogarOnline | ItemMenu::JogarOnlineLiberado | ItemMenu::VoltarAoJogo | ItemMenu::SairDoJogo => String::new(),
        }
    }

    fn seta_ativa(&self, item: ItemMenu, direcao: i32) -> bool {
        match item {
            ItemMenu::ResolucaoInterna => {
                if direcao < 0 { self.valores.resolucao > 1 } else { self.valores.resolucao < 4 }
            }
            ItemMenu::Nitidez => {
                let d = (self.valores.nitidez * 10.0).round() as i32;
                if direcao < 0 { d > 0 } else { d < 10 }
            }
            ItemMenu::Volume => {
                let p = (self.valores.volume * 20.0).round() as i32;
                if direcao < 0 { p > 0 } else { p < 20 }
            }
            ItemMenu::Apelido | ItemMenu::JogarOnline | ItemMenu::JogarOnlineLiberado | ItemMenu::VoltarAoJogo | ItemMenu::SairDoJogo => false,
            _ => true,
        }
    }
}

/// Estado compartilhado entre a janela `winit` e a thread do emulador (`src/run.rs`).
pub struct EstadoMenuGpu {
    pub menu: MenuOpcoes,
    pub filtro_pendente: Option<(ScreenFilter, bool)>,
    pub nitidez_pendente: Option<f32>,
    pub dithering_pendente: Option<u8>,
    /// widescreen (nível 0 a 2) a aplicar ao vivo na thread do emulador
    pub widescreen_pendente: Option<u8>,
    /// resolução interna (1 a 4) a aplicar ao vivo na thread do emulador
    pub resolucao_pendente: Option<u32>,
    /// interpolação 60 FPS a aplicar ao vivo
    pub interpolar_pendente: Option<bool>,
    pub volume_pendente: Option<f32>,
    pub texturas_enviadas: bool,
    pub auto_aberto: bool,
    /// tamanho atual da janela (a janela atualiza, o emulador desenha)
    pub tamanho: (u32, u32),
}

impl EstadoMenuGpu {
    pub fn novo(config: &Config, miniatura: bool) -> Self {
        Self {
            menu: MenuOpcoes::de_config(config, miniatura),
            filtro_pendente: None,
            nitidez_pendente: None,
            dithering_pendente: None,
            widescreen_pendente: None,
            resolucao_pendente: None,
            interpolar_pendente: None,
            volume_pendente: None,
            texturas_enviadas: false,
            auto_aberto: false,
            tamanho: (1, 1),
        }
    }
}

/// Geometria calculada da janela `(w, h)` compartilhada entre desenho e clique do mouse.
#[derive(Debug, Clone)]
pub struct GeometriaMenu {
    pub escala: f32,
    pub cartao: Retangulo,
    pub cabecalho: Retangulo,
    pub rodape: Retangulo,
    pub linhas: [Retangulo; TOTAL_ITENS],
    pub seta_esq: [Retangulo; TOTAL_ITENS],
    pub area_valor: [Retangulo; TOTAL_ITENS],
    pub seta_dir: [Retangulo; TOTAL_ITENS],
    pub barra_slider: [Retangulo; TOTAL_ITENS],
    pub caixa_confirmacao: Retangulo,
    pub botao_nao: Retangulo,
    pub botao_sim: Retangulo,
}

impl GeometriaMenu {
    pub fn calcular(w: u32, h: u32) -> Self {
        let wf = w.max(1) as f32;
        let hf = h.max(1) as f32;
        let base_w = 640.0f32;
        let base_h = 556.0f32;
        // maior escala inteira (3, 2, 1) que cabe na janela com folga; senão, fração
        let cabe = |k: f32| base_w * k <= wf * 0.97 && base_h * k <= hf * 0.97;
        let s = if cabe(3.0) {
            3.0
        } else if cabe(2.0) {
            2.0
        } else if cabe(1.0) {
            1.0
        } else {
            (wf * 0.95 / base_w).min(hf * 0.95 / base_h).max(0.45)
        };

        let cw = (base_w * s).round();
        let ch = (base_h * s).round();
        let cx = ((wf - cw) * 0.5).round();
        let cy = ((hf - ch) * 0.5).round();
        let cartao = Retangulo { x: cx, y: cy, largura: cw, altura: ch };

        let alt_cab = (46.0 * s).round();
        let cabecalho = Retangulo { x: cx, y: cy, largura: cw, altura: alt_cab };

        let alt_rod = (32.0 * s).round();
        let rodape = Retangulo { x: cx, y: cy + ch - alt_rod, largura: cw, altura: alt_rod };

        let pad_x = (18.0 * s).round();
        let larg_linha = cw - 2.0 * pad_x;
        let alt_linha = (28.0 * s).round();
        let gap_linha = (2.0 * s).round();
        let sep_acoes = (10.0 * s).round();
        let y_ini = cy + alt_cab + (8.0 * s).round();

        let vazio = Retangulo { x: 0.0, y: 0.0, largura: 0.0, altura: 0.0 };
        let mut linhas = [vazio; TOTAL_ITENS];
        let mut seta_esq = [vazio; TOTAL_ITENS];
        let mut area_valor = [vazio; TOTAL_ITENS];
        let mut seta_dir = [vazio; TOTAL_ITENS];
        let mut barra_slider = [vazio; TOTAL_ITENS];

        let larg_ctrl = (212.0 * s).round();
        let larg_seta = (26.0 * s).round();

        for i in 0..TOTAL_ITENS {
            let extra = if i >= 10 { sep_acoes } else { 0.0 };
            let ry = y_ini + (i as f32) * (alt_linha + gap_linha) + extra;
            linhas[i] = Retangulo {
                x: cx + pad_x,
                y: ry,
                largura: larg_linha,
                altura: alt_linha,
            };
            if !ItemMenu::de_indice(i).eh_acao() {
                let vx = cx + cw - pad_x - larg_ctrl;
                seta_esq[i] = Retangulo { x: vx, y: ry, largura: larg_seta, altura: alt_linha };
                seta_dir[i] = Retangulo {
                    x: vx + larg_ctrl - larg_seta,
                    y: ry,
                    largura: larg_seta,
                    altura: alt_linha,
                };
                let av = Retangulo {
                    x: vx + larg_seta,
                    y: ry,
                    largura: larg_ctrl - 2.0 * larg_seta,
                    altura: alt_linha,
                };
                area_valor[i] = av;
                barra_slider[i] = Retangulo {
                    x: av.x + (6.0 * s).round(),
                    y: ry + (9.0 * s).round(),
                    largura: (88.0 * s).round(),
                    altura: alt_linha - (18.0 * s).round(),
                };
            }
        }

        let mw = (380.0 * s).round();
        let mh = (146.0 * s).round();
        let mx = ((wf - mw) * 0.5).round();
        let my = ((hf - mh) * 0.5).round();
        let caixa_confirmacao = Retangulo { x: mx, y: my, largura: mw, altura: mh };
        let bw = (152.0 * s).round();
        let bh = (34.0 * s).round();
        let by = my + mh - bh - (18.0 * s).round();
        let botao_nao = Retangulo { x: mx + (26.0 * s).round(), y: by, largura: bw, altura: bh };
        let botao_sim = Retangulo { x: mx + mw - (26.0 * s).round() - bw, y: by, largura: bw, altura: bh };

        Self {
            escala: s,
            cartao,
            cabecalho,
            rodape,
            linhas,
            seta_esq,
            area_valor,
            seta_dir,
            barra_slider,
            caixa_confirmacao,
            botao_nao,
            botao_sim,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RetMenu {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub cor: [u8; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct GlifoMenu {
    pub ch: char,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub cor: [u8; 4],
}

#[derive(Default)]
pub struct CenaMenu {
    pub escala: f32,
    pub rets_fundo: Vec<RetMenu>,
    pub glifos_fundo: Vec<GlifoMenu>,
    pub rets_modal: Vec<RetMenu>,
    pub glifos_modal: Vec<GlifoMenu>,
}

fn empurrar_borda(out: &mut Vec<RetMenu>, r: Retangulo, esp: f32, cor: [u8; 4]) {
    let e = esp.max(1.0);
    out.push(RetMenu { x: r.x, y: r.y, w: r.largura, h: e, cor });
    out.push(RetMenu { x: r.x, y: r.y + r.altura - e, w: r.largura, h: e, cor });
    out.push(RetMenu { x: r.x, y: r.y + e, w: e, h: (r.altura - 2.0 * e).max(0.0), cor });
    out.push(RetMenu { x: r.x + r.largura - e, y: r.y + e, w: e, h: (r.altura - 2.0 * e).max(0.0), cor });
}

fn empurrar_texto(out: &mut Vec<GlifoMenu>, texto: &str, x: f32, y: f32, escala: f32, cor: [u8; 4]) {
    let gw = LARGURA_GLIFO as f32 * escala;
    let gh = ALTURA_GLIFO as f32 * escala;
    let av = AVANCO_GLIFO * escala;
    for (i, ch) in texto.chars().enumerate() {
        if ch == ' ' {
            continue;
        }
        out.push(GlifoMenu {
            ch,
            x: x + i as f32 * av,
            y,
            w: gw,
            h: gh,
            cor,
        });
    }
}

/// Monta os retângulos e glifos do menu para qualquer dimensão `(w, h)`.
pub fn montar_cena(menu: &MenuOpcoes, w: u32, h: u32) -> CenaMenu {
    if !menu.aberto || w == 0 || h == 0 {
        return CenaMenu::default();
    }
    let geo = GeometriaMenu::calcular(w, h);
    let s = geo.escala;
    let gh = ALTURA_GLIFO as f32 * s;
    let mut cena = CenaMenu { escala: s, ..Default::default() };
    let rf = &mut cena.rets_fundo;
    let gf = &mut cena.glifos_fundo;

    // Fundo semitransparente sobre o jogo inteiro
    rf.push(RetMenu { x: 0.0, y: 0.0, w: w as f32, h: h as f32, cor: [4, 10, 22, 182] });

    // Sombra e corpo do cartão principal
    let c = geo.cartao;
    rf.push(RetMenu { x: c.x + 6.0 * s, y: c.y + 8.0 * s, w: c.largura, h: c.altura, cor: [0, 0, 0, 125] });
    rf.push(RetMenu { x: c.x, y: c.y, w: c.largura, h: c.altura, cor: [10, 22, 42, 242] });

    // Cabeçalho
    let cab = geo.cabecalho;
    rf.push(RetMenu { x: cab.x, y: cab.y, w: cab.largura, h: cab.altura, cor: [16, 38, 70, 255] });
    rf.push(RetMenu {
        x: cab.x,
        y: cab.y + cab.altura - (2.0 * s).max(1.0),
        w: cab.largura,
        h: (2.0 * s).max(1.0),
        cor: [40, 200, 255, 255],
    });
    let esc_titulo = s * 1.15;
    let y_tit = cab.y + (cab.altura - ALTURA_GLIFO as f32 * esc_titulo) * 0.5;
    empurrar_texto(gf, "OPÇÕES DO JOGO", cab.x + 18.0 * s, y_tit, esc_titulo, [255, 255, 255, 255]);

    let dica_esc = "[Esc] Voltar";
    let larg_dica = largura_texto(dica_esc, s);
    empurrar_texto(
        gf,
        dica_esc,
        cab.x + cab.largura - 18.0 * s - larg_dica,
        cab.y + (cab.altura - gh) * 0.5,
        s,
        [130, 210, 250, 255],
    );

    // Divisor antes das ações finais
    let y_div = geo.linhas[8].y - 5.0 * s;
    rf.push(RetMenu {
        x: geo.linhas[8].x,
        y: y_div,
        w: geo.linhas[8].largura,
        h: (1.0 * s).max(1.0),
        cor: [45, 85, 130, 180],
    });

    // Linhas dos 10 itens
    for i in 0..TOTAL_ITENS {
        let item = ItemMenu::de_indice(i);
        let r = geo.linhas[i];
        let sel = menu.selecionado == i && !menu.confirmando_saida;

        if sel {
            let cor_fundo = if item == ItemMenu::SairDoJogo {
                [85, 34, 34, 238]
            } else {
                [26, 76, 126, 238]
            };
            let cor_barra = if item == ItemMenu::SairDoJogo {
                [255, 120, 45, 255]
            } else {
                [45, 215, 255, 255]
            };
            rf.push(RetMenu { x: r.x, y: r.y, w: r.largura, h: r.altura, cor: cor_fundo });
            rf.push(RetMenu { x: r.x, y: r.y, w: (4.0 * s).max(2.0), h: r.altura, cor: cor_barra });
        } else if i % 2 == 1 {
            rf.push(RetMenu { x: r.x, y: r.y, w: r.largura, h: r.altura, cor: [15, 30, 56, 165] });
        }

        let ty = r.y + (r.altura - gh) * 0.5;
        let cor_rotulo = if item == ItemMenu::SairDoJogo {
            if sel { [255, 215, 195, 255] } else { [255, 165, 145, 255] }
        } else if sel {
            [255, 255, 255, 255]
        } else {
            [215, 230, 245, 255]
        };

        if item.eh_acao() {
            let rot = item.rotulo();
            let lx = r.x + (r.largura - largura_texto(rot, s)) * 0.5;
            empurrar_texto(gf, rot, lx, ty, s, cor_rotulo);
            continue;
        }

        let rx_texto = r.x + 12.0 * s;
        empurrar_texto(gf, item.rotulo(), rx_texto, ty, s, cor_rotulo);

        // Marcação explícita para opções que só valem na próxima abertura
        if item.vale_na_proxima_abertura() {
            let alterado = match item {
                ItemMenu::ResolucaoInterna => menu.valores.resolucao != menu.valores.resolucao_ativa,
                ItemMenu::Interpolacao => menu.valores.interpolar != menu.valores.interpolar_ativo,
                _ => false,
            };
            let tag = "vale na próxima abertura";
            let esc_tag = s * 0.82;
            let tw_tag = largura_texto(tag, esc_tag);
            let th_tag = ALTURA_GLIFO as f32 * esc_tag;
            let bx = rx_texto + largura_texto(item.rotulo(), s) + 8.0 * s;
            let bw_tag = tw_tag + 10.0 * s;
            let bh_tag = (th_tag + 4.0 * s).min(r.altura - 4.0 * s);
            let by = r.y + (r.altura - bh_tag) * 0.5;
            let tag_ret = Retangulo { x: bx, y: by, largura: bw_tag, altura: bh_tag };
            let fundo_tag = if alterado { [92, 62, 10, 245] } else { [54, 40, 14, 215] };
            rf.push(RetMenu { x: tag_ret.x, y: tag_ret.y, w: tag_ret.largura, h: tag_ret.altura, cor: fundo_tag });
            if alterado {
                empurrar_borda(rf, tag_ret, (1.0 * s).max(1.0), [255, 195, 55, 255]);
            }
            empurrar_texto(
                gf,
                tag,
                bx + 5.0 * s,
                r.y + (r.altura - th_tag) * 0.5,
                esc_tag,
                if alterado { [255, 225, 110, 255] } else { [240, 195, 95, 245] },
            );
        }

        // Setas ◄ e ►
        let se = geo.seta_esq[i];
        let sd = geo.seta_dir[i];
        let cor_se = if menu.seta_ativa(item, -1) {
            if sel { [80, 225, 255, 255] } else { [120, 185, 230, 240] }
        } else {
            [70, 90, 115, 160]
        };
        let cor_sd = if menu.seta_ativa(item, 1) {
            if sel { [80, 225, 255, 255] } else { [120, 185, 230, 240] }
        } else {
            [70, 90, 115, 160]
        };
        let gw = LARGURA_GLIFO as f32 * s;
        empurrar_texto(gf, &CHAR_SETA_ESQ.to_string(), se.x + (se.largura - gw) * 0.5, ty, s, cor_se);
        empurrar_texto(gf, &CHAR_SETA_DIR.to_string(), sd.x + (sd.largura - gw) * 0.5, ty, s, cor_sd);

        // Valor central (com barra deslizante para Nitidez e Volume)
        let av = geo.area_valor[i];
        let val_str = menu.texto_valor(item);
        if matches!(item, ItemMenu::Nitidez | ItemMenu::Volume) {
            let b = geo.barra_slider[i];
            let frac = if item == ItemMenu::Nitidez {
                menu.valores.nitidez.clamp(0.0, 1.0)
            } else {
                menu.valores.volume.clamp(0.0, 1.0)
            };
            rf.push(RetMenu { x: b.x, y: b.y, w: b.largura, h: b.altura, cor: [28, 48, 74, 235] });
            if frac > 0.0 {
                rf.push(RetMenu {
                    x: b.x,
                    y: b.y,
                    w: b.largura * frac,
                    h: b.altura,
                    cor: [45, 205, 255, 255],
                });
            }
            let vx_txt = b.x + b.largura + 8.0 * s;
            empurrar_texto(gf, &val_str, vx_txt, ty, s, [255, 245, 210, 255]);
        } else {
            let cor_val = match item {
                ItemMenu::Dithering if menu.valores.dithering == 0 => [170, 185, 205, 255],
                ItemMenu::Widescreen if menu.valores.widescreen == 0 => [170, 185, 205, 255],
                ItemMenu::Miniatura if !menu.valores.miniatura => [170, 185, 205, 255],
                ItemMenu::Interpolacao if !menu.valores.interpolar => [170, 185, 205, 255],
                ItemMenu::TelaCheia if !menu.valores.tela_cheia => [170, 185, 205, 255],
                _ => [110, 235, 255, 255],
            };
            let vx_txt = av.x + (av.largura - largura_texto(&val_str, s)) * 0.5;
            empurrar_texto(gf, &val_str, vx_txt, ty, s, cor_val);
        }
    }

    // Rodapé
    let rod = geo.rodape;
    rf.push(RetMenu { x: rod.x, y: rod.y, w: rod.largura, h: rod.altura, cor: [12, 28, 52, 255] });
    rf.push(RetMenu {
        x: rod.x,
        y: rod.y,
        w: rod.largura,
        h: (1.0 * s).max(1.0),
        cor: [40, 90, 140, 210],
    });
    let esc_rod = s * 0.88;
    let gh_rod = ALTURA_GLIFO as f32 * esc_rod;
    let (msg_rod, cor_rod) = if let Some(ref err) = menu.ultimo_erro_salvar {
        (err.as_str(), [255, 120, 110, 255])
    } else {
        (
            "Setas/Mouse: navegar e ajustar • Enter/X: confirmar • Esc/Z: voltar",
            [165, 198, 225, 255],
        )
    };
    let rx_rod = rod.x + (rod.largura - largura_texto(msg_rod, esc_rod)).max(16.0 * s) * 0.5;
    empurrar_texto(gf, msg_rod, rx_rod, rod.y + (rod.altura - gh_rod) * 0.5, esc_rod, cor_rod);

    empurrar_borda(rf, c, (2.0 * s).max(1.0), [55, 175, 235, 240]);

    // Modal de confirmação "Sair do jogo?"
    if menu.confirmando_saida {
        let rm = &mut cena.rets_modal;
        let gm = &mut cena.glifos_modal;
        rm.push(RetMenu { x: 0.0, y: 0.0, w: w as f32, h: h as f32, cor: [3, 8, 18, 185] });

        let cx_mod = geo.caixa_confirmacao;
        rm.push(RetMenu {
            x: cx_mod.x + 5.0 * s,
            y: cx_mod.y + 6.0 * s,
            w: cx_mod.largura,
            h: cx_mod.altura,
            cor: [0, 0, 0, 150],
        });
        rm.push(RetMenu {
            x: cx_mod.x,
            y: cx_mod.y,
            w: cx_mod.largura,
            h: cx_mod.altura,
            cor: [14, 26, 48, 250],
        });
        empurrar_borda(rm, cx_mod, (2.0 * s).max(1.0), [255, 150, 45, 255]);

        let tit = "SAIR DO JOGO?";
        let esc_t = s * 1.1;
        empurrar_texto(
            gm,
            tit,
            cx_mod.x + (cx_mod.largura - largura_texto(tit, esc_t)) * 0.5,
            cx_mod.y + 18.0 * s,
            esc_t,
            [255, 205, 85, 255],
        );

        let sub = "Deseja encerrar a sessão atual?";
        empurrar_texto(
            gm,
            sub,
            cx_mod.x + (cx_mod.largura - largura_texto(sub, s)) * 0.5,
            cx_mod.y + 52.0 * s,
            s,
            [225, 235, 245, 255],
        );

        let bn = geo.botao_nao;
        let bs = geo.botao_sim;
        let sel_sim = menu.sair_selecionado_sim;

        let cor_bn = if !sel_sim { [30, 95, 155, 250] } else { [22, 42, 68, 235] };
        let cor_bs = if sel_sim { [205, 52, 42, 250] } else { [52, 28, 34, 235] };
        rm.push(RetMenu { x: bn.x, y: bn.y, w: bn.largura, h: bn.altura, cor: cor_bn });
        rm.push(RetMenu { x: bs.x, y: bs.y, w: bs.largura, h: bs.altura, cor: cor_bs });
        empurrar_borda(
            rm,
            bn,
            (2.0 * s).max(1.0),
            if !sel_sim { [70, 215, 255, 255] } else { [65, 100, 140, 200] },
        );
        empurrar_borda(
            rm,
            bs,
            (2.0 * s).max(1.0),
            if sel_sim { [255, 165, 95, 255] } else { [130, 70, 70, 200] },
        );

        let txt_nao = "Não, voltar";
        let txt_sim = "Sim, sair";
        empurrar_texto(
            gm,
            txt_nao,
            bn.x + (bn.largura - largura_texto(txt_nao, s)) * 0.5,
            bn.y + (bn.altura - gh) * 0.5,
            s,
            [255, 255, 255, 255],
        );
        empurrar_texto(
            gm,
            txt_sim,
            bs.x + (bs.largura - largura_texto(txt_sim, s)) * 0.5,
            bs.y + (bs.altura - gh) * 0.5,
            s,
            [255, 255, 255, 255],
        );
    }

    cena
}

/// Compõe o menu em uma imagem RGBA linear/sRGB em CPU (`--dump-apresentado` e `--capturas`).
pub fn desenhar_rgba(img: &mut [u8], w: u32, h: u32, menu: &MenuOpcoes) {
    if !menu.aberto || w == 0 || h == 0 {
        return;
    }
    let cena = montar_cena(menu, w, h);
    let suave = cena.escala < 1.0;
    desenhar_rets_rgba(img, w, h, &cena.rets_fundo);
    desenhar_glifos_rgba(img, w, h, &cena.glifos_fundo, suave);
    if !cena.rets_modal.is_empty() {
        desenhar_rets_rgba(img, w, h, &cena.rets_modal);
        desenhar_glifos_rgba(img, w, h, &cena.glifos_modal, suave);
    }
}

fn desenhar_rets_rgba(img: &mut [u8], w: u32, h: u32, rets: &[RetMenu]) {
    for r in rets {
        let x0 = (r.x.round().max(0.0) as u32).min(w);
        let y0 = (r.y.round().max(0.0) as u32).min(h);
        let x1 = ((r.x + r.w).round().max(0.0) as u32).min(w);
        let y1 = ((r.y + r.h).round().max(0.0) as u32).min(h);
        let a = r.cor[3] as f32 / 255.0;
        if a <= 0.0 {
            continue;
        }
        let inv = 1.0 - a;
        let rc = [r.cor[0] as f32 * a, r.cor[1] as f32 * a, r.cor[2] as f32 * a];
        for y in y0..y1 {
            let base_y = y * w;
            for x in x0..x1 {
                let d = ((base_y + x) * 4) as usize;
                img[d] = (img[d] as f32 * inv + rc[0]).round() as u8;
                img[d + 1] = (img[d + 1] as f32 * inv + rc[1]).round() as u8;
                img[d + 2] = (img[d + 2] as f32 * inv + rc[2]).round() as u8;
                img[d + 3] = 255;
            }
        }
    }
}

fn desenhar_glifos_rgba(img: &mut [u8], w: u32, h: u32, glifos: &[GlifoMenu], suave: bool) {
    for g in glifos {
        if g.w <= 0.0 || g.h <= 0.0 {
            continue;
        }
        let x0 = (g.x.floor().max(0.0) as u32).min(w);
        let y0 = (g.y.floor().max(0.0) as u32).min(h);
        let x1 = ((g.x + g.w).ceil().max(0.0) as u32).min(w);
        let y1 = ((g.y + g.h).ceil().max(0.0) as u32).min(h);
        let a_cor = g.cor[3] as f32 / 255.0;
        for py in y0..y1 {
            let v = ((py as f32 + 0.5) - g.y) / g.h;
            if !(0.0..1.0).contains(&v) {
                continue;
            }
            for px in x0..x1 {
                let u = ((px as f32 + 0.5) - g.x) / g.w;
                if !(0.0..1.0).contains(&u) {
                    continue;
                }
                let cob = amostrar_glifo(g.ch, u, v, suave);
                if cob <= 0.01 {
                    continue;
                }
                let a = (a_cor * cob).clamp(0.0, 1.0);
                let d = ((py * w + px) * 4) as usize;
                for c in 0..3 {
                    img[d + c] = (img[d + c] as f32 * (1.0 - a) + g.cor[c] as f32 * a).round() as u8;
                }
                img[d + 3] = 255;
            }
        }
    }
}

/// Acrescenta as texturas (na primeira vez) e malhas do menu a um `zakuro_gpu::Overlay` existente.
pub fn acrescentar_ao_overlay(
    ov: &mut zakuro_gpu::Overlay,
    estado: &mut EstadoMenuGpu,
    w: u32,
    h: u32,
) {
    if !estado.menu.aberto || w == 0 || h == 0 {
        return;
    }
    if !estado.texturas_enviadas {
        estado.texturas_enviadas = true;
        let at = atlas();
        ov.textures.push(zakuro_gpu::OverlayTexture {
            id: TEXTURA_MENU_BRANCA,
            offset: None,
            size: [1, 1],
            pixels: vec![255, 255, 255, 255],
            linear: false,
        });
        ov.textures.push(zakuro_gpu::OverlayTexture {
            id: TEXTURA_MENU_FONTE_NITIDA,
            offset: None,
            size: [ATLAS_W, ATLAS_H],
            pixels: at.pixels.clone(),
            linear: false,
        });
        ov.textures.push(zakuro_gpu::OverlayTexture {
            id: TEXTURA_MENU_FONTE_SUAVE,
            offset: None,
            size: [ATLAS_W, ATLAS_H],
            pixels: at.pixels.clone(),
            linear: true,
        });
    }

    let cena = montar_cena(&estado.menu, w, h);
    let clip = [0, 0, w, h];
    let tex_fonte = if cena.escala < 1.0 {
        TEXTURA_MENU_FONTE_SUAVE
    } else {
        TEXTURA_MENU_FONTE_NITIDA
    };

    if let Some(m) = malha_rets(&cena.rets_fundo, clip) {
        ov.meshes.push(m);
    }
    if let Some(m) = malha_glifos(&cena.glifos_fundo, tex_fonte, clip) {
        ov.meshes.push(m);
    }
    if !cena.rets_modal.is_empty() {
        if let Some(m) = malha_rets(&cena.rets_modal, clip) {
            ov.meshes.push(m);
        }
        if let Some(m) = malha_glifos(&cena.glifos_modal, tex_fonte, clip) {
            ov.meshes.push(m);
        }
    }
}

fn premult(cor: [u8; 4]) -> [u8; 4] {
    let a = cor[3] as u32;
    [
        (cor[0] as u32 * a / 255) as u8,
        (cor[1] as u32 * a / 255) as u8,
        (cor[2] as u32 * a / 255) as u8,
        cor[3],
    ]
}

fn malha_rets(rets: &[RetMenu], clip: [u32; 4]) -> Option<zakuro_gpu::OverlayMesh> {
    if rets.is_empty() {
        return None;
    }
    let mut vertices = Vec::with_capacity(rets.len() * 4);
    let mut indices = Vec::with_capacity(rets.len() * 6);
    for r in rets {
        let cor = premult(r.cor);
        let b = vertices.len() as u32;
        for (x, y) in [(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)] {
            vertices.push(zakuro_gpu::OverlayVertex {
                position: [x, y],
                uv: [0.5, 0.5],
                color: cor,
            });
        }
        indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    Some(zakuro_gpu::OverlayMesh {
        texture: TEXTURA_MENU_BRANCA,
        clip,
        vertices,
        indices,
    })
}

fn malha_glifos(
    glifos: &[GlifoMenu],
    texture: u64,
    clip: [u32; 4],
) -> Option<zakuro_gpu::OverlayMesh> {
    if glifos.is_empty() {
        return None;
    }
    let mut vertices = Vec::with_capacity(glifos.len() * 4);
    let mut indices = Vec::with_capacity(glifos.len() * 6);
    for g in glifos {
        let cor = premult(g.cor);
        let [u0, v0, u1, v1] = uv_char(g.ch);
        let b = vertices.len() as u32;
        vertices.push(zakuro_gpu::OverlayVertex { position: [g.x, g.y], uv: [u0, v0], color: cor });
        vertices.push(zakuro_gpu::OverlayVertex { position: [g.x + g.w, g.y], uv: [u1, v0], color: cor });
        vertices.push(zakuro_gpu::OverlayVertex { position: [g.x + g.w, g.y + g.h], uv: [u1, v1], color: cor });
        vertices.push(zakuro_gpu::OverlayVertex { position: [g.x, g.y + g.h], uv: [u0, v1], color: cor });
        indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    Some(zakuro_gpu::OverlayMesh {
        texture,
        clip,
        vertices,
        indices,
    })
}

#[cfg(test)]
mod testes {
    use super::*;

    fn base() -> Vec<String> {
        ["--so", "x.so", "--code", "x.bin", "--romfs", "x"].iter().map(|s| s.to_string()).collect()
    }

    fn cfg() -> Config {
        Config::parse(base()).expect("config padrão")
    }

    #[test]
    fn esc_abre_e_fecha() {
        let mut m = MenuOpcoes::de_config(&cfg(), true);
        assert!(!m.aberto);
        assert_eq!(m.pressionar_esc(), EfeitoMenu::Nenhum);
        assert!(m.aberto);
        assert_eq!(m.pressionar_esc(), EfeitoMenu::Fechou);
        assert!(!m.aberto);
    }

    #[test]
    fn navegacao_dá_a_volta() {
        let mut m = MenuOpcoes::de_config(&cfg(), true);
        m.pressionar_esc();
        m.tecla(TeclaMenu::Cima);
        assert_eq!(m.selecionado, TOTAL_ITENS - 1);
        m.tecla(TeclaMenu::Baixo);
        assert_eq!(m.selecionado, 0);
    }

    #[test]
    fn fechado_ignora_teclas() {
        let mut m = MenuOpcoes::de_config(&cfg(), true);
        assert_eq!(m.tecla(TeclaMenu::Baixo), EfeitoMenu::Nenhum);
        assert_eq!(m.selecionado, 0);
    }

    #[test]
    fn nitidez_respeita_limites() {
        let mut m = MenuOpcoes::de_config(&cfg(), true);
        m.pressionar_esc();
        m.selecionar(2);
        for _ in 0..30 {
            m.tecla(TeclaMenu::Direita);
        }
        assert!((m.valores.nitidez - 1.0).abs() < 1e-6);
        for _ in 0..30 {
            m.tecla(TeclaMenu::Esquerda);
        }
        assert!(m.valores.nitidez.abs() < 1e-6);
    }

    #[test]
    fn resolucao_e_interpolacao_valem_ao_vivo() {
        // 02/12/2026: nenhuma opção espera a próxima abertura; o efeito é MudouAoVivo e a thread do jogo aplica
        assert!(!ItemMenu::ResolucaoInterna.vale_na_proxima_abertura());
        assert!(!ItemMenu::Interpolacao.vale_na_proxima_abertura());
        let mut m = MenuOpcoes::de_config(&cfg(), true);
        m.pressionar_esc();
        m.selecionar(0);
        let antes = m.valores.resolucao;
        let efeito = m.tecla(TeclaMenu::Esquerda);
        assert!(matches!(efeito, EfeitoMenu::MudouAoVivo | EfeitoMenu::Nenhum));
        assert!(m.valores.resolucao != antes || antes == 1);
    }

    #[test]
    fn sair_pede_confirmacao() {
        let mut m = MenuOpcoes::de_config(&cfg(), true);
        m.pressionar_esc();
        m.selecionar(TOTAL_ITENS - 1);
        assert_eq!(m.tecla(TeclaMenu::Confirmar), EfeitoMenu::Nenhum);
        assert!(m.confirmando_saida);
        // padrão é "Não": confirmar volta ao menu sem sair
        assert_eq!(m.tecla(TeclaMenu::Confirmar), EfeitoMenu::Nenhum);
        assert!(!m.confirmando_saida);
        m.tecla(TeclaMenu::Confirmar);
        m.tecla(TeclaMenu::Direita);
        assert_eq!(m.tecla(TeclaMenu::Confirmar), EfeitoMenu::SairConfirmado);
    }

    #[test]
    fn mudanca_grava_e_volta_do_config_toml() {
        let dir = std::env::temp_dir().join(format!("menu_teste_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let arq = dir.join("config.toml");
        let mut c = cfg();
        c.config_path = Some(arq.clone());
        let mut m = MenuOpcoes::de_config(&c, true);
        m.pressionar_esc();
        m.selecionar(2);
        m.tecla(TeclaMenu::Direita);
        m.salvar_se_configurado();
        let lido = crate::config_jogo::carregar_config_se_existir(&arq).unwrap().expect("gravou");
        assert!((lido.nitidez - m.valores.nitidez).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flag_vence_config_toml() {
        let dir = std::env::temp_dir().join(format!("menu_prec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let arq = dir.join("config.toml");
        std::fs::write(&arq, "resolucao = 3\nnitidez = 0.5\n").unwrap();
        let mut a = base();
        a.extend(["--config".to_owned(), arq.display().to_string()]);
        let so_arquivo = Config::parse(a).unwrap();
        assert_eq!(so_arquivo.resolution, 3);
        let mut b = base();
        b.extend(["--config".to_owned(), arq.display().to_string(), "--resolucao".to_owned(), "2".to_owned()]);
        let com_flag = Config::parse(b).unwrap();
        assert_eq!(com_flag.resolution, 2);
        assert!((com_flag.sharpness - 0.5).abs() < 1e-6, "o que a flag não mexeu vem do arquivo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dithering_cicla_e_grava() {
        let mut m = MenuOpcoes::de_config(&cfg(), true);
        assert_eq!(m.valores.dithering, 2);
        m.ajustar_item(ItemMenu::Dithering, 1, true);
        assert_eq!(m.valores.dithering, 3);
        m.ajustar_item(ItemMenu::Dithering, 1, true);
        assert_eq!(m.valores.dithering, 0);
        assert_eq!(m.texto_valor(ItemMenu::Dithering), "desligado");
        m.ajustar_item(ItemMenu::Dithering, -1, false);
        assert_eq!(m.valores.dithering, 3);
        assert_eq!(m.valores.para_config_jogo().dithering, "forte");
    }
}

/// Marcado quando o jogador escolhe "Jogar online" no menu: a thread do jogo liga a sala e troca o botão Story pelo 通信対戦 ao vivo.
pub static ENTRAR_ONLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Marcado quando o jogador confirma um novo apelido no menu: a thread do jogo o aplica no save, na memória e na sala.
pub static APELIDO_MUDOU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
mod testes_apelido {
    use super::*;

    fn menu() -> MenuOpcoes {
        let args: Vec<String> = ["--so", "x.so", "--code", "x.bin", "--romfs", "x"].iter().map(|s| s.to_string()).collect();
        MenuOpcoes::de_config(&Config::parse(args).unwrap(), true)
    }

    #[test]
    fn digitar_apelido_filtra_limita_e_confirma() {
        let mut m = menu();
        m.pressionar_esc();
        m.selecionar(ItemMenu::Apelido as usize);
        assert_eq!(m.tecla(TeclaMenu::Confirmar), EfeitoMenu::Nenhum);
        assert!(m.editando_apelido.is_some());
        // letras z e x entram como texto (não são teclas do menu) e o que o jogo não mostra é ignorado
        for _ in 0..9 { m.apagar_apelido(); }
        m.digitar_apelido("Zé x1234567890");
        assert_eq!(m.editando_apelido.as_deref(), Some("Z x123456"));
        assert_eq!(m.texto_valor(ItemMenu::Apelido), "Z x123456_");
        APELIDO_MUDOU.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(m.confirmar_apelido(), EfeitoMenu::MudouAoVivo);
        assert!(APELIDO_MUDOU.swap(false, std::sync::atomic::Ordering::Relaxed));
        assert_eq!(m.valores.apelido.as_deref(), Some("Z x123456"));
        assert!(m.editando_apelido.is_none());
    }

    #[test]
    fn esc_cancela_a_edicao_sem_fechar_o_menu() {
        let mut m = menu();
        m.pressionar_esc();
        m.selecionar(ItemMenu::Apelido as usize);
        m.tecla(TeclaMenu::Confirmar);
        m.digitar_apelido("abc");
        m.pressionar_esc();
        assert!(m.editando_apelido.is_none());
        assert!(m.aberto);
        assert_ne!(m.valores.apelido.as_deref(), Some("abc"));
    }
}

/// Junto com `ENTRAR_ONLINE`: usar o save separado com todas as peças liberadas.
pub static ENTRAR_ONLINE_LIBERADO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
