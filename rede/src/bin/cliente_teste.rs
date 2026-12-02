//! Cliente de teste e verificação de troca de mensagens.
//! Dois clientes fictícios conectam-se à sala, um envia pacote unicast e o outro broadcast,
//! e o programa confere a entrega e integridade dos dados. Sai com código 0 (sucesso) ou 1 (falha).

use std::env;
use std::process;
use std::thread;
use std::time::{Duration, Instant};

use sala_medarot::room::{Connection, Link, Mac, Server, BROADCAST};

fn aguardar_pacote(link: &Link, limite: Duration) -> Option<(Mac, Vec<u8>)> {
    let inicio = Instant::now();
    while inicio.elapsed() < limite {
        let pacotes = link.receive();
        if let Some(primeiro) = pacotes.into_iter().next() {
            return Some(primeiro);
        }
        thread::sleep(Duration::from_millis(10));
    }
    None
}

fn executar_teste(endereco: &str, senha: &str) -> Result<(), String> {
    println!("[teste] Conectando primeiro cliente fictício (\"Cliente-Alfa\")...");
    let cliente1 = Connection::join(endereco, "Cliente-Alfa", senha)
        .map_err(|e| format!("Falha ao conectar Cliente-Alfa: {e}"))?;
    let mac1 = cliente1.mac();
    println!(
        "[teste] Cliente-Alfa conectado com sucesso. MAC: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        mac1[0], mac1[1], mac1[2], mac1[3], mac1[4], mac1[5]
    );

    println!("[teste] Conectando segundo cliente fictício (\"Cliente-Beta\")...");
    let cliente2 = Connection::join(endereco, "Cliente-Beta", senha)
        .map_err(|e| format!("Falha ao conectar Cliente-Beta: {e}"))?;
    let mac2 = cliente2.mac();
    println!(
        "[teste] Cliente-Beta conectado com sucesso. MAC: {:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        mac2[0], mac2[1], mac2[2], mac2[3], mac2[4], mac2[5]
    );

    if mac1 == mac2 {
        return Err("Ambos os clientes receberam o mesmo endereço MAC!".into());
    }

    let link1 = cliente1.link();
    let link2 = cliente2.link();

    // 1. Teste de pacote Unicast: Cliente 1 -> Cliente 2
    let carga_unicast = b"MEDAROT_DUAL_UNICAST_PAYLOAD_DADOS_12345".to_vec();
    println!("[teste] Enviando pacote Unicast de Alfa diretamente para Beta...");
    link1.send(mac2, carga_unicast.clone());

    match aguardar_pacote(&link2, Duration::from_secs(3)) {
        Some((remetente, corpo)) => {
            if remetente != mac1 {
                return Err(format!(
                    "Remetente do unicast incorreto! Esperado: {mac1:?}, recebido: {remetente:?}"
                ));
            }
            if corpo != carga_unicast {
                return Err("Conteúdo da carga unicast recebida divergiu do enviado!".into());
            }
            println!("[teste] Sucesso: Pacote Unicast recebido intacto por Beta.");
        }
        None => return Err("Tempo esgotado aguardando pacote Unicast em Beta!".into()),
    }

    // Verifica que o remetente (Alfa) não recebeu seu próprio pacote unicast
    if !link1.receive().is_empty() {
        return Err("Cliente-Alfa recebeu indevidamente seu próprio pacote unicast!".into());
    }

    // 2. Teste de pacote Broadcast: Cliente 2 -> Todos (esperado em Cliente 1)
    let carga_broadcast = b"MEDAROT_DUAL_BROADCAST_BEACON_TODOS_67890".to_vec();
    println!("[teste] Enviando pacote Broadcast de Beta para todos na sala...");
    link2.send(BROADCAST, carga_broadcast.clone());

    match aguardar_pacote(&link1, Duration::from_secs(3)) {
        Some((remetente, corpo)) => {
            if remetente != mac2 {
                return Err(format!(
                    "Remetente do broadcast incorreto! Esperado: {mac2:?}, recebido: {remetente:?}"
                ));
            }
            if corpo != carga_broadcast {
                return Err("Conteúdo da carga broadcast recebida divergiu do enviado!".into());
            }
            println!("[teste] Sucesso: Pacote Broadcast recebido intacto por Alfa.");
        }
        None => return Err("Tempo esgotado aguardando pacote Broadcast em Alfa!".into()),
    }

    // Verifica que Beta não recebeu eco do seu próprio broadcast
    if !link2.receive().is_empty() {
        return Err("Cliente-Beta recebeu eco do seu próprio broadcast!".into());
    }

    Ok(())
}

fn main() {
    let mut endereco: Option<String> = None;
    let mut senha = String::new();

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--endereco" || arg == "-e" {
            i += 1;
            if i < args.len() {
                endereco = Some(args[i].clone());
            }
        } else if let Some(val) = arg.strip_prefix("--endereco=") {
            endereco = Some(val.to_string());
        } else if arg == "--porta" || arg == "-p" {
            i += 1;
            if i < args.len() {
                endereco = Some(format!("127.0.0.1:{}", args[i]));
            }
        } else if let Some(val) = arg.strip_prefix("--porta=") {
            endereco = Some(format!("127.0.0.1:{val}"));
        } else if arg == "--senha" || arg == "-s" {
            i += 1;
            if i < args.len() {
                senha = args[i].clone();
            }
        } else if let Some(val) = arg.strip_prefix("--senha=") {
            senha = val.to_string();
        } else if arg == "--ajuda" || arg == "-h" {
            println!("Uso: cliente_teste [--endereco IP:PORTA] [--porta PORTA] [--senha SENHA]");
            println!("Se nenhum endereço for fornecido, um servidor efêmero local será criado automaticamente.");
            process::exit(0);
        }
        i += 1;
    }

    // Se nenhum endereço for informado, inicia um servidor efêmero temporário para o teste
    let _servidor_temporario = if endereco.is_none() {
        println!("[teste] Nenhum servidor externo especificado. Iniciando servidor efêmero em 127.0.0.1:0...");
        match Server::start(0, "Sala-Teste-Integracao", &senha, 4) {
            Ok(servidor) => {
                let porta = servidor.port();
                endereco = Some(format!("127.0.0.1:{porta}"));
                println!("[teste] Servidor efêmero ativo na porta {porta}.");
                Some(servidor)
            }
            Err(e) => {
                eprintln!("[teste] Erro ao subir servidor efêmero: {e}");
                process::exit(1);
            }
        }
    } else {
        None
    };

    let destino = endereco.unwrap();
    println!("[teste] Iniciando verificação contra {destino}...");

    match executar_teste(&destino, &senha) {
        Ok(()) => {
            println!("======================================================");
            println!("[teste] RESULTADO: SUCESSO! Todos os testes passaram.");
            println!("======================================================");
            process::exit(0);
        }
        Err(erro) => {
            eprintln!("======================================================");
            eprintln!("[teste] RESULTADO: FALHA! {erro}");
            eprintln!("======================================================");
            process::exit(1);
        }
    }
}
