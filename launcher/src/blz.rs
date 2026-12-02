//! Descompressão BLZ reversa (Backward LZ77) usada no `.code` do ExeFS de jogos de Nintendo 3DS.

/// Limite superior de segurança para o binário descomprimido (64 MiB).
const LIMITE_CODIGO_DESCOMPRIMIDO: usize = 64 * 1024 * 1024;

/// Descomprime um buffer `.code` comprimido com BLZ reverso do 3DS.
///
/// Reproduz byte a byte a lógica de referência (`ref/probe_blz_code.py`),
/// validando todos os índices para nunca entrar em pânico com dados inválidos.
pub fn descomprimir_blz(source: &[u8]) -> Result<Vec<u8>, String> {
    if source.len() < 8 {
        return Err("Arquivo 'code' muito pequeno para conter rodapé BLZ.".to_owned());
    }

    let n = source.len();
    let footer_bytes: [u8; 4] = source[n - 8..n - 4]
        .try_into()
        .map_err(|_| "Falha ao ler o rodapé BLZ.".to_owned())?;
    let extra_bytes: [u8; 4] = source[n - 4..n]
        .try_into()
        .map_err(|_| "Falha ao ler o tamanho adicional BLZ.".to_owned())?;

    let footer = u32::from_le_bytes(footer_bytes);
    let extra = u32::from_le_bytes(extra_bytes) as usize;

    let comp_len = (footer & 0x00FF_FFFF) as usize;
    let header_len = (footer >> 24) as usize;

    if comp_len > n {
        return Err(format!(
            "Rodapé BLZ inválido: região comprimida ({comp_len} bytes) maior que o arquivo ({n} bytes)."
        ));
    }
    if !(8..=comp_len).contains(&header_len) {
        return Err(format!(
            "Rodapé BLZ inválido: tamanho do rodapé ({header_len}) incompatível com a região comprimida ({comp_len})."
        ));
    }

    let total_len = n
        .checked_add(extra)
        .ok_or_else(|| "Estouro de tamanho ao calcular o código descomprimido.".to_owned())?;
    if total_len > LIMITE_CODIGO_DESCOMPRIMIDO {
        return Err(format!(
            "Tamanho descomprimido ({total_len} bytes) excede o limite de segurança."
        ));
    }

    let start = n - comp_len;
    let mut index = n - header_len;
    let mut out = vec![0u8; total_len];
    out[..n].copy_from_slice(source);
    let mut position = total_len;

    while index > start {
        let flags = out[index - 1];
        index -= 1;

        for bit in (0..8).rev() {
            if index <= start {
                break;
            }
            if (flags & (1 << bit)) != 0 {
                if index < start + 2 {
                    return Err(
                        "Dados BLZ corrompidos: par de referência truncado na região comprimida."
                            .to_owned(),
                    );
                }
                index -= 2;
                let segment = (out[index] as usize) | ((out[index + 1] as usize) << 8);
                let length = (segment >> 12) + 3;
                let distance = (segment & 0x0FFF) + 3;

                for _ in 0..length {
                    if position <= start {
                        return Err(
                            "Dados BLZ corrompidos: escrita ultrapassou o início da área comprimida."
                                .to_owned(),
                        );
                    }
                    position -= 1;
                    let origem = position.checked_add(distance).ok_or_else(|| {
                        "Dados BLZ corrompidos: distância de referência inválida.".to_owned()
                    })?;
                    if origem >= out.len() {
                        return Err(
                            "Dados BLZ corrompidos: referência aponta para fora do buffer de saída."
                                .to_owned(),
                        );
                    }
                    out[position] = out[origem];
                }
            } else {
                if position <= start {
                    return Err(
                        "Dados BLZ corrompidos: escrita literal ultrapassou o início da área comprimida."
                            .to_owned(),
                    );
                }
                index -= 1;
                position -= 1;
                out[position] = out[index];
            }
        }
    }

    if index != start || position != start {
        return Err(format!(
            "Descompressão BLZ inconsistente no término (início={start}, leitura={index}, escrita={position})."
        ));
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compressor BLZ reverso simples (apenas literais + referências curtas) para teste round-trip.
    fn comprimir_blz_teste(original: &[u8], prefixo_cru: usize) -> Vec<u8> {
        assert!(prefixo_cru <= original.len());
        let fatia = &original[prefixo_cru..];
        // Codifica de trás para frente emitindo blocos de até 8 símbolos (com busca curta de repetição).
        let mut tokens_rev: Vec<Token> = Vec::new();
        let mut pos = fatia.len();
        while pos > 0 {
            let mut melhor_len = 0usize;
            let mut melhor_dist = 0usize;
            let max_len = pos.min(18);
            if max_len >= 3 {
                let max_dist = (fatia.len() - pos).min(0x0FFF + 2);
                for dist in 3..=max_dist {
                    let mut l = 0;
                    while l < max_len && fatia[pos - 1 - l] == fatia[pos + dist - 1 - l] {
                        l += 1;
                    }
                    if l >= 3 && l > melhor_len {
                        melhor_len = l;
                        melhor_dist = dist;
                    }
                }
            }
            if melhor_len >= 3 {
                tokens_rev.push(Token::Ref {
                    len: melhor_len,
                    dist: melhor_dist,
                });
                pos -= melhor_len;
            } else {
                tokens_rev.push(Token::Lit(fatia[pos - 1]));
                pos -= 1;
            }
        }

        // Emite fluxo reverso (do fim para o início) e depois inverte os bytes gerados.
        let mut rev_stream: Vec<u8> = Vec::new();
        for grupo in tokens_rev.chunks(8) {
            let pos_flag = rev_stream.len();
            rev_stream.push(0);
            let mut flags = 0u8;
            for (i, tok) in grupo.iter().enumerate() {
                let bit = 7 - i;
                match *tok {
                    Token::Lit(b) => {
                        rev_stream.push(b);
                    }
                    Token::Ref { len, dist } => {
                        flags |= 1 << bit;
                        let seg = (((len - 3) << 12) | (dist - 3)) as u16;
                        // No fluxo final, out[index] é LSB e out[index+1] é MSB.
                        // Como vamos inverter rev_stream, empurramos MSB primeiro e LSB depois.
                        rev_stream.push((seg >> 8) as u8);
                        rev_stream.push((seg & 0xFF) as u8);
                    }
                }
            }
            rev_stream[pos_flag] = flags;
        }
        rev_stream.reverse();

        let mut saida = Vec::from(&original[..prefixo_cru]);
        saida.extend_from_slice(&rev_stream);

        // Alinha para 4 bytes preenchendo com 0xFF se necessário.
        let mut header_len = 8usize;
        while (saida.len() + header_len) % 4 != 0 {
            saida.push(0xFF);
            header_len += 1;
        }
        let tamanho_comprimido_total = saida.len() + 8;
        assert!(
            original.len() >= tamanho_comprimido_total,
            "dados de teste precisam encolher com BLZ"
        );
        let comp_len = tamanho_comprimido_total - prefixo_cru;
        let extra = (original.len() - tamanho_comprimido_total) as u32;
        let footer = ((header_len as u32) << 24) | (comp_len as u32);
        saida.extend_from_slice(&footer.to_le_bytes());
        saida.extend_from_slice(&extra.to_le_bytes());
        saida
    }

    enum Token {
        Lit(u8),
        Ref { len: usize, dist: usize },
    }

    #[test]
    fn round_trip_blz_com_literais_e_referencias() {
        let mut original = Vec::new();
        // 32 bytes de cabeçalho intacto (como os primeiros 120 bytes do code real)
        for i in 0..32u8 {
            original.push(i.wrapping_mul(7));
        }
        // Dados repetitivos e variados para exercitar literais e referências LZ
        for _ in 0..20 {
            original.extend_from_slice(b"MEDAROT_DUAL_KUWAGATA_KABUTO_3DS!");
        }
        original.extend_from_slice(b"FINAL_LITERAL_1234");

        let comprimido = comprimir_blz_teste(&original, 32);
        assert!(comprimido.len() < original.len());

        let restaurado = descomprimir_blz(&comprimido).expect("deve descomprimir round-trip");
        assert_eq!(restaurado, original);
    }

    #[test]
    fn rejeita_blz_invalido_sem_panico() {
        assert!(descomprimir_blz(&[]).is_err());
        assert!(descomprimir_blz(&[0u8; 7]).is_err());
        // Rodapé apontando para região maior que o buffer
        let mut ruim = vec![0u8; 16];
        ruim[8..12].copy_from_slice(&0x0800_1000u32.to_le_bytes());
        ruim[12..16].copy_from_slice(&32u32.to_le_bytes());
        assert!(descomprimir_blz(&ruim).is_err());
    }
}
