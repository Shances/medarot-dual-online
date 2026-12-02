//! janela ao vivo: as duas telas do 3DS num quadro só, entrada pelo teclado e mouse.
//! O jogo roda na thread "guest"; esta thread (a principal) mostra o último quadro e escreve a entrada.
//! Teclas (as mesmas do Zakuro): A/B/X/Y = X/Z/S/A, L/R = Q/W, Start/Select = Enter/Backspace,
//! direcional = setas, analógico = I/J/K/L, toque = clicar na tela de baixo. F11 não; Esc fecha.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::services::hid::InputState;

pub const WIDTH: usize = 400;
pub const HEIGHT: usize = 480;

pub struct Live {
    pub input: Mutex<InputState>,
    /// o quadro (cima em 0, baixo centralizada embaixo), 0x00RRGGBB
    pub frame: Mutex<Vec<u32>>,
    pub resolution: usize,
    pub quit: AtomicBool,
    /// F12: pede uma foto (PNG) da tela apresentada em capturas_fotos/
    pub shot: AtomicBool,
    pub frames_shown: Mutex<u64>,
}

impl Live {
    pub fn new(resolution: usize) -> Arc<Live> {
        let res = resolution.max(1);
        Arc::new(Live {
            input: Mutex::new(InputState::default()),
            frame: Mutex::new(vec![0; (WIDTH * res) * (HEIGHT * res)]),
            resolution: res,
            quit: AtomicBool::new(false),
            shot: AtomicBool::new(false),
            frames_shown: Mutex::new(0),
        })
    }

    /// o guest publica as duas telas (top e bottom RGBA em resolução normal ou escalada)
    pub fn publish(&self, top: &[u8], top_w: u32, top_h: u32, bottom: &[u8], bot_w: u32, bot_h: u32) {
        let res = self.resolution;
        let fw = WIDTH * res;
        let fh = HEIGHT * res;
        let mut frame = self.frame.lock().unwrap();
        if frame.len() != fw * fh {
            frame.resize(fw * fh, 0);
        }
        let top_w = top_w as usize;
        let top_h = top_h as usize;
        let top_lines = top_h.min(240 * res);
        let top_cols = top_w.min(fw);
        for y in 0..top_lines {
            for x in 0..top_cols {
                let i = (y * top_w + x) * 4;
                frame[y * fw + x] = ((top[i] as u32) << 16) | ((top[i + 1] as u32) << 8) | top[i + 2] as u32;
            }
        }
        let bot_w = bot_w as usize;
        let bot_h = bot_h as usize;
        let bot_lines = bot_h.min(240 * res);
        let margin = (fw.saturating_sub(bot_w)) / 2;
        let bot_y_start = 240 * res;
        for y in 0..bot_lines {
            let row = (bot_y_start + y) * fw;
            for x in 0..margin {
                frame[row + x] = 0;
            }
            for x in 0..bot_w.min(fw - margin) {
                let i = (y * bot_w + x) * 4;
                frame[row + margin + x] = ((bottom[i] as u32) << 16) | ((bottom[i + 1] as u32) << 8) | bottom[i + 2] as u32;
            }
            for x in (margin + bot_w)..fw {
                frame[row + x] = 0;
            }
        }
        *self.frames_shown.lock().unwrap() += 1;
    }
}

/// a janela, na thread principal, até Esc, fechar ou o guest acabar
pub fn run_window(live: &Arc<Live>, scale: usize) -> Result<(), String> {
    use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
    let res = live.resolution;
    let fw = WIDTH * res;
    let fh = HEIGHT * res;
    let (w, h) = (fw * scale, fh * scale);
    let mut window = Window::new("Medarot Dual (host próprio)", w, h, WindowOptions::default()).map_err(|e| e.to_string())?;
    window.set_target_fps(60);
    let mut big = vec![0u32; w * h];
    let mut gamepad = crate::gamepad::Gamepad::new();
    while window.is_open() && !window.is_key_down(Key::Escape) && !live.quit.load(Ordering::Relaxed) {
        // entrada
        let mut buttons = 0u32;
        let map = [
            (Key::X, 0), (Key::Z, 1), (Key::Backspace, 2), (Key::Enter, 3), (Key::Right, 4), (Key::Left, 5), (Key::Up, 6), (Key::Down, 7),
            (Key::W, 8), (Key::Q, 9), (Key::S, 10), (Key::A, 11),
        ];
        for (key, bit) in map {
            if window.is_key_down(key) {
                buttons |= 1 << bit;
            }
        }
        let axis = |plus: Key, minus: Key| (window.is_key_down(plus) as i32 - window.is_key_down(minus) as i32) as f32;
        let touch = if window.get_mouse_down(MouseButton::Left) {
            window.get_mouse_pos(MouseMode::Discard).and_then(|(mx, my)| {
                let total_scale = (scale * res) as i32;
                let (x, y) = (mx as i32 / total_scale, my as i32 / total_scale);
                let (bx, by) = (x - 40, y - 240);
                (0..320).contains(&bx).then_some(()).and((0..240).contains(&by).then_some((bx as u16, by as u16)))
            })
        } else {
            None
        };
        let gp = gamepad.poll();
        let buttons = buttons | gp.buttons;
        let kbd_x = axis(Key::L, Key::J);
        let kbd_y = axis(Key::I, Key::K);
        let circle_x = if gp.circle_x.abs() > kbd_x.abs() { gp.circle_x } else { kbd_x };
        let circle_y = if gp.circle_y.abs() > kbd_y.abs() { gp.circle_y } else { kbd_y };
        *live.input.lock().unwrap() = InputState { buttons, circle_x, circle_y, touch };
        // imagem
        {
            let frame = live.frame.lock().unwrap();
            if scale == 1 {
                big.copy_from_slice(&frame);
            } else {
                for y in 0..h {
                    let row = (y / scale) * fw;
                    for x in 0..w {
                        big[y * w + x] = frame[row + x / scale];
                    }
                }
            }
        }
        window.update_with_buffer(&big, w, h).map_err(|e| e.to_string())?;
    }
    live.quit.store(true, Ordering::Relaxed);
    Ok(())
}
