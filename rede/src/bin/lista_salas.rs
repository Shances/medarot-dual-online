//! Lista as salas abertas de um servidor `sala-medarot`. Uso: lista_salas [ENDEREÇO:PORTA]  (padrão 127.0.0.1:24873)

use sala_medarot::room::list_rooms;

fn main() {
    let endereco = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:24873".to_owned());
    match list_rooms(&endereco) {
        Ok(salas) => {
            println!("Salas em {endereco}:");
            for s in salas {
                println!(
                    "  {:<24} {}/{}  {}  anfitrião: {}",
                    s.name,
                    s.members,
                    s.most,
                    if s.locked { "com senha" } else { "aberta   " },
                    if s.host.is_empty() { "-" } else { &s.host }
                );
            }
        }
        Err(erro) => {
            eprintln!("erro: {erro}");
            std::process::exit(1);
        }
    }
}
