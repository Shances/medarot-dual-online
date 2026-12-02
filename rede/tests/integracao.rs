use std::thread;
use std::time::{Duration, Instant};

use sala_medarot::room::{Connection, Link, Mac, Server, BROADCAST};

fn esperar_pacotes(link: &Link, limite: Duration) -> Vec<(Mac, Vec<u8>)> {
    let inicio = Instant::now();
    while inicio.elapsed() < limite {
        let pacotes = link.receive();
        if !pacotes.is_empty() {
            return pacotes;
        }
        thread::sleep(Duration::from_millis(5));
    }
    Vec::new()
}

fn esperar_condicao<F: Fn() -> bool>(limite: Duration, f: F) -> bool {
    let inicio = Instant::now();
    while inicio.elapsed() < limite {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn teste_integracao_cenario_completo_duas_conexoes() {
    // 1. Sobe o servidor em porta efêmera (0)
    let servidor = Server::start(0, "Medarot-Arena", "", 4).expect("Servidor deve iniciar em porta efêmera");
    let endereco = format!("127.0.0.1:{}", servidor.port());

    // 2. Dois clientes conectam-se
    let cliente1 = Connection::join(&endereco, "Jogador-1", "").expect("Jogador-1 deve conectar");
    let cliente2 = Connection::join(&endereco, "Jogador-2", "").expect("Jogador-2 deve conectar");

    // Valida MACs atribuídos
    assert_ne!(cliente1.mac(), cliente2.mac(), "MACs devem ser únicos");
    assert_eq!(&cliente1.mac()[..3], &[0x02, 0x5A, 0x4B], "Prefixo Zakuro MAC correto");

    // Valida anúncio de membros
    assert!(
        esperar_condicao(Duration::from_secs(2), || cliente1.members().len() == 2),
        "Cliente 1 deve enxergar 2 membros"
    );
    assert_eq!(servidor.members().len(), 2, "Servidor deve registrar 2 membros");

    let link1 = cliente1.link();
    let link2 = cliente2.link();

    // 3. Jogador 1 envia pacote Unicast para Jogador 2
    let payload_unicast = b"PACOTE_BATALHA_MEDAROT_DUAL_A_PARA_B".to_vec();
    link1.send(cliente2.mac(), payload_unicast.clone());

    let recebidos2 = esperar_pacotes(&link2, Duration::from_secs(2));
    assert_eq!(recebidos2.len(), 1, "Jogador 2 deve receber exatamente 1 pacote");
    assert_eq!(recebidos2[0].0, cliente1.mac(), "Remetente do unicast deve ser Jogador 1");
    assert_eq!(recebidos2[0].1, payload_unicast, "Carga unicast deve conferir");

    // Jogador 1 não deve ter recebido seu próprio unicast
    assert!(link1.receive().is_empty(), "Jogador 1 não deve receber eco do próprio unicast");

    // 4. Jogador 2 envia pacote Broadcast para a sala
    let payload_broadcast = b"BEACON_MEDAROT_DISCOVERY_TODOS".to_vec();
    link2.send(BROADCAST, payload_broadcast.clone());

    let recebidos1 = esperar_pacotes(&link1, Duration::from_secs(2));
    assert_eq!(recebidos1.len(), 1, "Jogador 1 deve receber exatamente 1 pacote broadcast");
    assert_eq!(recebidos1[0].0, cliente2.mac(), "Remetente do broadcast deve ser Jogador 2");
    assert_eq!(recebidos1[0].1, payload_broadcast, "Carga broadcast deve conferir");

    // Jogador 2 não deve ter recebido eco de seu broadcast
    assert!(link2.receive().is_empty(), "Jogador 2 não deve receber eco do próprio broadcast");

    // 5. Tentativa de conexão com nickname duplicado deve ser recusada
    let conexao_duplicada = Connection::join(&endereco, "Jogador-1", "");
    assert!(conexao_duplicada.is_err(), "Nickname duplicado deve ser recusado");

    // 6. Desconexão de um cliente
    drop(cliente2);
    assert!(
        esperar_condicao(Duration::from_secs(2), || servidor.members().len() == 1),
        "Servidor deve atualizar para 1 membro após desconexão"
    );
    assert!(
        esperar_condicao(Duration::from_secs(2), || cliente1.members().len() == 1),
        "Cliente 1 restante deve enxergar 1 membro"
    );
}

#[test]
fn teste_integracao_autenticacao_senha() {
    let servidor = Server::start(0, "Sala-Fechada", "senha_secreta_123", 2)
        .expect("Servidor com senha deve iniciar");
    let endereco = format!("127.0.0.1:{}", servidor.port());

    // Tentativa com senha errada
    let erro_senha = Connection::join(&endereco, "Invasor", "senha_errada");
    assert!(erro_senha.is_err(), "Senha errada deve ser recusada");

    // Tentativa com senha correta
    let sucesso = Connection::join(&endereco, "Convidado", "senha_secreta_123");
    assert!(sucesso.is_ok(), "Senha correta deve ser aceita");
}

// ---------- várias salas, lista e senha (02/12/2026) ----------

use sala_medarot::room::{list_rooms, MAX_ROOM_NAME};

fn sobe() -> (Server, String) {
    let s = Server::start(0, "Sala Medarot", "", 4).expect("servidor");
    let e = format!("127.0.0.1:{}", s.port());
    (s, e)
}

#[test]
fn lista_mostra_a_sala_padrao_vazia() {
    let (_s, e) = sobe();
    let l = list_rooms(&e).expect("lista");
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].name, "Sala Medarot");
    assert_eq!((l[0].members, l[0].most, l[0].locked), (0, 4, false));
}

