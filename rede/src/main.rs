//! Binário do servidor de sala para conexões em rede do Medarot Dual.
//! Uso: sala-medarot [--porta N] [--nome NOME] [--senha S] [--max 4]

use std::env;
use std::process;
use sala_medarot::room::{Server, DEFAULT_PORT};

struct Config {
    porta: u16,
    nome: String,
    senha: String,
    max: usize,
}

fn exibir_ajuda() {
    println!("Uso: sala-medarot [OPÇÕES]");
    println!();
    println!("Opções:");
    println!("  --porta, -p N     Porta TCP para escutar conexões (padrão: {})", DEFAULT_PORT);
    println!("  --nome, -n NOME   Nome de exibição da sala (padrão: \"Medarot Dual\")");
    println!("  --senha, -s SENHA Senha exigida para entrada (padrão: nenhuma)");
    println!("  --max, -m N       Número máximo de membros na sala (padrão: 4, mínimo: 2)");
    println!("  --ajuda, -h       Exibe esta mensagem de ajuda");
}

fn interpretar_argumentos() -> Result<Config, String> {
    let mut porta = DEFAULT_PORT;
    let mut nome = "Medarot Dual".to_string();
    let mut senha = String::new();
    let mut max = 4usize;

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];

        if arg == "--ajuda" || arg == "-h" || arg == "--help" {
            exibir_ajuda();
            process::exit(0);
        } else if arg == "--porta" || arg == "-p" {
            i += 1;
            if i >= args.len() {
                return Err("Argumento faltando para --porta".into());
            }
            porta = args[i]
                .parse::<u16>()
                .map_err(|e| format!("Porta inválida '{}': {e}", args[i]))?;
        } else if let Some(valor) = arg.strip_prefix("--porta=") {
            porta = valor
                .parse::<u16>()
                .map_err(|e| format!("Porta inválida '{valor}': {e}"))?;
        } else if arg == "--nome" || arg == "-n" {
            i += 1;
            if i >= args.len() {
                return Err("Argumento faltando para --nome".into());
            }
            nome = args[i].clone();
        } else if let Some(valor) = arg.strip_prefix("--nome=") {
            nome = valor.to_string();
        } else if arg == "--senha" || arg == "-s" {
            i += 1;
            if i >= args.len() {
                return Err("Argumento faltando para --senha".into());
            }
            senha = args[i].clone();
        } else if let Some(valor) = arg.strip_prefix("--senha=") {
            senha = valor.to_string();
        } else if arg == "--max" || arg == "-m" {
            i += 1;
            if i >= args.len() {
                return Err("Argumento faltando para --max".into());
            }
            max = args[i]
                .parse::<usize>()
                .map_err(|e| format!("Valor máximo inválido '{}': {e}", args[i]))?;
        } else if let Some(valor) = arg.strip_prefix("--max=") {
            max = valor
                .parse::<usize>()
                .map_err(|e| format!("Valor máximo inválido '{valor}': {e}"))?;
        } else {
            return Err(format!("Argumento desconhecido: '{arg}'. Use --ajuda para opções."));
        }
        i += 1;
    }

    Ok(Config {
        porta,
        nome,
        senha,
        max,
    })
}

fn main() {
    let config = match interpretar_argumentos() {
        Ok(cfg) => cfg,
        Err(erro) => {
            eprintln!("Erro: {erro}");
            exibir_ajuda();
            process::exit(1);
        }
    };

    println!("================================================");
    println!("     Servidor de Sala - Medarot Dual (3DS)      ");
    println!("================================================");
    println!("Nome da sala:       {}", config.nome);
    println!("Porta configurada:  {}", config.porta);
    println!("Limite de membros:  {}", config.max.max(2));
    println!(
        "Protegida por senha: {}",
        if config.senha.is_empty() {
            "não"
        } else {
            "sim"
        }
    );

    let server = match Server::start(config.porta, &config.nome, &config.senha, config.max) {
        Ok(srv) => srv,
        Err(erro) => {
            eprintln!("[servidor] Falha ao iniciar servidor na porta {}: {erro}", config.porta);
            process::exit(1);
        }
    };

    println!("[servidor] Servidor ativo e pronto na porta {}.", server.port());
    println!("[servidor] Pressione Ctrl+C para encerrar a execução.");

    // Mantém a thread principal aguardando enquanto as threads de atendimento operam
    std::thread::park();
}
