//! compara a sequência (serviço, comando) que este host emitiu com a do Zakuro (ref/oraculo/ipc_primeiros_3000.log)

use std::collections::BTreeMap;

pub type Pair = (String, u16);

/// as linhas "... IPC <serviço> cmd 0x<cmd> (...)" do log, em ordem; o resto é ignorado
pub fn parse_log(text: &str) -> Vec<Pair> {
    text.lines()
        .filter_map(|line| {
            let rest = &line[line.find("IPC ")? + 4..];
            let cut = rest.find(" cmd 0x")?;
            let hex: String = rest[cut + 7..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            Some((rest[..cut].to_owned(), u16::from_str_radix(&hex, 16).ok()?))
        })
        .collect()
}

/// o primeiro índice em que as sequências diferem, None quando a menor é prefixo da maior
pub fn first_divergence(ours: &[Pair], oracle: &[Pair]) -> Option<usize> {
    ours.iter().zip(oracle).position(|(a, b)| a != b)
}

/// tabela markdown: cada par com quantas vezes aparece nas duas janelas (o mesmo número de pedidos)
pub fn table(ours: &[Pair], oracle: &[Pair]) -> String {
    let window = ours.len().min(oracle.len());
    let mut counts: BTreeMap<&Pair, (u64, u64)> = BTreeMap::new();
    for pair in &ours[..window] {
        counts.entry(pair).or_default().0 += 1;
    }
    for pair in &oracle[..window] {
        counts.entry(pair).or_default().1 += 1;
    }
    let mut out = String::from("| serviço | cmd | host | oráculo |\n|---|---|---:|---:|\n");
    for ((service, command), (host, zakuro)) in counts {
        let mark = if host == zakuro { "" } else { " ≠" };
        out.push_str(&format!("| {service} | 0x{command:04X} | {host} | {zakuro}{mark} |\n"));
    }
    out.push_str(&format!("\njanela: os primeiros {window} pedidos de cada lado (host {}, oráculo {})\n", ours.len(), oracle.len()));
    out
}

/// o resumo: até onde bate e o que vem em volta da primeira diferença
pub fn summary(ours: &[Pair], oracle: &[Pair]) -> String {
    let show = |list: &[Pair], from: usize| -> String {
        list.iter().skip(from).take(6).map(|(s, c)| format!("{s} 0x{c:04X}")).collect::<Vec<_>>().join(", ")
    };
    match first_divergence(ours, oracle) {
        Some(index) => {
            let from = index.saturating_sub(2);
            format!(
                "os primeiros {index} pedidos batem; a partir do {from}:\n  host:    {}\n  oráculo: {}",
                show(ours, from),
                show(oracle, from)
            )
        }
        None => format!(
            "nenhuma diferença nos {} pedidos em comum (host {}, oráculo {})",
            ours.len().min(oracle.len()),
            ours.len(),
            oracle.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
[2026-11-28T01:52:02Z WARN  gilrs::gamepad] No mapping found for UUID 03000000
[2026-11-28T01:52:02Z TRACE zakuro_core::services] IPC srv: cmd 0x0001 (0 normal, 2 translate)
[2026-11-28T01:52:02Z TRACE zakuro_core::services] IPC srv: cmd 0x0002 (0 normal, 0 translate)
[2026-11-28T01:52:02Z TRACE zakuro_core::services] IPC APT:U cmd 0x0001 (1 normal, 0 translate)
[2026-11-28T01:52:02Z TRACE zakuro_core::services] IPC gsp::Gpu cmd 0x000C (0 normal, 0 translate)";

    fn pair(service: &str, command: u16) -> Pair {
        (service.to_owned(), command)
    }

    #[test]
    fn le_o_log_do_oraculo_e_o_nosso() {
        let pairs = parse_log(LOG);
        assert_eq!(pairs, vec![pair("srv:", 1), pair("srv:", 2), pair("APT:U", 1), pair("gsp::Gpu", 0xC)]);
        // as linhas do --ipc-log deste host têm o mesmo formato, sem o prefixo
        assert_eq!(parse_log("IPC fs:USER cmd 0x0803 (8 normal, 4 translate)"), vec![pair("fs:USER", 0x803)]);
    }

    #[test]
    fn acha_a_primeira_diferenca() {
        let oracle = parse_log(LOG);
        let mut ours = oracle.clone();
        assert_eq!(first_divergence(&ours, &oracle), None);
        ours[2] = pair("APT:U", 2);
        assert_eq!(first_divergence(&ours, &oracle), Some(2));
        assert!(summary(&ours, &oracle).contains("os primeiros 2 pedidos batem"));
        let table = table(&ours, &oracle);
        assert!(table.contains("| APT:U | 0x0002 | 1 | 0 ≠ |"));
        assert!(table.contains("| srv: | 0x0001 | 1 | 1 |"));
    }
}
