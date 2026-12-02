//! Suporte a gamepad para o host do Medarot Dual usando gilrs.
//! Lê gamepad ativo (DualShock 4 / PS4 e compatíveis), filtra periféricos espúrios (como handbrake),
//! aplica deadzone radial e reescala suave no stick esquerdo e mapeia botões para os bits do 3DS.

use gilrs::{Axis, Button, EventType, GamepadId, Gilrs, MappingSource};

pub const DEADZONE: f32 = 0.15;

const IGNORED_TERMS: &[&str] = &[
    "handbrake",
    "wheel",
    "pedal",
    "throttle",
    "flight",
    "rudder",
];

const PREFERRED_TERMS: &[&str] = &[
    "wireless controller",
    "dualshock",
    "sony",
    "xbox",
    "gamepad",
    "ps4",
    "playstation",
];

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GamepadState {
    pub buttons: u32,
    pub circle_x: f32,
    pub circle_y: f32,
    /// o botão do atalho do painel acabou de ser apertado (só a borda de subida; ele não entra em `buttons`)
    pub atalho_painel: bool,
}

/// Converte o nome do botão do `config.toml` (`atalho_painel_botao`) em botão do gilrs.
/// `None` = desligado ("nenhum") ou nome desconhecido.
pub fn parse_botao(nome: &str) -> Option<Button> {
    match nome.trim().to_lowercase().as_str() {
        "start" | "options" => Some(Button::Start),
        "select" | "share" | "back" => Some(Button::Select),
        "l1" | "lb" => Some(Button::LeftTrigger),
        "r1" | "rb" => Some(Button::RightTrigger),
        "l2" | "lt" => Some(Button::LeftTrigger2),
        "r2" | "rt" => Some(Button::RightTrigger2),
        "l3" => Some(Button::LeftThumb),
        "r3" => Some(Button::RightThumb),
        "mode" | "ps" | "guide" => Some(Button::Mode),
        _ => None,
    }
}

/// Identifica se o nome do dispositivo contém termos de periféricos que não devem controlar o jogo.
pub fn is_ignored_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    IGNORED_TERMS.iter().any(|&term| lower.contains(term))
}

/// Identifica se o nome do dispositivo corresponde a um dos gamepads preferenciais.
pub fn is_preferred_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    PREFERRED_TERMS.iter().any(|&term| lower.contains(term))
}

/// Escolhe o melhor dispositivo entre os candidatos (id, nome, possui_mapeamento):
/// descarta sem mapeamento ou ignorados; prioriza os preferidos; senão o primeiro aceito.
pub fn select_best_device<ID: Copy, I>(devices: I) -> Option<ID>
where
    I: IntoIterator<Item = (ID, String, bool)>,
{
    let mut first_accepted: Option<ID> = None;
    for (id, name, has_mapping) in devices {
        if !has_mapping || is_ignored_name(&name) {
            continue;
        }
        if is_preferred_name(&name) {
            return Some(id);
        }
        if first_accepted.is_none() {
            first_accepted = Some(id);
        }
    }
    first_accepted
}

/// Helper para buscar o melhor dispositivo conectado no gilrs.
fn find_best_gamepad(gilrs: &Gilrs) -> Option<GamepadId> {
    let devices = gilrs.gamepads().map(|(id, pad)| {
        (
            id,
            pad.name().to_string(),
            pad.mapping_source() != MappingSource::None,
        )
    });
    select_best_device(devices)
}

/// Aplica deadzone radial de `deadzone` e reescala suave de [deadzone, 1.0] para [0.0, 1.0].
pub fn apply_deadzone_and_rescale(x: f32, y: f32, deadzone: f32) -> (f32, f32) {
    let magnitude = (x * x + y * y).sqrt();
    if magnitude <= deadzone {
        (0.0, 0.0)
    } else {
        let clamped_mag = magnitude.min(1.0);
        let factor = ((clamped_mag - deadzone) / (1.0 - deadzone)) / magnitude;
        (
            (x * factor).clamp(-1.0, 1.0),
            (y * factor).clamp(-1.0, 1.0),
        )
    }
}

