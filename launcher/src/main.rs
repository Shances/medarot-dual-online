//! Janela simples em `eframe`/`egui` para preparar o Medarot Dual a partir do dump do usuário e iniciar o jogo.
// No Windows (versão final) não abre a janela preta de console junto com o launcher.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::sync::mpsc::{self, Receiver};
use std::thread;

use eframe::egui;
use medarot_launcher::zip_rom;
use medarot_launcher::config::{caminho_config_padrao, carregar_ou_criar_config};
use medarot_launcher::extracao::{preparar_jogo_idempotente, ResultadoPreparo};
use medarot_launcher::host::{
    diretorio_dados_medarot, iniciar_comando_externo, iniciar_medarot_host_com_extras,
    localizar_medarot_host, verificar_dados_prontos, CaminhosJogo,
};
use medarot_launcher::lobby::{
    argumentos_sala, buscar_salas, localizar_modelo_save, localizar_rota, pasta_save_online, resumo, semear_save_online, servidor_padrao, validar, Papel, PedidoSala, RoomInfo,
};
use medarot_launcher::recomp::{aviso_ferramentas_faltantes, detectar_ferramentas, recompilar_rom};

enum EventoTrabalhador {
    CanceladoEscolha,
    Progresso { valor: f32, etapa: String },
    Concluido { etapa: String, aviso: Option<String> },
    Erro(String),
}

struct AppLauncher {
    ocupado: bool,
    progresso: f32,
    etapa: String,
    mensagem: Option<String>,
    caminhos_prontos: Option<CaminhosJogo>,
    receptor: Option<Receiver<EventoTrabalhador>>,
    aba: Aba,
    servidor: String,
    apelido: String,
    salas: Vec<RoomInfo>,
    erro_salas: Option<String>,
    atualizando: bool,
    receptor_salas: Option<Receiver<Result<Vec<RoomInfo>, String>>>,
    ultima_atualizacao: Option<std::time::Instant>,
    escolhida: Option<usize>,
    senha_entrar: String,
    nome_nova: String,
    senha_nova: String,
    max_nova: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Aba {
    Jogar,
    Online,
}

impl AppLauncher {
    fn novo() -> Self {
        let mut caminhos_prontos = None;
        let mut mensagem = None;

        match diretorio_dados_medarot() {
            Ok(dir_dados) => {
                caminhos_prontos = verificar_dados_prontos(&dir_dados);
            }
            Err(e) => {
                mensagem = Some(e);
            }
        }

        let (progresso, etapa) = if caminhos_prontos.is_some() {
            (1.0, "Jogo já preparado e pronto para jogar.".to_owned())
        } else {
            if mensagem.is_none() {
                let ferramentas = detectar_ferramentas();
                mensagem = aviso_ferramentas_faltantes(&ferramentas);
            }
            (0.0, "Aguardando escolha do dump (.3ds)...".to_owned())
        };

        Self {
            ocupado: false,
            progresso,
            etapa,
            mensagem,
            caminhos_prontos,
            receptor: None,
            aba: Aba::Jogar,
            servidor: servidor_padrao(),
            apelido: "Jogador".to_owned(),
            salas: Vec::new(),
            erro_salas: None,
            atualizando: false,
            receptor_salas: None,
            ultima_atualizacao: None,
            escolhida: None,
            senha_entrar: String::new(),
            nome_nova: "Sala do Jogador".to_owned(),
            senha_nova: String::new(),
            max_nova: 2,
        }
    }

    fn atualizar_estado_dados(&mut self) {
        match diretorio_dados_medarot() {
            Ok(dir_dados) => {
                self.caminhos_prontos = verificar_dados_prontos(&dir_dados);
            }
            Err(e) => {
                self.caminhos_prontos = None;
                self.mensagem = Some(e);
            }
        }
    }

