//! apresentação direta pela GPU: janela winit + Vulkan swapchain (ash)
//! As imagens da GPU são copiadas diretamente para a swapchain sem leitura pela CPU.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use winit::application::ApplicationHandler;
use winit::event::{MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use zakuro_gpu::backend::vulkan::VulkanPresenter;
use zakuro_gpu::{Presenter, ScreenFilter, ScreenLayout, ScreenOrientation, SharedDevice};

use crate::config::Config;
use crate::live::Live;
use crate::painel::{Painel, Retangulo, VistaPainel};
use crate::cenas::{Cena, EstadoTela, LayoutCenas};

struct App {
    scale: usize,
    adjust: bool,
    sharpness: f32,
    /// dithering da tela de cima (0 a 3), do config.toml e do menu
    dithering: u8,
    window: Option<Arc<Window>>,
    cursor: (f32, f32),
    mouse_down: bool,
    pressed_keys: HashSet<KeyCode>,
    live: Arc<Live>,
    gamepad: crate::gamepad::Gamepad,
    /// tecla que mostra/oculta o painel da tela de baixo (None = desligada)
    tecla_painel: Option<KeyCode>,
    pending_resize: Arc<Mutex<Option<(u32, u32)>>>,
    pending_layout: Arc<Mutex<Option<ScreenLayout>>>,
    tx_init: Option<std::sync::mpsc::Sender<(VulkanPresenter, Arc<SharedDevice>)>>,
    integer_scale: bool,
    layout: ScreenLayout,
    filter: ScreenFilter,
    show_thumbnail: bool,
    top_width: f32,
    /// fase A/B: o painel flutuante da tela de baixo na tela única (layouts por cena dentro de `vista.tela`)
    vista: Arc<Mutex<VistaPainel>>,
    /// arrastando o painel com o botão direito: distância do cursor ao canto do painel
    arrastando: Option<(f32, f32)>,
    ctrl: bool,
    /// modo de edição do painel (F8): botão esquerdo move, alças dos cantos redimensionam
    edicao: bool,
    /// alça sendo arrastada no modo de edição: (canto, canto oposto fixo em px da janela)
    alca: Option<((bool, bool), (f32, f32))>,
    /// modo de edição: índice do recorte sendo arrastado (None = é o painel inteiro)
    edit_alvo: Option<usize>,
    /// menu de opções (Esc), compartilhado com a thread do emulador que o desenha
    menu: Arc<Mutex<crate::menu::EstadoMenuGpu>>,
}

impl App {
    /// onde a tela de cima aparece na janela (a tela única a mostra sozinha)
    fn topo(&self, win_size: (u32, u32)) -> Retangulo {
        let (top, _) = zakuro_gpu::layout(win_size.0, win_size.1, ScreenLayout::TopOnly, ScreenOrientation::North, self.top_width, self.integer_scale);
        let t = top.unwrap_or(zakuro_gpu::Viewport { x: 0.0, y: 0.0, width: win_size.0 as f32, height: win_size.1 as f32 });
        Retangulo { x: t.x, y: t.y, largura: t.width, altura: t.height }
    }

    fn tamanho(&self) -> (u32, u32) {
        self.window.as_ref().map(|w| { let s = w.inner_size(); (s.width.max(1), s.height.max(1)) }).unwrap_or((1, 1))
    }

    /// recalcula o painel e manda para a apresentação; `salvar` grava o layout do usuário
    /// (fase B: a thread do jogo avança a cena e a transição e decide Single/TopOnly a cada quadro)
    fn publicar_painel(&mut self, salvar: bool) {
        let unica = self.layout == ScreenLayout::Single;
        let topo = self.topo(self.tamanho());
        let mut v = self.vista.lock().unwrap();
        v.unica = unica;
        v.miniatura = self.show_thumbnail;
        v.topo = topo;
        if salvar {
            v.tela.layouts.salvar();
        }
    }

    /// ajuste do usuário no painel da cena atual (salvo por cena)
    fn ajustar(&mut self, salvar: bool, f: impl FnOnce(&mut Painel, Retangulo)) {
        let topo = self.topo(self.tamanho());
        self.vista.lock().unwrap().tela.ajustar(|p| f(p, topo));
        self.publicar_painel(salvar);
    }


    /// o menu está aberto: o jogo não recebe entrada
    fn menu_aberto(&self) -> bool {
        self.menu.lock().unwrap().menu.aberto
    }

    /// aplica ao vivo os valores do menu (idempotente) e trata sair/fechar
    fn aplicar_efeito_menu(&mut self, efeito: crate::menu::EfeitoMenu, event_loop: &ActiveEventLoop) {
        use crate::menu::EfeitoMenu;
        match efeito {
            EfeitoMenu::SairConfirmado => {
                self.live.quit.store(true, Ordering::Relaxed);
                event_loop.exit();
            }
            EfeitoMenu::JogarOnline => {
                crate::menu::ENTRAR_ONLINE.store(true, Ordering::Relaxed);
            }
            EfeitoMenu::JogarOnlineLiberado => {
                crate::menu::ENTRAR_ONLINE_LIBERADO.store(true, Ordering::Relaxed);
                crate::menu::ENTRAR_ONLINE.store(true, Ordering::Relaxed);
            }
            EfeitoMenu::MudouAoVivo | EfeitoMenu::MudouReinicio => {
                let (v, tela_cheia_atual) = {
                    let mut m = self.menu.lock().unwrap();
                    let v = m.menu.valores.clone();
                    m.filtro_pendente = Some((v.filtro, self.integer_scale));
                    m.nitidez_pendente = Some(v.nitidez);
                    m.dithering_pendente = Some(v.dithering);
                    m.widescreen_pendente = Some(v.widescreen);
                    m.resolucao_pendente = Some(v.resolucao);
                    m.interpolar_pendente = Some(v.interpolar);
                    m.volume_pendente = Some(v.volume);
                    (v, self.window.as_ref().map_or(false, |w| w.fullscreen().is_some()))
                };
                self.layout = v.layout;
                self.filter = v.filtro;
                self.sharpness = v.nitidez;
                self.dithering = v.dithering;
                self.top_width = crate::config_jogo::widescreen_aspecto(v.widescreen).map_or(zakuro_gpu::backend::TOP_WIDTH, |a| 240.0 * a);
                self.show_thumbnail = v.miniatura;
                self.pending_layout.lock().unwrap().replace(v.layout);
                if v.tela_cheia != tela_cheia_atual {
                    if let Some(win) = &self.window {
                        win.set_fullscreen(if v.tela_cheia { Some(Fullscreen::Borderless(None)) } else { None });
                    }
                }
                self.publicar_painel(false);
            }
            _ => {}
        }
    }

    /// F8: liga/desliga o modo de edição do painel (só na tela única)
    fn alternar_edicao(&mut self) {
        if self.layout != ScreenLayout::Single {
            if let Some(win) = &self.window {
                win.set_title("Medarot Dual (GPU) | edição do painel só na tela única (F2 troca o layout)");
            }
            return;
        }
        self.edicao = !self.edicao;
        self.arrastando = None;
        self.alca = None;
        self.edit_alvo = None;
        self.mouse_down = false;
        let cena = {
            let mut v = self.vista.lock().unwrap();
            v.tela.edicao = self.edicao;
            v.tela.inteiro = false; // cenas com recortes: edita cada módulo
            v.tela.cena.nome()
        };
        self.show_thumbnail = true;
        self.publicar_painel(true);
        if let Some(win) = &self.window {
            if self.edicao {
                win.set_title(&format!("EDITANDO o painel · cena: {cena} · arraste = mover · cantos = tamanho (cada módulo) · Del = restaurar a cena · F8 = sair"));
            } else {
                win.set_title("Medarot Dual (GPU)");
            }
        }
    }

    /// modo de edição: devolve a cena atual (painel e recortes) à regra padrão e grava
    fn restaurar_painel_da_cena(&mut self) {
        self.vista.lock().unwrap().tela.restaurar_cena();
        self.publicar_painel(true);
    }

    /// modo de edição: ajusta o recorte `i` da cena atual
    fn ajustar_recorte(&mut self, salvar: bool, i: usize, f: impl FnOnce(&mut crate::recortes::Recorte, Retangulo)) {
        let topo = self.topo(self.tamanho());
        self.vista.lock().unwrap().tela.ajustar_recortes(|v| {
            if let Some(c) = v.get_mut(i) {
                f(c, topo);
            }
        });
        self.publicar_painel(salvar);
    }

    /// modo de edição: o que está sob o cursor, como (recorte ou None = painel, alça, retângulo em px)
    fn alvo_de_edicao(&self) -> Option<(Option<usize>, Option<(bool, bool)>, Retangulo)> {
        let (cx, cy) = self.cursor;
        let v = self.vista.lock().unwrap();
        if !v.recortes.is_empty() {
            let (i, alca) = crate::recortes::alvo_de_edicao(&v.recortes, cx, cy, 28.0)?;
            return Some((Some(i), alca, v.recortes[i].destino));
        }
        let r = v.retangulo?;
        let alca = crate::painel::alca_em(r, cx, cy, 28.0);
        (alca.is_some() || r.contem(cx, cy)).then_some((None, alca, r))
    }

    /// fase A/E: alterna recortes ↔ painel inteiro nas cenas com recortes, ou mostra/oculta o painel nas demais
    /// (a tecla é a do `config.toml`; o botão do controle chama o mesmo caminho)
    fn alternar_painel(&mut self) {
        self.show_thumbnail = true;
        let mut v = self.vista.lock().unwrap();
        let com_recortes = !v.tela.layouts.recortes(v.tela.cena).is_empty();
        if com_recortes {
            v.tela.inteiro = !v.tela.inteiro;
            let oculto = v.tela.inteiro && !v.tela.painel().visivel;
            drop(v);
            if oculto {
                self.ajustar(true, |p, _| p.visivel = true);
            } else {
                self.publicar_painel(false);
            }
        } else {
            let visivel = v.retangulo.is_some();
            drop(v);
            self.ajustar(true, |p, _| p.visivel = !visivel);
        }
    }

    fn tamanho_janela(&self) -> (u32, u32) {
        self.window.as_ref().map_or((1, 1), |w| {
            let s = w.inner_size();
            (s.width.max(1), s.height.max(1))
        })
    }

    fn update_input(&mut self, win_size: (u32, u32)) {
        self.menu.lock().unwrap().tamanho = win_size;
        if self.menu_aberto() {
            *self.live.input.lock().unwrap() = crate::services::hid::InputState { buttons: 0, circle_x: 0.0, circle_y: 0.0, touch: None };
            return;
        }
        let is_down = |c: KeyCode| self.pressed_keys.contains(&c);
        let mut buttons = 0u32;
        if is_down(KeyCode::KeyX) { buttons |= 1 << 0; }
        if is_down(KeyCode::KeyZ) { buttons |= 1 << 1; }
        if is_down(KeyCode::Backspace) { buttons |= 1 << 2; }
        if is_down(KeyCode::Enter) { buttons |= 1 << 3; }
        if is_down(KeyCode::ArrowRight) { buttons |= 1 << 4; }
        if is_down(KeyCode::ArrowLeft) { buttons |= 1 << 5; }
        if is_down(KeyCode::ArrowUp) { buttons |= 1 << 6; }
        if is_down(KeyCode::ArrowDown) { buttons |= 1 << 7; }
        if is_down(KeyCode::KeyW) { buttons |= 1 << 8; }
        if is_down(KeyCode::KeyQ) { buttons |= 1 << 9; }
        if is_down(KeyCode::KeyS) { buttons |= 1 << 10; }
        if is_down(KeyCode::KeyA) { buttons |= 1 << 11; }

        let kbd_x = (is_down(KeyCode::KeyL) as i32 - is_down(KeyCode::KeyJ) as i32) as f32;
        let kbd_y = (is_down(KeyCode::KeyI) as i32 - is_down(KeyCode::KeyK) as i32) as f32;

        let gp = self.gamepad.poll();
        if gp.atalho_painel {
            self.alternar_painel();
        }
        let buttons = buttons | gp.buttons;
        let circle_x = if gp.circle_x.abs() > kbd_x.abs() { gp.circle_x } else { kbd_x };
        let circle_y = if gp.circle_y.abs() > kbd_y.abs() { gp.circle_y } else { kbd_y };

        let effective_layout = if self.layout == ScreenLayout::Single && !self.show_thumbnail {
            ScreenLayout::TopOnly
        } else {
            self.layout
        };

        let touch = if self.mouse_down && self.layout == ScreenLayout::Single {
            // fase A: só o clique dentro do painel toca, na posição correspondente de 320x240
            // fase E: ou dentro de um recorte, no ponto correspondente da região de origem
            self.vista.lock().unwrap().toque(self.cursor.0, self.cursor.1)
        } else if self.mouse_down {
            let (_, bottom) = zakuro_gpu::layout(
                win_size.0,
                win_size.1,
                effective_layout,
                ScreenOrientation::North,
                self.top_width,
                self.integer_scale,
            );
            bottom.and_then(|vp| {
                let x = self.cursor.0 - vp.x;
                let y = self.cursor.1 - vp.y;
                if x >= 0.0 && y >= 0.0 && x < vp.width && y < vp.height {
                    let u = x / vp.width;
                    let v = y / vp.height;
                    Some((
                        ((u * 320.0) as u16).min(319),
                        ((v * 240.0) as u16).min(239),
                    ))
                } else {
                    None
                }
            })
        } else {
            None
        };

        *self.live.input.lock().unwrap() = crate::services::hid::InputState {
            buttons,
            circle_x,
            circle_y,
            touch,
        };
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (base_w, base_h) = self.layout.size(self.top_width);
        let (w, h) = if self.adjust {
            let monitor = event_loop.primary_monitor().or_else(|| event_loop.available_monitors().next());
            if let Some(monitor) = monitor {
                let size = monitor.size();
                // Leave room for window decorations and desktop panels.
                let factor = (size.width as f32 / base_w as f32)
                    .min(size.height.saturating_sub(80) as f32 / base_h as f32);
                ((base_w as f32 * factor).round().max(1.0) as u32,
                 (base_h as f32 * factor).round().max(1.0) as u32)
            } else { (base_w * self.scale as u32, base_h * self.scale as u32) }
        } else { (base_w * self.scale as u32, base_h * self.scale as u32) };
        let attr = Window::default_attributes()
            .with_title("Medarot Dual (GPU)")
            .with_inner_size(winit::dpi::PhysicalSize::new(w, h));
        let window = match event_loop.create_window(attr) {
            Ok(win) => Arc::new(win),
            Err(e) => {
                crate::error!("não consegui criar janela winit: {e}");
                self.live.quit.store(true, Ordering::Relaxed);
                event_loop.exit();
                return;
            }
        };
        let (win_w, win_h) = (window.inner_size().width.max(1), window.inner_size().height.max(1));
        let mut presenter = match VulkanPresenter::new(&*window, (win_w, win_h)) {
            Ok(p) => p,
            Err(e) => {
                crate::error!("não consegui criar VulkanPresenter: {e}");
                self.live.quit.store(true, Ordering::Relaxed);
                event_loop.exit();
                return;
            }
        };
        presenter.set_scaling(self.filter, self.integer_scale);
        presenter.set_sharpness(self.sharpness);
        presenter.set_dither(crate::config_jogo::dither_niveis_de_cor(self.dithering));
        presenter.set_top_width(self.top_width);
        let effective_layout = if self.layout == ScreenLayout::Single && !self.show_thumbnail {
            ScreenLayout::TopOnly
        } else {
            self.layout
        };
        presenter.set_layout(effective_layout);
        let shared_device = match presenter.shared_device() {
            Some(dev) => dev,
            None => {
                crate::error!("VulkanPresenter não compartilhou dispositivo Vulkan");
                self.live.quit.store(true, Ordering::Relaxed);
                event_loop.exit();
                return;
            }
        };
        if let Some(tx) = self.tx_init.take() {
            let _ = tx.send((presenter, shared_device));
        }
        self.window = Some(window);
        self.publicar_painel(false);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.live.quit.store(true, Ordering::Relaxed);
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                let w = size.width.max(1);
                let h = size.height.max(1);
                self.pending_resize.lock().unwrap().replace((w, h));
                self.publicar_painel(false);
                self.update_input((w, h));
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if event.state.is_pressed() {
                        // digitando o apelido: as letras vão para o texto (Esc cancela, Enter confirma)
                        if code != KeyCode::Escape && self.menu_aberto() {
                            let editando = self.menu.lock().unwrap().menu.editando_apelido.is_some();
                            if editando {
                                let efeito = {
                                    let mut g = self.menu.lock().unwrap();
                                    match code {
                                        KeyCode::Enter | KeyCode::NumpadEnter => g.menu.confirmar_apelido(),
                                        KeyCode::Backspace => {
                                            g.menu.apagar_apelido();
                                            crate::menu::EfeitoMenu::Nenhum
                                        }
                                        _ => {
                                            if let Some(t) = &event.text {
                                                g.menu.digitar_apelido(t.as_str());
                                            }
                                            crate::menu::EfeitoMenu::Nenhum
                                        }
                                    }
                                };
                                self.aplicar_efeito_menu(efeito, event_loop);
                                return;
                            }
                        }
                        if !event.repeat {
                            if code == KeyCode::Escape {
                                let efeito = self.menu.lock().unwrap().menu.pressionar_esc();
                                self.aplicar_efeito_menu(efeito, event_loop);
                                self.pressed_keys.clear();
                                return;
                            }
                            if self.menu_aberto() {
                                use crate::menu::TeclaMenu;
                                let tecla = match code {
                                    KeyCode::ArrowUp => Some(TeclaMenu::Cima),
                                    KeyCode::ArrowDown => Some(TeclaMenu::Baixo),
                                    KeyCode::ArrowLeft => Some(TeclaMenu::Esquerda),
                                    KeyCode::ArrowRight => Some(TeclaMenu::Direita),
                                    KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::KeyX => Some(TeclaMenu::Confirmar),
                                    KeyCode::KeyZ | KeyCode::Backspace => Some(TeclaMenu::Voltar),
                                    _ => None,
                                };
                                if let Some(t) = tecla {
                                    let efeito = self.menu.lock().unwrap().menu.tecla(t);
                                    self.aplicar_efeito_menu(efeito, event_loop);
                                }
                                if code != KeyCode::F11 && code != KeyCode::F12 {
                                    return;
                                }
                            }
                            if code == KeyCode::F11 {
                                if let Some(win) = &self.window {
                                    if win.fullscreen().is_some() {
                                        win.set_fullscreen(None);
                                    } else {
                                        win.set_fullscreen(Some(Fullscreen::Borderless(None)));
                                    }
                                }
                            }
                            if code == KeyCode::F12 {
                                self.live.shot.store(true, Ordering::Relaxed);
                            }
                            if code == KeyCode::F2 {
                                let next = match self.layout {
                                    ScreenLayout::Stacked => ScreenLayout::SideBySide,
                                    ScreenLayout::SideBySide => ScreenLayout::LargeTop,
                                    ScreenLayout::LargeTop => ScreenLayout::Single,
                                    ScreenLayout::Single => ScreenLayout::Stacked,
                                    _ => ScreenLayout::Stacked,
                                };
                                self.layout = next;
                                let effective = if self.layout == ScreenLayout::Single && !self.show_thumbnail {
                                    ScreenLayout::TopOnly
                                } else {
                                    self.layout
                                };
                                self.pending_layout.lock().unwrap().replace(effective);
                                self.publicar_painel(false);
                            }
                            // F3 (host_gpu): liga/desliga a miniatura da tela de baixo na tela única (inclusive em cenas com recortes)
                            if code == KeyCode::F3 {
                                if self.layout == ScreenLayout::Single {
                                    let (com_recortes, visivel_painel, algum_baixo) = {
                                        let v = self.vista.lock().unwrap();
                                        let cr = !v.tela.layouts.recortes(v.tela.cena).is_empty();
                                        (cr, v.retangulo.is_some(), self.show_thumbnail && (v.retangulo.is_some() || !v.recortes.is_empty()))
                                    };
                                    if algum_baixo {
                                        self.show_thumbnail = false;
                                        self.pending_layout.lock().unwrap().replace(ScreenLayout::TopOnly);
                                        self.publicar_painel(false);
                                    } else {
                                        self.show_thumbnail = true;
                                        self.pending_layout.lock().unwrap().replace(ScreenLayout::Single);
                                        if !com_recortes && !visivel_painel {
                                            self.ajustar(true, |p, _| p.visivel = true);
                                        } else {
                                            self.publicar_painel(false);
                                        }
                                    }
                                } else {
                                    self.show_thumbnail = !self.show_thumbnail;
                                    self.publicar_painel(false);
                                }
                            }
                            // fase A/E: a tecla do atalho (padrão Tab, `atalho_painel_tecla`) mostra/oculta o painel
                            if Some(code) == self.tecla_painel {
                                self.alternar_painel();
                            }
                            if code == KeyCode::F8 {
                                self.alternar_edicao();
                            }
                            if code == KeyCode::Delete && self.edicao {
                                self.restaurar_painel_da_cena();
                            }
                            if code == KeyCode::F5 {
                                self.ajustar(true, |p, _| p.trocar_canto());
                            }
                            if code == KeyCode::F6 || code == KeyCode::F7 {
                                self.ajustar(true, |p, _| p.redimensionar(if code == KeyCode::F6 { -0.05 } else { 0.05 }));
                            }
                        }
                        self.pressed_keys.insert(code);
                    } else {
                        self.pressed_keys.remove(&code);
                    }
                    if let Some(win) = &self.window {
                        let size = win.inner_size();
                        self.update_input((size.width.max(1), size.height.max(1)));
                    }
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.ctrl = m.state().control_key();
            }
            WindowEvent::MouseWheel { delta, .. } if self.ctrl && self.layout == ScreenLayout::Single => {
                let passo = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y / 40.0) as f32,
                };
                if passo != 0.0 {
                    self.ajustar(true, |p, _| p.redimensionar(0.05 * passo.signum()));
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Right, .. } => {
                let r = self.vista.lock().unwrap().retangulo;
                if state.is_pressed() {
                    if let Some(r) = r.filter(|r| r.contem(self.cursor.0, self.cursor.1)) {
                        self.arrastando = Some((self.cursor.0 - r.x, self.cursor.1 - r.y));
                    }
                } else if self.arrastando.take().is_some() {
                    self.publicar_painel(true);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                if self.menu_aberto() {
                    let (w, h) = self.tamanho_janela();
                    self.menu.lock().unwrap().menu.mover_mouse(self.cursor.0, self.cursor.1, w, h);
                    return;
                }
                if let Some((alca, ancora)) = self.alca {
                    let cursor = self.cursor;
                    match self.edit_alvo {
                        Some(i) => self.ajustar_recorte(false, i, |c, topo| c.redimensionar_por_alca(topo, ancora, alca, cursor)),
                        None => self.ajustar(false, |p, topo| p.redimensionar_por_alca(topo, ancora, alca, cursor)),
                    }
                }
                if let Some((dx, dy)) = self.arrastando {
                    let (cx, cy) = self.cursor;
                    match self.edit_alvo {
                        Some(i) => self.ajustar_recorte(false, i, |c, topo| c.arrastar_para(topo, cx - dx, cy - dy)),
                        None => self.ajustar(false, |p, topo| p.arrastar_para(topo, cx - dx, cy - dy)),
                    }
                }
                if self.edicao && self.alca.is_none() && self.arrastando.is_none() {
                    // dica visual: o cursor mostra o que o clique vai pegar
                    let icone = match self.alvo_de_edicao() {
                        Some((_, Some((d, b)), _)) => if d == b { winit::window::CursorIcon::NwseResize } else { winit::window::CursorIcon::NeswResize },
                        Some((_, None, _)) => winit::window::CursorIcon::Move,
                        None => winit::window::CursorIcon::Default,
                    };
                    if let Some(win) = &self.window {
                        win.set_cursor(icone);
                    }
                }
                if let Some(win) = &self.window {
                    let size = win.inner_size();
                    self.update_input((size.width.max(1), size.height.max(1)));
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                if self.menu_aberto() {
                    self.mouse_down = false;
                    if state.is_pressed() {
                        let (w, h) = self.tamanho_janela();
                        let efeito = self.menu.lock().unwrap().menu.clicar_mouse(self.cursor.0, self.cursor.1, w, h);
                        self.aplicar_efeito_menu(efeito, event_loop);
                    }
                    return;
                }
                if self.edicao {
                    // modo de edição: o clique não toca o jogo; move um módulo (recorte ou painel) ou pega uma alça de canto
                    self.mouse_down = false;
                    if state.is_pressed() {
                        if let Some((alvo, alca, r)) = self.alvo_de_edicao() {
                            self.edit_alvo = alvo;
                            let (cx, cy) = self.cursor;
                            if let Some((dir, baixo)) = alca {
                                let ancora = (if dir { r.x } else { r.x + r.largura }, if baixo { r.y } else { r.y + r.altura });
                                self.alca = Some(((dir, baixo), ancora));
                            } else {
                                self.arrastando = Some((cx - r.x, cy - r.y));
                            }
                        }
                    } else if self.alca.take().is_some() | self.arrastando.take().is_some() {
                        self.edit_alvo = None;
                        self.publicar_painel(true);
                    }
                    return;
                }
                self.mouse_down = state.is_pressed();
                // fase B: no diálogo o painel fica oculto; o clique o mostra (sem tocar) até a cena mudar
                if state.is_pressed() && self.layout == ScreenLayout::Single {
                    let mut v = self.vista.lock().unwrap();
                    if v.retangulo.is_none() && v.recortes.is_empty() && v.tela.cena == Cena::Dialogo {
                        v.tela.revelado = true;
                        self.mouse_down = false;
                    }
                }
                if let Some(win) = &self.window {
                    let size = win.inner_size();
                    self.update_input((size.width.max(1), size.height.max(1)));
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.live.quit.load(Ordering::Relaxed) {
            event_loop.exit();
            return;
        }
        event_loop.set_control_flow(ControlFlow::Poll);
        if let Some(win) = &self.window {
            let size = win.inner_size();
            self.update_input((size.width.max(1), size.height.max(1)));
        }
    }
}

/// Converte o nome da tecla do `config.toml` (`atalho_painel_tecla`) em `KeyCode`; `None` = desligada.
/// Esc fica de fora (abre o menu). Letras e teclas usadas pelo jogo são aceitas, mas aí o jogo perde a tecla.
pub fn parse_tecla(nome: &str) -> Option<KeyCode> {
    let n = nome.trim().to_lowercase();
    Some(match n.as_str() {
        "tab" => KeyCode::Tab,
        "f1" => KeyCode::F1,
        "f4" => KeyCode::F4,
        "f8" => KeyCode::F8,
        "f9" => KeyCode::F9,
        "f10" => KeyCode::F10,
        "capslock" => KeyCode::CapsLock,
        "espaco" | "espaço" | "space" => KeyCode::Space,
        "home" => KeyCode::Home,
        "end" | "fim" => KeyCode::End,
        "insert" => KeyCode::Insert,
        "delete" => KeyCode::Delete,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "'" | "backquote" | "crase" => KeyCode::Backquote,
        "shift" => KeyCode::ShiftLeft,
        "ctrl" => KeyCode::ControlLeft,
        _ => return None,
    })
}

pub fn run_gpu_window(mut config: Config) -> Result<(), String> {
    let live = Live::new(config.resolution as usize);
    let pending_resize = Arc::new(Mutex::new(None));
    let pending_layout = Arc::new(Mutex::new(None));
    let (tx_init, rx_init) = std::sync::mpsc::channel();

    let scale = config.scale;
    let adjust = config.adjust;
    let sharpness = config.sharpness;
    let dithering = config.dithering;
    let layout = config.layout;
    let filter = config.filter;
    let top_width = config.top_width;
    let atalho_tecla = config.atalho_painel_tecla.clone();
    let atalho_botao = config.atalho_painel_botao.clone();
    let worker_live = live.clone();
    let worker_resize = pending_resize.clone();
    let worker_layout = pending_layout.clone();
    let tela = EstadoTela::novo(LayoutCenas::carregar());
    let topo0 = Retangulo { x: 0.0, y: 0.0, largura: top_width, altura: 240.0 };
    let vista = Arc::new(Mutex::new(VistaPainel { tela, unica: layout == ScreenLayout::Single, miniatura: true, topo: topo0, retangulo: None, recortes: Vec::new() }));
    let worker_vista = vista.clone();
    let menu_estado = Arc::new(Mutex::new(crate::menu::EstadoMenuGpu::novo(&config, true)));
    let worker_menu = menu_estado.clone();
    const STACK: usize = 256 << 20;

    let worker = std::thread::Builder::new()
        .name("guest".into())
        .stack_size(STACK)
        .spawn(move || {
            let (presenter, shared_device) = match rx_init.recv() {
                Ok(res) => res,
                Err(_) => return 1,
            };
            config.shared_device = Some(shared_device);
            // fusão fase 0: a janela GPU também entra na sala de rede (--sala), como o main.rs faz no modo sem GPU
            let _connection = if let Some(address) = &config.sala {
                match config.conectar_sala(address) {
                    Ok(conn) => {
                        crate::info!("conectado à sala em {address} como {}", config.apelido);
                        Some(conn)
                    }
                    Err(error) => {
                        crate::error!("não foi possível conectar à sala em {address}: {error}");
                        worker_live.quit.store(true, Ordering::Relaxed);
                        return 1;
                    }
                }
            } else {
                None
            };
            let mut emu = match crate::loader::load(config) {
                Ok(emu) => emu,
                Err(message) => {
                    crate::error!("{message}");
                    worker_live.quit.store(true, Ordering::Relaxed);
                    return 1;
                }
            };
            if let Some(conn) = &_connection {
                emu.services.room = Some(conn.link());
            }
            emu.live = Some(worker_live.clone());
            emu.gpu_presenter = Some(presenter);
            emu.gpu_pending_resize = Some(worker_resize);
            emu.gpu_pending_layout = Some(worker_layout);
            emu.gpu_painel = Some(worker_vista);
            emu.gpu_menu = Some(worker_menu);

            crate::run::run(&mut emu);
            if let Some(log) = emu.ipc_log.as_mut() {
                use std::io::Write;
                let _ = log.flush();
            }
            if let Some(stat) = emu.stat_smooth.as_mut() {
                use std::io::Write;
                let _ = stat.flush();
            }
            if let Some(stat) = emu.stat_tempo.as_mut() {
                use std::io::Write;
                let _ = stat.writer.flush();
            }
            if let Some(stat) = emu.stat_draws.as_mut() {
                let tw = emu.pica.sem_par_twinned();
                stat.finish(tw);
            }
            if let (Some(path), Some(samples)) = (emu.config.wav.clone(), emu.wav.take()) {
                let mut bytes = Vec::with_capacity(44 + samples.len() * 4);
                let data = (samples.len() * 4) as u32;
                bytes.extend_from_slice(b"RIFF");
                bytes.extend_from_slice(&(36 + data).to_le_bytes());
                bytes.extend_from_slice(b"WAVEfmt ");
                bytes.extend_from_slice(&16u32.to_le_bytes());
                bytes.extend_from_slice(&1u16.to_le_bytes());
                bytes.extend_from_slice(&2u16.to_le_bytes());
                bytes.extend_from_slice(&32_728u32.to_le_bytes());
                bytes.extend_from_slice(&(32_728u32 * 4).to_le_bytes());
                bytes.extend_from_slice(&4u16.to_le_bytes());
                bytes.extend_from_slice(&16u16.to_le_bytes());
                bytes.extend_from_slice(b"data");
                bytes.extend_from_slice(&data.to_le_bytes());
                for [l, r] in &samples {
                    bytes.extend_from_slice(&l.to_le_bytes());
                    bytes.extend_from_slice(&r.to_le_bytes());
                }
                let _ = std::fs::write(&path, bytes);
                let peak = samples.iter().map(|[l, r]| (*l as i32).abs().max((*r as i32).abs())).max().unwrap_or(0);
                let loud = samples.iter().filter(|[l, r]| *l != 0 || *r != 0).count();
                println!("WAV {}: {} amostras ({:.1} s), pico {peak}, {loud} não-silenciosas", path.display(), samples.len(), samples.len() as f64 / 32_728.0);
            }
            println!("{}", crate::report::render(&emu));
            worker_live.quit.store(true, Ordering::Relaxed);
            0
        })
        .map_err(|e| format!("não consegui criar thread guest: {e}"))?;

    let event_loop = EventLoop::new().map_err(|e| format!("não criei event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::wait_duration(std::time::Duration::from_millis(4)));

    let mut app = App {
        scale,
        adjust,
        sharpness,
        dithering,
        window: None,
        cursor: (0.0, 0.0),
        mouse_down: false,
        pressed_keys: HashSet::new(),
        menu: menu_estado.clone(),
        live: live.clone(),
        gamepad: {
            let mut g = crate::gamepad::Gamepad::new();
            g.definir_atalho_painel(&atalho_botao);
            g
        },
        tecla_painel: parse_tecla(&atalho_tecla),
        pending_resize,
        pending_layout,
        tx_init: Some(tx_init),
        integer_scale: !adjust,
        layout,
        filter,
        show_thumbnail: true,
        top_width,
        vista,
        arrastando: None,
        ctrl: false,
        edicao: false,
        alca: None,
        edit_alvo: None,
    };

    let _ = event_loop.run_app(&mut app);

    live.quit.store(true, Ordering::Relaxed);
    let code = worker.join().unwrap_or(101);
    if code != 0 {
        return Err(format!("jogo terminou com código {code}"));
    }
    Ok(())
}

#[cfg(test)]
mod testes_atalho {
    use super::*;

    #[test]
    fn tecla_do_atalho_do_painel() {
        assert_eq!(parse_tecla("Tab"), Some(KeyCode::Tab));
        assert_eq!(parse_tecla(" f4 "), Some(KeyCode::F4));
        assert_eq!(parse_tecla("nenhuma"), None);
        assert_eq!(parse_tecla("Escape"), None);
    }
}