/// Mapeia botões padrão do gilrs para os bits de botão do 3DS.
/// Bits: A=0, B=1, SELECT=2, START=3, RIGHT=4, LEFT=5, UP=6, DOWN=7, R=8, L=9, X=10, Y=11.
pub fn button_to_bit(button: Button) -> Option<u32> {
    match button {
        Button::East => Some(0),         // Círculo -> A (bit 0)
        Button::South => Some(1),        // Xis -> B (bit 1)
        Button::Select => Some(2),       // Select (Share) -> SELECT (bit 2)
        Button::Start => Some(3),        // Start (Options) -> START (bit 3)
        Button::DPadRight => Some(4),    // Direcional Direita -> RIGHT (bit 4)
        Button::DPadLeft => Some(5),     // Direcional Esquerda -> LEFT (bit 5)
        Button::DPadUp => Some(6),       // Direcional Cima -> UP (bit 6)
        Button::DPadDown => Some(7),     // Direcional Baixo -> DOWN (bit 7)
        Button::RightTrigger => Some(8), // R1 -> R (bit 8)
        Button::LeftTrigger => Some(9),  // L1 -> L (bit 9)
        Button::North => Some(10),       // Triângulo -> X (bit 10)
        Button::West => Some(11),        // Quadrado -> Y (bit 11)
        _ => None,
    }
}

pub struct Gamepad {
    gilrs: Option<Gilrs>,
    active_id: Option<GamepadId>,
    /// botão que mostra/esconde o painel; é retirado dos botões enviados ao jogo
    atalho_painel: Option<Button>,
    atalho_estava_apertado: bool,
}

impl Default for Gamepad {
    fn default() -> Self {
        Self::new()
    }
}

impl Gamepad {
    pub fn new() -> Self {
        let gilrs = Gilrs::new()
            .inspect_err(|error| log::warn!("gamepads não disponíveis: {error}"))
            .ok();
        let mut gp = Self {
            gilrs,
            active_id: None,
            atalho_painel: None,
            atalho_estava_apertado: false,
        };
        gp.recalculate_active();
        gp
    }

    /// Define o botão do atalho do painel (nome do `config.toml`).
    pub fn definir_atalho_painel(&mut self, nome: &str) {
        self.atalho_painel = parse_botao(nome);
    }

    fn recalculate_active(&mut self) {
        self.active_id = self.gilrs.as_ref().and_then(find_best_gamepad);
        if let (Some(gilrs), Some(id)) = (&self.gilrs, self.active_id) {
            log::info!("gamepad ativo selecionado: {} ({id})", gilrs.gamepad(id).name());
        }
    }

