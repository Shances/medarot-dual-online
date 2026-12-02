//! Lobby online: lista de salas do servidor, argumentos do jogo para criar ou entrar numa sala e rotas
//! (replays curtos) que levam o jogo sozinho da abertura até a tela de recrutar ou procurar adversários.

use std::env;
use std::path::{Path, PathBuf};

pub use sala_medarot::room::{RoomInfo, MAX_ROOM_NAME};

/// Servidor quando não há `servidor.txt`.
pub const SERVIDOR_PADRAO: &str = "127.0.0.1:24873";

/// Primeira linha de `servidor.txt` (ao lado do launcher ou na pasta atual); senão `SERVIDOR_PADRAO`.
/// O endereço do servidor do grupo fica nesse arquivo (fora do Git), e não no código.
pub fn servidor_padrao() -> String {
    let mut candidatos: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidatos.push(dir.join("servidor.txt"));
        }
    }
    candidatos.push(PathBuf::from("servidor.txt"));
    candidatos
        .into_iter()
        .find_map(|c| std::fs::read_to_string(c).ok())
        .and_then(|t| t.lines().next().map(|l| l.trim().to_owned()))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| SERVIDOR_PADRAO.to_owned())
}

/// Troca o botão Story do título pelo descritor de `Seq_InWireless` (abre o 通信対戦); escrita no quadro 2000.
pub const POKE_ONLINE: &str =
    "2000:0x454940:fc4d3c00c04d3c00e04d3c00d04d3c002c4c3c00010000000000000000000000";

/// O que o jogador quer fazer na sala.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Papel {
    /// Cria a sala e recruta adversários (対戦相手をぼしゅう).
    Anfitriao,
    /// Entra numa sala existente e procura o anfitrião (対戦相手をさがす).
    Convidado,
}

/// Dados da sala escolhida na tela.
#[derive(Clone, Debug)]
pub struct PedidoSala {
    pub servidor: String,
    pub apelido: String,
    pub nome: String,
    pub senha: String,
    pub papel: Papel,
    pub max: u8,
}

/// Pergunta ao servidor quais salas estão abertas.
pub fn buscar_salas(servidor: &str) -> Result<Vec<RoomInfo>, String> {
    sala_medarot::room::list_rooms(servidor.trim())
}

/// Valida o que o jogador digitou; devolve a mensagem de erro em português.
pub fn validar(pedido: &PedidoSala) -> Result<(), String> {
    if pedido.servidor.trim().is_empty() {
        return Err("Informe o endereço do servidor.".into());
    }
    if pedido.apelido.trim().is_empty() {
        return Err("Informe o seu apelido.".into());
    }
    let n = pedido.nome.trim().chars().count();
    if n == 0 || n > MAX_ROOM_NAME {
        return Err(format!("O nome da sala deve ter de 1 a {MAX_ROOM_NAME} caracteres."));
    }
    Ok(())
}

/// Procura o replay do papel: `rotas/` ao lado do launcher, `ref/rotas/` (desenvolvimento, até 4 pastas acima) ou a pasta atual.
pub fn localizar_rota(papel: Papel) -> Option<PathBuf> {
    let arquivo = match papel {
        Papel::Anfitriao => "lobby_host.replay",
        Papel::Convidado => "lobby_guest.replay",
    };
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = env::current_exe() {
        // ao lado do executável (zip) e, em desenvolvimento, nas pastas acima (`target/debug` -> raiz do launcher)
        for dir in exe.ancestors().skip(1).take(4) {
            bases.push(dir.join("rotas"));
            bases.push(dir.join("ref").join("rotas"));
        }
    }
    bases.push(PathBuf::from("rotas"));
    bases.push(PathBuf::from("ref").join("rotas"));
    bases.into_iter().map(|b| b.join(arquivo)).find(|c| c.is_file())
}

/// Argumentos que o `medarot-host` recebe a mais para criar/entrar numa sala nomeada, com poke e rota.
pub fn argumentos_sala(pedido: &PedidoSala, rota: Option<&Path>) -> Vec<String> {
    let mut a = vec![
        "--sala".to_owned(),
        pedido.servidor.trim().to_owned(),
        "--apelido".to_owned(),
        pedido.apelido.trim().to_owned(),
        "--sala-nome".to_owned(),
        pedido.nome.trim().to_owned(),
    ];
    if !pedido.senha.is_empty() {
        a.push("--sala-senha".to_owned());
        a.push(pedido.senha.clone());
    }
    if pedido.papel == Papel::Anfitriao {
        a.push("--sala-criar".to_owned());
        a.push("--sala-max".to_owned());
        a.push(pedido.max.clamp(2, 4).to_string());
    }
    a.push("--poke".to_owned());
    a.push(POKE_ONLINE.to_owned());
    if let Some(r) = rota {
        a.push("--replay".to_owned());
        a.push(r.to_string_lossy().into_owned());
    }
    a
}

/// Procura a pasta `modelo-online` (save com todas as peças): ao lado do launcher, `ref/` ou acima em desenvolvimento.
pub fn localizar_modelo_save() -> Option<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = env::current_exe() {
        for dir in exe.ancestors().skip(1).take(4) {
            bases.push(dir.join("modelo-online"));
            bases.push(dir.join("ref").join("modelo-online"));
        }
    }
    bases.push(PathBuf::from("modelo-online"));
    bases.push(PathBuf::from("ref").join("modelo-online"));
    bases.into_iter().find(|b| b.join("all.dat").is_file())
}