    fn iniciar_escolha_e_preparo(&mut self, ctx: egui::Context) {
        if self.ocupado {
            return;
        }
        self.ocupado = true;
        self.mensagem = None;
        self.etapa = "Selecionando arquivo .3ds...".to_owned();

        let (tx, rx) = mpsc::channel();
        self.receptor = Some(rx);

        thread::spawn(move || {
            let enviar = |ev: EventoTrabalhador| {
                let _ = tx.send(ev);
                ctx.request_repaint();
            };

            let escolhido = rfd::FileDialog::new()
                .set_title("Escolher dump (.3ds, .cci, .zip ou .7z)")
                .add_filter("Dump de Nintendo 3DS (.3ds, .cci, .zip, .7z)", &["3ds", "cci", "zip", "7z"])
                .pick_file();

            let Some(caminho_rom) = escolhido else {
                enviar(EventoTrabalhador::CanceladoEscolha);
                return;
            };

            let dir_dados = match diretorio_dados_medarot() {
                Ok(d) => d,
                Err(e) => {
                    enviar(EventoTrabalhador::Erro(e));
                    return;
                }
            };
            let dir_jogo = dir_dados.join("jogo");

            // zip: tira a ROM para uma pasta temporária, que some quando a preparação termina (qualquer saída)
            let (_pasta_temporaria, caminho_rom) = if zip_rom::eh_arquivo_compactado(&caminho_rom) {
                match zip_rom::extrair_rom_do_arquivo(&caminho_rom, &dir_dados, |valor, texto| {
                    let _ = tx.send(EventoTrabalhador::Progresso {
                        valor: valor * 0.2,
                        etapa: texto.to_owned(),
                    });
                    ctx.request_repaint();
                }) {
                    Ok((pasta, rom)) => (Some(pasta), rom),
                    Err(e) => {
                        enviar(EventoTrabalhador::Erro(e));
                        return;
                    }
                }
            } else {
                (None, caminho_rom)
            };

            let res_preparo = preparar_jogo_idempotente(&caminho_rom, &dir_jogo, |valor, texto| {
                let _ = tx.send(EventoTrabalhador::Progresso {
                    valor,
                    etapa: texto.to_owned(),
                });
                ctx.request_repaint();
            });

            let (ja_preparado, program_id) = match res_preparo {
                Ok(ResultadoPreparo::JaPreparado { program_id, .. }) => (true, program_id),
                Ok(ResultadoPreparo::Extraido { program_id, .. }) => (false, program_id),
                Err(erro) => {
                    enviar(EventoTrabalhador::Erro(erro));
                    return;
                }
            };

            // Se já estava extraído com o mesmo SHA-256 e a biblioteca .so já existe, não recompila.
            if ja_preparado && verificar_dados_prontos(&dir_dados).is_some() {
                enviar(EventoTrabalhador::Concluido {
                    etapa: "Jogo já preparado e pronto para jogar.".to_owned(),
                    aviso: None,
                });
                return;
            }

            let ferramentas = detectar_ferramentas();
            if let Some(aviso) = aviso_ferramentas_faltantes(&ferramentas) {
                let etapa_final = if ja_preparado {
                    "Extração já preparada (mesmo SHA-256); falta recompilar.".to_owned()
                } else {
                    "Extração concluída; falta recompilar.".to_owned()
                };
                enviar(EventoTrabalhador::Concluido {
                    etapa: etapa_final,
                    aviso: Some(aviso),
                });
                return;
            }

            let Some(bin_recomp) = ferramentas.bin_3dsrecomp.as_deref() else {
                enviar(EventoTrabalhador::Erro(
                    "Executável '3dsrecomp' indisponível.".to_owned(),
                ));
                return;
            };

            let res_recomp = recompilar_rom(
                bin_recomp,
                &caminho_rom,
                &dir_jogo,
                program_id,
                |valor, texto| {
                    let _ = tx.send(EventoTrabalhador::Progresso {
                        valor,
                        etapa: texto.to_owned(),
                    });
                    ctx.request_repaint();
                },
            );

            match res_recomp {
                Ok(_) => {
                    let etapa_ok = if ja_preparado {
                        "Extração já preparada; biblioteca recompilada com sucesso.".to_owned()
                    } else {
                        "Jogo preparado com sucesso e pronto para jogar.".to_owned()
                    };
                    enviar(EventoTrabalhador::Concluido {
                        etapa: etapa_ok,
                        aviso: None,
                    });
                }
                Err(erro) => {
                    enviar(EventoTrabalhador::Erro(erro));
                }
            }
        });
    }

    fn processar_eventos(&mut self) {
        let mut eventos = Vec::new();
        if let Some(rx) = &self.receptor {
            while let Ok(evento) = rx.try_recv() {
                eventos.push(evento);
            }
        }

        let mut encerrou = false;
        for evento in eventos {
            match evento {
                EventoTrabalhador::CanceladoEscolha => {
                    self.ocupado = false;
                    self.atualizar_estado_dados();
                    if self.caminhos_prontos.is_some() {
                        self.progresso = 1.0;
                        self.etapa = "Jogo já preparado e pronto para jogar.".to_owned();
                    } else {
                        self.progresso = 0.0;
                        self.etapa = "Aguardando escolha do dump (.3ds)...".to_owned();
                    }
                    encerrou = true;
                }
                EventoTrabalhador::Progresso { valor, etapa } => {
                    self.progresso = valor.clamp(0.0, 1.0);
                    self.etapa = etapa;
                }
                EventoTrabalhador::Concluido { etapa, aviso } => {
                    self.ocupado = false;
                    self.progresso = 1.0;
                    self.etapa = etapa;
                    self.mensagem = aviso;
                    self.atualizar_estado_dados();
                    encerrou = true;
                }
                EventoTrabalhador::Erro(erro) => {
                    self.ocupado = false;
                    self.etapa = "Preparação interrompida.".to_owned();
                    self.mensagem = Some(erro);
                    self.atualizar_estado_dados();
                    encerrou = true;
                }
            }
        }
        if encerrou {
            self.receptor = None;
        }
    }

