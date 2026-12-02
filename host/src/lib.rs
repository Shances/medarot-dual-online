//! medarot-host: host nativo e headless para o código que o 3dsrecomp gerou do Medarot Dual.
//! Passo 2a: carrega a .so (ABI 8), monta a memória do 3DS, roda a entrada do jogo
//! e atende SVCs e IPC de serviços o bastante para o jogo avançar, registrando tudo.
//! Sem GPU, áudio ou janela.

#[macro_use]
pub mod log;
pub mod audio;
pub mod clock;
pub mod config;
pub mod config_jogo;
pub mod emu;
pub mod estado_jogo;
pub mod gamepad;
pub mod fonte_menu;
pub mod gpu;
pub mod hud_batalha;
pub mod interp;
pub mod ipc;
pub mod janela_gpu;
pub mod kernel;
pub mod live;
pub mod loader;
pub mod apelido;
pub mod menu;
pub mod memory;
pub mod oracle;
pub mod cenas;
pub mod painel;
pub mod recortes;
pub mod report;
pub mod romfs;
pub mod room;
pub mod run;
pub mod services;
pub mod stat_draws;
pub mod stat_tempo;
pub mod svc;