/// Pasta do save online: irmã do save normal, com o nome `save-online`.
pub fn pasta_save_online(save_normal: &Path) -> PathBuf {
    save_normal.with_file_name("save-online")
}

/// Cria o save online a partir do modelo, só se ainda não existir (nunca sobrescreve o progresso de quem joga).
pub fn semear_save_online(destino: &Path, modelo: &Path) -> Result<(), String> {
    std::fs::create_dir_all(destino)
        .map_err(|e| format!("Não foi possível criar '{}': {e}", destino.display()))?;
    if destino.join("all.dat").is_file() {
        return Ok(());
    }
    for nome in ["all.dat", ".formatado"] {
        let origem = modelo.join(nome);
        if origem.is_file() {
            std::fs::copy(&origem, destino.join(nome))
                .map_err(|e| format!("Não foi possível copiar o save online: {e}"))?;
        }
    }
    Ok(())
}

/// Texto curto de uma sala para a lista.
pub fn resumo(s: &RoomInfo) -> String {
    let anf = if s.host.is_empty() { "-" } else { s.host.as_str() };
    format!("{}  ({}/{}){}  anfitrião: {}", s.name, s.members, s.most, if s.locked { "  [senha]" } else { "" }, anf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pedido(papel: Papel) -> PedidoSala {
        PedidoSala {
            servidor: " 1.2.3.4:24873 ".into(),
            apelido: " Ana ".into(),
            nome: " Treino ".into(),
            senha: "abc".into(),
            papel,
            max: 9,
        }
    }

    #[test]
    fn anfitriao_cria_com_limite_e_convidado_so_entra() {
        let h = argumentos_sala(&pedido(Papel::Anfitriao), Some(Path::new("r.replay")));
        assert!(h.windows(2).any(|w| w == ["--sala", "1.2.3.4:24873"]));
        assert!(h.windows(2).any(|w| w == ["--sala-nome", "Treino"]));
        assert!(h.windows(2).any(|w| w == ["--sala-senha", "abc"]));
        assert!(h.iter().any(|a| a == "--sala-criar"));
        assert!(h.windows(2).any(|w| w == ["--sala-max", "4"]));
        assert!(h.windows(2).any(|w| w == ["--replay", "r.replay"]));
        assert!(h.windows(2).any(|w| w == ["--poke", POKE_ONLINE]));
        let g = argumentos_sala(&pedido(Papel::Convidado), None);
        assert!(!g.iter().any(|a| a == "--sala-criar" || a == "--sala-max" || a == "--replay"));
    }

    #[test]
    fn sem_senha_nao_envia_flag_de_senha() {
        let mut p = pedido(Papel::Convidado);
        p.senha.clear();
        assert!(!argumentos_sala(&p, None).iter().any(|a| a == "--sala-senha"));
    }

    #[test]
    fn validacao_pede_servidor_apelido_e_nome() {
        assert!(validar(&pedido(Papel::Convidado)).is_ok());
        let mut p = pedido(Papel::Convidado);
        p.nome = "  ".into();
        assert!(validar(&p).unwrap_err().contains("nome da sala"));
        p.nome = "x".repeat(MAX_ROOM_NAME + 1);
        assert!(validar(&p).is_err());
        let mut p = pedido(Papel::Anfitriao);
        p.apelido.clear();
        assert!(validar(&p).unwrap_err().contains("apelido"));
        let mut p = pedido(Papel::Anfitriao);
        p.servidor = " ".into();
        assert!(validar(&p).unwrap_err().contains("servidor"));
    }

    #[test]
    fn resumo_mostra_vagas_senha_e_anfitriao() {
        let s = RoomInfo { name: "Sala".into(), members: 1, most: 4, locked: true, host: "Ana".into() };
        assert_eq!(resumo(&s), "Sala  (1/4)  [senha]  anfitrião: Ana");
        let v = RoomInfo { name: "Vazia".into(), members: 0, most: 2, locked: false, host: String::new() };
        assert_eq!(resumo(&v), "Vazia  (0/2)  anfitrião: -");
    }
}

#[cfg(test)]
mod tests_save {
    use super::*;

    #[test]
    fn semeia_uma_vez_e_nao_sobrescreve() {
        let base = std::env::temp_dir().join(format!("lobby_save_{}", std::process::id()));
        let modelo = base.join("modelo");
        std::fs::create_dir_all(&modelo).unwrap();
        std::fs::write(modelo.join("all.dat"), b"MODELO").unwrap();
        std::fs::write(modelo.join(".formatado"), b"").unwrap();
        let destino = pasta_save_online(&base.join("save"));
        assert_eq!(destino, base.join("save-online"));
        semear_save_online(&destino, &modelo).unwrap();
        assert_eq!(std::fs::read(destino.join("all.dat")).unwrap(), b"MODELO");
        assert!(destino.join(".formatado").is_file());
        std::fs::write(destino.join("all.dat"), b"PROGRESSO").unwrap();
        semear_save_online(&destino, &modelo).unwrap();
        assert_eq!(std::fs::read(destino.join("all.dat")).unwrap(), b"PROGRESSO");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod tests_rota {
    use super::*;

    #[test]
    fn acha_as_rotas_do_repositorio_em_desenvolvimento() {
        // `cargo test` roda com o executável em target/debug/deps: as rotas em ref/rotas ficam 3 pastas acima
        assert!(localizar_rota(Papel::Anfitriao).is_some());
        assert!(localizar_rota(Papel::Convidado).is_some());
    }
}