#[test]
fn criar_sala_aparece_na_lista_e_some_quando_esvazia() {
    let (s, e) = sobe();
    let ana = Connection::join_room(&e, "Ana", "Treino", "", true, 2).expect("cria");
    assert_eq!(ana.room(), "Treino");
    let l = list_rooms(&e).unwrap();
    let t = l.iter().find(|r| r.name == "Treino").expect("sala na lista");
    assert_eq!((t.members, t.most, t.locked, t.host.as_str()), (1, 2, false, "Ana"));
    drop(ana);
    assert!(esperar_condicao(Duration::from_secs(2), || s.rooms().len() == 1), "sala vazia deve sumir");
    assert_eq!(s.rooms()[0].name, "Sala Medarot", "a padrão nunca some");
}

#[test]
fn senha_correta_entra_e_errada_e_recusada() {
    let (_s, e) = sobe();
    let _ana = Connection::join_room(&e, "Ana", "Secreta", "abc", true, 4).unwrap();
    assert!(list_rooms(&e).unwrap().iter().any(|r| r.name == "Secreta" && r.locked));
    let erro = Connection::join_room(&e, "Bia", "Secreta", "errada", false, 4).err().expect("deve recusar");
    assert!(erro.contains("senha"), "{erro}");
    let bia = Connection::join_room(&e, "Bia", "Secreta", "abc", false, 4).expect("senha certa");
    assert!(esperar_condicao(Duration::from_secs(2), || bia.members().len() == 2));
}

#[test]
fn sala_inexistente_duplicada_cheia_e_nome_invalido() {
    let (_s, e) = sobe();
    let erro = Connection::join_room(&e, "Ana", "Nada", "", false, 4).err().unwrap();
    assert!(erro.contains("não encontrada"), "{erro}");
    let _a = Connection::join_room(&e, "Ana", "Dupla", "", true, 2).unwrap();
    let erro = Connection::join_room(&e, "Bia", "Dupla", "", true, 2).err().unwrap();
    assert!(erro.contains("já existe"), "{erro}");
    let _b = Connection::join_room(&e, "Bia", "Dupla", "", false, 2).unwrap();
    let erro = Connection::join_room(&e, "Cid", "Dupla", "", false, 2).err().unwrap();
    assert!(erro.contains("cheia"), "{erro}");
    let erro = Connection::join_room(&e, "Cid", "   ", "", true, 4).err().unwrap();
    assert!(erro.contains("inválido"), "{erro}");
    let longo = "x".repeat(MAX_ROOM_NAME + 1);
    assert!(Connection::join_room(&e, "Cid", &longo, "", true, 4).is_err());
}

#[test]
fn salas_sao_isoladas_e_cliente_antigo_cai_na_padrao() {
    let (s, e) = sobe();
    let a1 = Connection::join_room(&e, "A1", "Sala-A", "", true, 4).unwrap();
    let a2 = Connection::join_room(&e, "A2", "Sala-A", "", false, 4).unwrap();
    let b1 = Connection::join_room(&e, "B1", "Sala-B", "", true, 4).unwrap();
    let antigo = Connection::join(&e, "Velho", "").expect("Hello antigo");
    assert_eq!(antigo.room(), "Sala Medarot");
    assert_eq!(s.members().len(), 1, "o antigo está na sala padrão");
    let (l_a1, l_a2, l_b1) = (a1.link(), a2.link(), b1.link());
    l_a1.send(BROADCAST, b"so-sala-a".to_vec());
    assert_eq!(esperar_pacotes(&l_a2, Duration::from_secs(2)).len(), 1);
    assert!(esperar_pacotes(&l_b1, Duration::from_millis(300)).is_empty(), "pacote não pode vazar para outra sala");
    assert!(esperar_pacotes(&antigo.link(), Duration::from_millis(300)).is_empty());
}

#[test]
fn limite_de_membros_e_clampado_entre_2_e_4() {
    let (_s, e) = sobe();
    let _a = Connection::join_room(&e, "A", "Mini", "", true, 0).unwrap();
    let l = list_rooms(&e).unwrap();
    assert_eq!(l.iter().find(|r| r.name == "Mini").unwrap().most, 2);
    let _b = Connection::join_room(&e, "B", "Grande", "", true, 200).unwrap();
    assert_eq!(list_rooms(&e).unwrap().iter().find(|r| r.name == "Grande").unwrap().most, 4);
}