    fn acionar_jogar(&mut self) {
        self.iniciar_jogo(&[]);
    }

    /// Abre o jogo já ligado à sala escolhida, com o poke do 通信対戦 e a rota que leva até recrutar/procurar.
    fn acionar_sala(&mut self, pedido: PedidoSala) {
        if let Err(e) = validar(&pedido) {
            self.mensagem = Some(e);
            return;
        }
        let rota = localizar_rota(pedido.papel);
        if rota.is_none() {
            self.mensagem = Some(
                "Rota automática não encontrada (pasta 'rotas' ao lado do launcher): o jogo abre ligado à sala, mas você terá que chegar ao modo 通信対戦 sozinho."
                    .to_owned(),
            );
        }
        let extras = argumentos_sala(&pedido, rota.as_deref());
        self.iniciar_jogo(&extras);
    }

    fn iniciar_jogo(&mut self, extras: &[String]) {
        // modo de desenvolvimento/Linux do dono: um script próprio abre o jogo
        if let Some(cmd) = std::env::var_os("MEDAROT_JOGAR_CMD") {
            match iniciar_comando_externo(std::path::Path::new(&cmd), extras) {
                Ok(()) => {
                    self.etapa = "Jogo iniciado.".to_owned();
                    self.mensagem = None;
                }
                Err(e) => self.mensagem = Some(e),
            }
            return;
        }
        self.atualizar_estado_dados();
        let Some(mut caminhos) = self.caminhos_prontos.clone() else {
            self.mensagem = Some(
                "Os arquivos preparados do jogo estão incompletos. Escolha o dump (.3ds) na aba Jogar."
                    .to_owned(),
            );
            return;
        };

        let caminho_cfg = match caminho_config_padrao() {
            Ok(p) => p,
            Err(e) => {
                self.mensagem = Some(e);
                return;
            }
        };

        // garante que o arquivo exista com os padrões (o host e o menu do Esc o leem e gravam)
        if let Err(e) = carregar_ou_criar_config(&caminho_cfg) {
            self.mensagem = Some(e);
            return;
        }

        let Some(bin_host) = localizar_medarot_host() else {
            self.mensagem = Some(
                "Executável 'medarot-host' não encontrado ao lado do launcher nem no PATH."
                    .to_owned(),
            );
            return;
        };

        // online: save separado, com todas as peças liberadas (o progresso do modo normal fica intacto)
        if !extras.is_empty() {
            caminhos.save = pasta_save_online(&caminhos.save);
            match localizar_modelo_save() {
                Some(modelo) => {
                    if let Err(e) = semear_save_online(&caminhos.save, &modelo) {
                        self.mensagem = Some(e);
                        return;
                    }
                }
                None => self.mensagem = Some("Save online com todas as peças não encontrado (pasta 'modelo-online'); usando um save novo.".to_owned()),
            }
        }

        match iniciar_medarot_host_com_extras(&bin_host, &caminhos, &caminho_cfg, extras) {
            Ok(()) => {
                self.etapa = "Jogo iniciado.".to_owned();
                self.mensagem = None;
            }
            Err(e) => {
                self.mensagem = Some(e);
            }
        }
    }

