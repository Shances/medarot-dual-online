//! Apelido do jogador: o jogo guarda o nome no save (`all.dat`, UTF-16LE em 0x7C..0x90).
//! O mesmo apelido vale na sala de rede. A fonte do jogo só tem letras sem acento: até 9 caracteres ASCII.

use std::path::Path;

pub const MAX_CARACTERES: usize = 9;
const TAMANHO_SAVE: usize = 24_472;
const INICIO: usize = 0x7C;
const FIM: usize = 0x90;

/// Caractere aceito no apelido (ASCII visível; o espaço também).
pub fn caractere_valido(c: char) -> bool {
    c.is_ascii_graphic() || c == ' '
}

/// Apelido como o jogo mostra: só caracteres válidos, até 9, sem espaços nas pontas; vazio vira "Jogador".
pub fn nome_para_o_jogo(apelido: &str) -> String {
    let n: String = apelido.chars().filter(|c| caractere_valido(*c)).take(MAX_CARACTERES).collect();
    let n = n.trim().to_owned();
    if n.is_empty() { "Jogador".to_owned() } else { n }
}

fn assinatura() -> Vec<u8> {
    "MDJ0807a".encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

fn campo_nome(apelido: &str) -> Vec<u8> {
    let mut nome: Vec<u8> = nome_para_o_jogo(apelido).encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    nome.extend_from_slice(&[0, 0]);
    nome.resize(FIM - INICIO, 0);
    nome
}

/// Grava o apelido no `all.dat` (só nos bytes do nome, só em arquivo com tamanho e assinatura esperados).
/// `Ok(true)` se mudou, `Ok(false)` se já estava igual ou o arquivo não existe/é de outro formato.
pub fn gravar_nome_no_arquivo(all_dat: &Path, apelido: &str) -> std::io::Result<bool> {
    let Ok(mut dados) = std::fs::read(all_dat) else { return Ok(false) };
    if dados.len() != TAMANHO_SAVE || dados[..16] != assinatura()[..] {
        return Ok(false);
    }
    let nome = campo_nome(apelido);
    if dados[INICIO..FIM] == nome[..] {
        return Ok(false);
    }
    dados[INICIO..FIM].copy_from_slice(&nome);
    std::fs::write(all_dat, dados)?;
    Ok(true)
}

/// Procura na memória do jogo a cópia carregada do save (assinatura `MDJ0807a`) e troca o nome nela.
/// Devolve quantas cópias foram alteradas.
pub fn gravar_nome_na_memoria(mem: &mut crate::memory::Memory, apelido: &str) -> usize {
    let sig = assinatura();
    let nome = campo_nome(apelido);
    let regioes: Vec<(u32, u32)> = mem
        .mappings()
        .filter(|m| m.perm.writable() && m.size as usize >= TAMANHO_SAVE)
        .map(|m| (m.vaddr, m.size))
        .collect();
    let mut achados = 0;
    for (vaddr, size) in regioes {
        let bloco = mem.read_vec(vaddr, size as usize);
        let mut i = 0;
        while i + TAMANHO_SAVE <= bloco.len() {
            match bloco[i..].windows(sig.len()).position(|w| w == &sig[..]) {
                Some(p) => {
                    let base = i + p;
                    if base + TAMANHO_SAVE <= bloco.len() {
                        mem.write_bytes(vaddr + (base + INICIO) as u32, &nome);
                        achados += 1;
                    }
                    i = base + sig.len();
                }
                None => break,
            }
        }
    }
    achados
}

const BASE_PECAS: usize = 0x11B0;
const BASE_MEDALHAS: usize = 0x1CB4;
const BASE_MEDALIAS: usize = 0x1CE4;

/// IDs de peça válidos do jogo: 2..=0x47 e 0x49..=0x87 (133 por categoria).
fn ids_validos() -> impl Iterator<Item = usize> {
    (2..=0x47usize).chain(0x49..=0x87usize)
}

/// Liberar tudo num `all.dat` (ou na cópia dele na memória): toda peça, medalha e medália com quantidade 0 passa a 1.
/// Nunca reduz o que o jogador já tem. Devolve quantos bytes mudou (0 se o bloco não tem o formato esperado).
pub fn liberar_pecas(dados: &mut [u8]) -> usize {
    if dados.len() < TAMANHO_SAVE || dados[..16] != assinatura()[..] {
        return 0;
    }
    let mut mudou = 0;
    let mut subir = |pos: usize| {
        if dados[pos] == 0 {
            dados[pos] = 1;
            mudou += 1;
        }
    };
    for id in ids_validos() {
        for cat in 0..4 {
            subir(BASE_PECAS + id * 0x14 + cat * 5);
        }
    }
    for i in 0..12 {
        subir(BASE_MEDALHAS + i * 4);
    }
    for i in 0..41 {
        subir(BASE_MEDALIAS + i * 4);
    }
    mudou
}

/// Aplica `liberar_pecas` ao arquivo; `Ok(true)` se mudou algo.
pub fn liberar_pecas_no_arquivo(all_dat: &Path) -> std::io::Result<bool> {
    let Ok(mut dados) = std::fs::read(all_dat) else { return Ok(false) };
    if dados.len() != TAMANHO_SAVE {
        return Ok(false);
    }
    if liberar_pecas(&mut dados) == 0 {
        return Ok(false);
    }
    std::fs::write(all_dat, dados)?;
    Ok(true)
}

/// Libera tudo nas cópias do save que o jogo já carregou na memória (escreve só os bytes que mudam).
pub fn liberar_pecas_na_memoria(mem: &mut crate::memory::Memory) -> usize {
    let sig = assinatura();
    let regioes: Vec<(u32, u32)> = mem
        .mappings()
        .filter(|m| m.perm.writable() && m.size as usize >= TAMANHO_SAVE)
        .map(|m| (m.vaddr, m.size))
        .collect();
    let mut copias = 0;
    for (vaddr, size) in regioes {
        let bloco = mem.read_vec(vaddr, size as usize);
        let mut i = 0;
        while i + TAMANHO_SAVE <= bloco.len() {
            let Some(p) = bloco[i..].windows(sig.len()).position(|w| w == &sig[..]) else { break };
            let base = i + p;
            if base + TAMANHO_SAVE <= bloco.len() {
                let mut copia = bloco[base..base + TAMANHO_SAVE].to_vec();
                liberar_pecas(&mut copia);
                for (k, (a, b)) in bloco[base..base + TAMANHO_SAVE].iter().zip(copia.iter()).enumerate() {
                    if a != b {
                        mem.write8(vaddr + (base + k) as u32, *b);
                    }
                }
                copias += 1;
            }
            i = base + sig.len();
        }
    }
    copias
}

/// Procura a pasta `modelo-online` (save com todas as peças) ao lado do executável, acima dele (desenvolvimento) ou na pasta atual.
pub fn localizar_modelo() -> Option<std::path::PathBuf> {
    let mut bases: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(5) {
            bases.push(dir.join("modelo-online"));
            bases.push(dir.join("save-online").join("modelo-online"));
        }
    }
    bases.push("modelo-online".into());
    bases.push(std::path::Path::new("save-online").join("modelo-online"));
    bases.into_iter().find(|b| b.join("all.dat").is_file())
}