    /// Esvazia a fila de eventos do gilrs e lê o estado atual do controle ativo.
    pub fn poll(&mut self) -> GamepadState {
        let Some(gilrs) = &mut self.gilrs else {
            return GamepadState::default();
        };

        let mut connection_changed = false;
        while let Some(event) = gilrs.next_event() {
            match event.event {
                EventType::Connected => {
                    log::info!("gamepad conectado: {} ({})", gilrs.gamepad(event.id).name(), event.id);
                    connection_changed = true;
                }
                EventType::Disconnected => {
                    log::info!("gamepad desconectado: {}", event.id);
                    connection_changed = true;
                }
                _ => {}
            }
        }

        if connection_changed || self.active_id.is_none() {
            self.active_id = find_best_gamepad(gilrs);
            if let Some(id) = self.active_id {
                log::info!("gamepad ativo selecionado: {} ({id})", gilrs.gamepad(id).name());
            }
        }

        let Some(active_id) = self.active_id else {
            return GamepadState::default();
        };

        let pad = gilrs.gamepad(active_id);
        if !pad.is_connected() {
            self.active_id = None;
            return GamepadState::default();
        }

        let mut atalho_apertado = false;
        let mut buttons = 0u32;
        const BUTTONS_TO_POLL: &[Button] = &[
            Button::East,
            Button::South,
            Button::Select,
            Button::Start,
            Button::DPadRight,
            Button::DPadLeft,
            Button::DPadUp,
            Button::DPadDown,
            Button::RightTrigger,
            Button::LeftTrigger,
            Button::North,
            Button::West,
        ];
        if let Some(atalho) = self.atalho_painel {
            atalho_apertado = pad.is_pressed(atalho);
        }
        let atalho_borda = atalho_apertado && !self.atalho_estava_apertado;
        self.atalho_estava_apertado = atalho_apertado;
        for &btn in BUTTONS_TO_POLL {
            if Some(btn) == self.atalho_painel {
                continue; // o botão do atalho não chega ao jogo
            }
            if pad.is_pressed(btn) {
                if let Some(bit) = button_to_bit(btn) {
                    buttons |= 1 << bit;
                }
            }
        }

        // Suporte para direcionais analógicos (DPadX / DPadY)
        if pad.value(Axis::DPadX) > 0.5 {
            buttons |= 1 << 4;
        } else if pad.value(Axis::DPadX) < -0.5 {
            buttons |= 1 << 5;
        }
        if pad.value(Axis::DPadY) > 0.5 {
            buttons |= 1 << 6;
        } else if pad.value(Axis::DPadY) < -0.5 {
            buttons |= 1 << 7;
        }

        let raw_x = pad.value(Axis::LeftStickX);
        let raw_y = pad.value(Axis::LeftStickY);
        let (circle_x, circle_y) = apply_deadzone_and_rescale(raw_x, raw_y, DEADZONE);

        GamepadState {
            buttons,
            circle_x,
            circle_y,
            atalho_painel: atalho_borda,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_device_selection_and_name_filter() {
        assert!(is_ignored_name("USB Analog Handbrake"));
        assert!(is_ignored_name("Logitech G29 Racing Wheel"));
        assert!(is_ignored_name("Thrustmaster T3PA Pedal"));
        assert!(is_ignored_name("CH Throttle Quadrant"));
        assert!(is_ignored_name("Flight Stick Pro"));
        assert!(is_ignored_name("CH Rudder Pedals"));
        assert!(!is_ignored_name("Sony Wireless Controller"));
        assert!(!is_ignored_name("Generic Gamepad"));

        assert!(is_preferred_name("Sony Interactive Entertainment Wireless Controller"));
        assert!(is_preferred_name("Wireless Controller"));
        assert!(is_preferred_name("DualShock 4"));
        assert!(is_preferred_name("Xbox 360 Controller"));
        assert!(is_preferred_name("PlayStation 4 Controller"));
        assert!(!is_preferred_name("Unknown Brand Controller"));

        let candidates = vec![
            (1, "USB Analog Handbrake".to_string(), true),
            (2, "Generic Device Without Mapping".to_string(), false),
            (3, "Standard HID Game Controller".to_string(), true),
            (4, "Sony Interactive Entertainment Wireless Controller".to_string(), true),
        ];

        // Deve ignorar 1 (handbrake) e 2 (sem mapping), e preferir 4 sobre 3.
        let selected = select_best_device(candidates);
        assert_eq!(selected, Some(4));

        let candidates_fallback = vec![
            (10, "USB Analog Handbrake".to_string(), true),
            (20, "Standard Generic Controller".to_string(), true),
            (30, "Another Generic Pad".to_string(), true),
        ];
        // Sem termos preferenciais, seleciona o primeiro válido (20).
        let selected_fallback = select_best_device(candidates_fallback);
        assert_eq!(selected_fallback, Some(20));

        let candidates_none: Vec<(i32, String, bool)> = vec![
            (1, "USB Handbrake".to_string(), true),
            (2, "Unmapped Gamepad".to_string(), false),
        ];
        assert_eq!(select_best_device(candidates_none), None);
    }

    #[test]
    fn test_deadzone_and_rescaling() {
        // Dentro da deadzone: repouso absoluto ou pequenos ruídos -> (0.0, 0.0)
        assert_eq!(apply_deadzone_and_rescale(0.0, 0.0, DEADZONE), (0.0, 0.0));
        assert_eq!(apply_deadzone_and_rescale(0.10, 0.0, DEADZONE), (0.0, 0.0));
        assert_eq!(apply_deadzone_and_rescale(0.0, -0.14, DEADZONE), (0.0, 0.0));
        // Vetor diagonal com módulo ~0.1414 <= 0.15
        assert_eq!(apply_deadzone_and_rescale(0.10, 0.10, DEADZONE), (0.0, 0.0));

        // Módulo no limite 1.0 -> permanece 1.0 (ou -1.0)
        let (x, y) = apply_deadzone_and_rescale(1.0, 0.0, DEADZONE);
        assert!((x - 1.0).abs() < 1e-6);
        assert_eq!(y, 0.0);

        let (x, y) = apply_deadzone_and_rescale(0.0, -1.0, DEADZONE);
        assert_eq!(x, 0.0);
        assert!((y - (-1.0)).abs() < 1e-6);

        // Ponto intermediário: magnitude 0.575 com deadzone 0.15 reescala para 0.5 exato
        // (0.575 - 0.15) / (1.0 - 0.15) = 0.425 / 0.85 = 0.5
        let (x, y) = apply_deadzone_and_rescale(0.575, 0.0, DEADZONE);
        assert!((x - 0.5).abs() < 1e-6);
        assert_eq!(y, 0.0);

        // Clamping acima de 1.0
        let (x, _) = apply_deadzone_and_rescale(1.2, 0.0, DEADZONE);
        assert_eq!(x, 1.0);
    }

    #[test]
    fn parse_botao_do_atalho() {
        assert_eq!(parse_botao("Start"), Some(Button::Start));
        assert_eq!(parse_botao(" select "), Some(Button::Select));
        assert_eq!(parse_botao("L2"), Some(Button::LeftTrigger2));
        assert_eq!(parse_botao("nenhum"), None);
        assert_eq!(parse_botao(""), None);
    }

    #[test]
    fn test_button_to_bit_mapping() {
        assert_eq!(button_to_bit(Button::East), Some(0));         // A
        assert_eq!(button_to_bit(Button::South), Some(1));        // B
        assert_eq!(button_to_bit(Button::Select), Some(2));       // SELECT
        assert_eq!(button_to_bit(Button::Start), Some(3));        // START
        assert_eq!(button_to_bit(Button::DPadRight), Some(4));    // RIGHT
        assert_eq!(button_to_bit(Button::DPadLeft), Some(5));     // LEFT
        assert_eq!(button_to_bit(Button::DPadUp), Some(6));       // UP
        assert_eq!(button_to_bit(Button::DPadDown), Some(7));     // DOWN
        assert_eq!(button_to_bit(Button::RightTrigger), Some(8)); // R
        assert_eq!(button_to_bit(Button::LeftTrigger), Some(9));  // L
        assert_eq!(button_to_bit(Button::North), Some(10));       // X
        assert_eq!(button_to_bit(Button::West), Some(11));        // Y

        // Botões sem ação devem retornar None
        assert_eq!(button_to_bit(Button::LeftTrigger2), None);  // L2
        assert_eq!(button_to_bit(Button::RightTrigger2), None); // R2
        assert_eq!(button_to_bit(Button::LeftThumb), None);
        assert_eq!(button_to_bit(Button::RightThumb), None);
        assert_eq!(button_to_bit(Button::Mode), None);
        assert_eq!(button_to_bit(Button::Unknown), None);
    }
}