    /// Pede a lista de salas em segundo plano (não trava a janela).
    fn atualizar_salas(&mut self) {
        if self.atualizando {
            return;
        }
        self.atualizando = true;
        let servidor = self.servidor.clone();
        let (tx, rx) = mpsc::channel();
        self.receptor_salas = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(buscar_salas(&servidor));
        });
        self.ultima_atualizacao = Some(std::time::Instant::now());
    }

    fn receber_salas(&mut self) {
        let Some(rx) = &self.receptor_salas else { return };
        if let Ok(resultado) = rx.try_recv() {
            self.atualizando = false;
            self.receptor_salas = None;
            match resultado {
                Ok(salas) => {
                    // mantém a escolha pelo nome, se a sala ainda existir
                    let nome = self.escolhida.and_then(|i| self.salas.get(i)).map(|s| s.name.clone());
                    self.salas = salas;
                    self.escolhida = nome.and_then(|n| self.salas.iter().position(|s| s.name == n));
                    self.erro_salas = None;
                }
                Err(e) => self.erro_salas = Some(e),
            }
        }
    }

    fn ui_online(&mut self, ui: &mut egui::Ui) {
        self.receber_salas();
        let velho = self.ultima_atualizacao.map_or(true, |t| t.elapsed() >= std::time::Duration::from_secs(4));
        if velho && !self.atualizando {
            self.atualizar_salas();
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));

        ui.horizontal(|ui| {
            ui.label("Servidor");
            ui.add(egui::TextEdit::singleline(&mut self.servidor).desired_width(200.0));
            ui.label("Apelido");
            ui.add(egui::TextEdit::singleline(&mut self.apelido).desired_width(120.0));
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("Salas abertas");
            if ui.button("Atualizar").clicked() {
                self.ultima_atualizacao = None;
            }
            if self.atualizando {
                ui.label("buscando…");
            }
        });
        if let Some(e) = &self.erro_salas {
            ui.colored_label(egui::Color32::from_rgb(220, 90, 90), e);
        }
        egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
            if self.salas.is_empty() && self.erro_salas.is_none() {
                ui.label("Nenhuma sala aberta. Crie uma abaixo.");
            }
            for (i, s) in self.salas.iter().enumerate() {
                if ui.selectable_label(self.escolhida == Some(i), resumo(s)).clicked() {
                    self.escolhida = Some(i);
                    self.senha_entrar.clear();
                }
            }
        });
        if let Some(i) = self.escolhida {
            if let Some(s) = self.salas.get(i).cloned() {
                ui.horizontal(|ui| {
                    if s.locked {
                        ui.label("Senha");
                        ui.add(egui::TextEdit::singleline(&mut self.senha_entrar).password(true).desired_width(120.0));
                    }
                    let cheia = s.members >= s.most;
                    if ui.add_enabled(!cheia, egui::Button::new(format!("Entrar em \"{}\"", s.name))).clicked() {
                        let p = PedidoSala {
                            servidor: self.servidor.clone(),
                            apelido: self.apelido.clone(),
                            nome: s.name.clone(),
                            senha: self.senha_entrar.clone(),
                            papel: Papel::Convidado,
                            max: s.most,
                        };
                        self.acionar_sala(p);
                    }
                    if cheia {
                        ui.label("sala cheia");
                    }
                });
            }
        }
        ui.separator();
        ui.strong("Criar sala (você será o anfitrião)");
        ui.horizontal(|ui| {
            ui.label("Nome");
            ui.add(egui::TextEdit::singleline(&mut self.nome_nova).desired_width(160.0));
            ui.label("Senha");
            ui.add(egui::TextEdit::singleline(&mut self.senha_nova).password(true).desired_width(90.0));
            ui.label("Jogadores");
            ui.add(egui::DragValue::new(&mut self.max_nova).range(2..=4));
        });
        if ui.button("Criar sala e jogar").clicked() {
            let p = PedidoSala {
                servidor: self.servidor.clone(),
                apelido: self.apelido.clone(),
                nome: self.nome_nova.clone(),
                senha: self.senha_nova.clone(),
                papel: Papel::Anfitriao,
                max: self.max_nova,
            };
            self.acionar_sala(p);
        }
        ui.label("O jogo abre sozinho até a tela de recrutar (anfitrião) ou procurar (convidado).");
    }
}

impl eframe::App for AppLauncher {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.processar_eventos();

        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.aba, Aba::Jogar, "Jogar");
                    ui.selectable_value(&mut self.aba, Aba::Online, "Online");
                });
                ui.separator();

                if self.aba == Aba::Online {
                    self.ui_online(ui);
                } else {
                    if ui
                        .add_enabled(!self.ocupado, egui::Button::new("Escolher dump (.3ds)"))
                        .clicked()
                    {
                        self.iniciar_escolha_e_preparo(ui.ctx().clone());
                    }

                    ui.add(
                        egui::ProgressBar::new(self.progresso)
                            .text(&self.etapa)
                            .desired_width(f32::INFINITY),
                    );

                    let pode_jogar = !self.ocupado
                        && (self.caminhos_prontos.is_some() || std::env::var_os("MEDAROT_JOGAR_CMD").is_some());
                    if ui
                        .add_enabled(pode_jogar, egui::Button::new("Jogar"))
                        .clicked()
                    {
                        self.acionar_jogar();
                    }
                }

                if let Some(msg) = &self.mensagem {
                    ui.separator();
                    ui.label(msg);
                }
            });
        });
    }
}

fn main() -> eframe::Result {
    let opcoes = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Medarot Dual — Preparador")
            .with_inner_size([600.0, 470.0]),
        ..eframe::NativeOptions::default()
    };

    eframe::run_native(
        "Medarot Dual — Preparador",
        opcoes,
        Box::new(|_cc| Ok(Box::new(AppLauncher::novo()))),
    )
}
