//! o binário medarot-host: lê a linha de comando, carrega o jogo, roda e imprime o relatório

use medarot_host::config::Config;
use medarot_host::log::{self, Level};

/// pilha da thread que roda o jogo: o código gerado usa a pilha C para as chamadas do guest
/// (recomp_abi::STACK, 1 MiB, abaixo do quadro do laço) e os callbacks rodam abaixo disso
const STACK: usize = 256 << 20;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("off")).init();
    let config = match Config::parse(std::env::args().skip(1)) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    log::set_level(match config.verbosity {
        0 => Level::Info,
        1 => Level::Debug,
        _ => Level::Trace,
    });
    if let Some(path) = &config.log {
        match std::fs::File::create(path) {
            Ok(file) => log::set_file(file),
            Err(error) => {
                eprintln!("não consegui criar o log {}: {error}", path.display());
                std::process::exit(2);
            }
        }
    }
    if config.window_gpu {
        if let Err(error) = medarot_host::janela_gpu::run_gpu_window(config) {
            eprintln!("janela GPU: {error}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    let live = config.window.then(|| medarot_host::live::Live::new(config.resolution as usize));
    let (window, scale) = (live.clone(), config.scale);
    // o Emu tem ponteiros crus (não é Send), então nasce e morre dentro da thread
    let worker = std::thread::Builder::new().name("guest".into()).stack_size(STACK).spawn(move || {
        let _connection = if let Some(address) = &config.sala {
            match config.conectar_sala(address) {
                Ok(conn) => {
                    medarot_host::info!("conectado à sala em {address} como {}", config.apelido);
                    Some(conn)
                }
                Err(error) => {
                    medarot_host::error!("não foi possível conectar à sala em {address}: {error}");
                    return 1;
                }
            }
        } else {
            None
        };
        let mut emu = match medarot_host::loader::load(config) {
            Ok(emu) => emu,
            Err(message) => {
                medarot_host::error!("{message}");
                return 1;
            }
        };
        if let Some(conn) = &_connection {
            emu.services.room = Some(conn.link());
        }
        emu.live = live;
        medarot_host::run::run(&mut emu);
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
        println!("{}", medarot_host::report::render(&emu));
        if let Some(live) = &emu.live {
            live.quit.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        0
    });
    // a janela precisa da thread principal
    if let Some(live) = &window {
        if let Err(error) = medarot_host::live::run_window(live, scale) {
            eprintln!("janela: {error}");
            live.quit.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let code = match worker.map(|handle| handle.join()) {
        Ok(Ok(code)) => code,
        Ok(Err(_)) => {
            eprintln!("a thread do jogo entrou em pânico");
            101
        }
        Err(error) => {
            eprintln!("não consegui criar a thread do jogo: {error}");
            2
        }
    };
    std::process::exit(code);
}