fn copiar_pasta(origem: &Path, destino: &Path) -> std::io::Result<()> {
    let Ok(entradas) = std::fs::read_dir(origem) else { return Ok(()) };
    for e in entradas.flatten() {
        let alvo = destino.join(e.file_name());
        let tipo = e.file_type()?;
        if tipo.is_dir() {
            std::fs::create_dir_all(&alvo)?;
            copiar_pasta(&e.path(), &alvo)?;
        } else if tipo.is_file() {
            std::fs::copy(e.path(), &alvo)?;
        }
    }
    Ok(())
}

/// Pasta do save separado: irmã do save atual, com o sufixo `-online`. Nasce de uma cópia do save do jogador com tudo
/// liberado (sem o `all.dat` dele, usa o modelo). Se já existe, só garante que continua tudo liberado.
pub fn preparar_save_liberado(save_atual: &Path, modelo: Option<&Path>) -> std::io::Result<std::path::PathBuf> {
    let nome = save_atual.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "save".into());
    let destino = if nome.ends_with("-online") { save_atual.to_path_buf() } else { save_atual.with_file_name(format!("{nome}-online")) };
    std::fs::create_dir_all(&destino)?;
    if !destino.join("all.dat").is_file() {
        if destino != save_atual {
            copiar_pasta(save_atual, &destino)?;
        }
        if !destino.join("all.dat").is_file() {
            if let Some(m) = modelo {
                for arq in ["all.dat", ".formatado"] {
                    let o = m.join(arq);
                    if o.is_file() {
                        std::fs::copy(&o, destino.join(arq))?;
                    }
                }
            }
        }
    }
    liberar_pecas_no_arquivo(&destino.join("all.dat"))?;
    Ok(destino)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn filtra_e_limita() {
        assert_eq!(nome_para_o_jogo("João da Silva Neto"), "Joo da Si");
        assert_eq!(nome_para_o_jogo("çã"), "Jogador");
        assert_eq!(nome_para_o_jogo("  Ana  "), "Ana");
    }

    #[test]
    fn grava_so_os_bytes_do_nome_e_e_idempotente() {
        let base = std::env::temp_dir().join(format!("apelido_{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let arq = base.join("all.dat");
        let mut d = vec![7u8; TAMANHO_SAVE];
        d[..16].copy_from_slice(&assinatura());
        std::fs::write(&arq, &d).unwrap();
        assert!(gravar_nome_no_arquivo(&arq, "Ana").unwrap());
        let n = std::fs::read(&arq).unwrap();
        assert_eq!(&n[INICIO..INICIO + 6], &[b'A', 0, b'n', 0, b'a', 0]);
        assert_eq!(&n[..INICIO], &d[..INICIO]);
        assert_eq!(&n[FIM..], &d[FIM..]);
        assert!(!gravar_nome_no_arquivo(&arq, "Ana").unwrap());
        std::fs::write(&arq, b"curto").unwrap();
        assert!(!gravar_nome_no_arquivo(&arq, "Ana").unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn save_falso() -> Vec<u8> {
        let mut d = vec![0u8; TAMANHO_SAVE];
        d[..16].copy_from_slice(&assinatura());
        d
    }

    #[test]
    fn liberar_sobe_so_o_que_e_zero_e_e_idempotente() {
        let mut d = save_falso();
        d[BASE_PECAS + 5 * 0x14] = 3; // já tem 3 desta peça: não pode cair
        let n = liberar_pecas(&mut d);
        assert_eq!(n, 133 * 4 - 1 + 12 + 41);
        assert_eq!(d[BASE_PECAS + 5 * 0x14], 3);
        assert_eq!(d[BASE_PECAS + 0x48 * 0x14], 0); // id 0x48 é inválido
        assert_eq!(liberar_pecas(&mut d), 0);
        assert_eq!(liberar_pecas(&mut vec![1u8; 10]), 0);
    }

    #[test]
    fn save_liberado_vem_do_save_do_jogador_e_nao_o_altera() {
        let base = std::env::temp_dir().join(format!("liberado_{}", std::process::id()));
        let normal = base.join("save");
        std::fs::create_dir_all(&normal).unwrap();
        std::fs::write(normal.join("all.dat"), save_falso()).unwrap();
        std::fs::write(normal.join(".formatado"), b"").unwrap();
        let d = preparar_save_liberado(&normal, None).unwrap();
        assert_eq!(d, base.join("save-online"));
        assert!(d.join(".formatado").is_file());
        assert_eq!(std::fs::read(normal.join("all.dat")).unwrap(), save_falso());
        let lib = std::fs::read(d.join("all.dat")).unwrap();
        assert_eq!(lib[BASE_PECAS + 2 * 0x14], 1);
        assert_eq!(preparar_save_liberado(&d, None).unwrap(), d);
        let _ = std::fs::remove_dir_all(&base);
    }
}
