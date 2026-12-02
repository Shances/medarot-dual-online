//! Fase D da tela única: leitura do estado da batalha na memória do emulado (somente leitura; não muda o jogo).
//!
//! FATOS usados (ver a nota "Mapa de memoria do Dual (batalha e oficina)" no cofre):
//! - objeto de combate de cada robô: 1ª palavra = vtable `0x0047D46C`; fica no heap (0x08000000..);
//! - `combate + 0x910` (`param_1[0x244]` em `FUN_001fbd20`) aponta o objeto de HP (alocação de 0xAA8 bytes);
//! - objeto de HP: `+0x00..+0x0C` HP atual (4 floats: cabeça, braço dir., braço esq., pernas),
//!   `+0x10..+0x1C` HP máximo (`FUN_0020779c`), `+0x7F4` aponta de volta para o objeto de combate.
//! - `combate + 0x14/+0x18/+0x1C`: posição do robô na arena (x, y = altura, z), floats (medido em 01/12/2026:
//!   começa em x = ∓200, anda com o analógico; dois robôs encostados param a 105,1 de distância).
//! Fase D4 (lido no código do HUD por REA e validado no port, 01/12/2026):
//! - gerente da batalha: ponteiro global `0x004B7C40` (`FUN_002cfac4`); `+0x14` = tempo restante em ticks (i32,
//!   `FUN_003dd5f8` desenha `ticks / *0x004B849C` segundos e `resto*100/tps` centésimos; tps = 20);
//! - jogador local: id = `*(*(gerente+0x50)+0x20)`; combate = `*(*(gerente+0x88) + id*0x30 + 0x10)` (`FUN_002cd420`);
//! - Medaforce: `o = *(combate+0x8E0)`, fração = `o+0xD8 / o+0xCC` (f32; métodos 0xF8/0xFC, `FUN_002a97f0`);
//! - peça i: `p = *(combate+0x8D0+4i)`; carga (充填) = `p+0xC8 / p+0xCC`, resfriamento (冷却) = `p+0xD8 / p+0xCC`.
//! Não há raiz estática conhecida para os robôs: o leitor varre o heap pela vtable quando o cache cai
//! e valida a cadeia combate → HP → combate a cada leitura.
//!
//! Diagnóstico: `MEDAROT_ESTADO=N` imprime o estado a cada N quadros; `MEDAROT_ESTADO_DUMP=q1,q2,...` com
//! `MEDAROT_ESTADO_DIR=pasta` grava os objetos (combate 0x1000 bytes, HP 0xAA8 bytes) em .bin para diferença.

use crate::emu::Emu;
use std::sync::Mutex;

pub const VTABLE_COMBATE: u32 = 0x0047_D46C;
pub const OFS_PTR_HP: u32 = 0x910;
pub const OFS_HP_VOLTA: u32 = 0x7F4;
pub const TAM_HP: usize = 0xAA8;
pub const OFS_POSICAO: usize = 0x14;
pub const HEAP_INI: u32 = 0x0800_0000;
pub const HEAP_FIM: u32 = 0x0A00_0000;

/// o objeto de HP fica no heap linear (medido: 0x157B55E4 na rota de rede), não no heap do app
pub fn ponteiro_valido(p: u32) -> bool {
    (HEAP_INI..HEAP_FIM).contains(&p) || (0x1400_0000..0x1C00_0000).contains(&p)
}

pub const PECAS: [&str; 4] = ["cabeca", "braco_dir", "braco_esq", "pernas"];

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Robo {
    pub combate: u32,
    pub hp_obj: u32,
    pub hp: [f32; 4],
    pub hp_max: [f32; 4],
    /// posição (x, y, z) em `combate + 0x14`
    pub pos: [f32; 3],
    /// Medaforce 0..1 (`*(combate+0x8E0)`: +0xD8 / +0xCC)
    pub medaforce: Option<f32>,
    /// carga (充填) 0..1 das 4 peças (`*(combate+0x8D0+4i)`: +0xC8 / +0xCC)
    pub carga: Option<[f32; 4]>,
}

impl Robo {
    /// distância no chão (x, z) até outro robô
    pub fn distancia_xz(&self, outro: &Robo) -> f32 {
        let dx = self.pos[0] - outro.pos[0];
        let dz = self.pos[2] - outro.pos[2];
        (dx * dx + dz * dz).sqrt()
    }

    /// fração 0..1 de cada peça (0 se o máximo for 0)
    pub fn fracao(&self, i: usize) -> f32 {
        if self.hp_max[i] > 0.0 { (self.hp[i] / self.hp_max[i]).clamp(0.0, 1.0) } else { 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EstadoBatalha {
    /// robôs em ordem de endereço do objeto de combate (o local vem de `local`, lido do gerente da batalha)
    pub robos: Vec<Robo>,
    /// objeto de combate do jogador local (lido do gerente da batalha); None se a leitura falhar
    pub local: Option<u32>,
    /// tempo restante da luta em segundos (gerente + 0x14 / ticks por segundo)
    pub tempo: Option<f32>,
}

/// quem é quem na batalha (ver a nota do mapa de memória para o que é FATO e o que é HIPÓTESE)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Papeis {
    pub jogador: usize,
    pub inimigo: usize,
    pub travada: Option<usize>,
    pub medaforce: Option<f32>,
}

pub fn papeis(e: &EstadoBatalha) -> Papeis {
    // o jogo sabe quem é local (host = id 0, convidado = id 2 na luta de rede); sem leitura, cai no índice 0
    let jogador = e.local.and_then(|c| e.robos.iter().position(|r| r.combate == c)).unwrap_or(0);
    let inimigo = if jogador == 0 { 1 } else { 0 };
    // peça sob lock: o HUD do jogo não marca peça (o lock é do robô inteiro); fica None
    Papeis { jogador, inimigo, travada: None, medaforce: e.robos.get(jogador).and_then(|r| r.medaforce) }
}

pub const PTR_GERENTE: u32 = 0x004B_7C40;
pub const TICKS_POR_SEGUNDO: u32 = 0x004B_849C;
pub const OFS_GERENTE_TEMPO: u32 = 0x14;
pub const OFS_PTR_MEDAFORCE: u32 = 0x8E0;
pub const OFS_PTR_PECAS: u32 = 0x8D0;

/// fração atual/total de um medidor do jogo (Medaforce, carga); None se o total não for plausível
pub fn fracao_medidor(atual: f32, total: f32) -> Option<f32> {
    if !atual.is_finite() || !total.is_finite() || total <= 0.0 || total > 1.0e6 {
        return None;
    }
    Some((atual / total).clamp(0.0, 1.0))
}

/// segundos restantes a partir dos ticks do gerente; None se o tps não for plausível
pub fn tempo_em_segundos(ticks: i32, tps: u32) -> Option<f32> {
    if !(1..=1000).contains(&tps) {
        return None;
    }
    Some(ticks.max(0) as f32 / tps as f32)
}

/// combate do jogador local a partir da tabela de robôs do gerente (4 entradas de 0x30) e do id local
pub fn combate_local(tabela: &[u8], id: u32) -> Option<u32> {
    let o = (id as usize).checked_mul(0x30)? + 0x10;
    if id >= 4 || tabela.len() < o + 4 {
        return None;
    }
    let c = u32_em(tabela, o);
    if ponteiro_valido(c) { Some(c) } else { None }
}

fn ler32(emu: &mut Emu, a: u32) -> Option<u32> {
    if emu.mem.is_mapped(a) && emu.mem.is_mapped(a + 3) { Some(emu.mem.read32(a)) } else { None }
}
fn lerf(emu: &mut Emu, a: u32) -> Option<f32> {
    ler32(emu, a).map(f32::from_bits)
}

fn ler_medidor(emu: &mut Emu, obj: u32, ofs_atual: u32, ofs_total: u32) -> Option<f32> {
    if !ponteiro_valido(obj) {
        return None;
    }
    fracao_medidor(lerf(emu, obj + ofs_atual)?, lerf(emu, obj + ofs_total)?)
}

/// (combate local, tempo restante em segundos) lidos do gerente da batalha
fn ler_gerente(emu: &mut Emu) -> (Option<u32>, Option<f32>) {
    let Some(g) = ler32(emu, PTR_GERENTE).filter(|&g| ponteiro_valido(g)) else { return (None, None) };
    let tempo = match (ler32(emu, g + OFS_GERENTE_TEMPO), ler32(emu, TICKS_POR_SEGUNDO)) {
        (Some(t), Some(tps)) => tempo_em_segundos(t as i32, tps),
        _ => None,
    };
    let local = (|| {
        let lista = ler32(emu, g + 0x50).filter(|&p| ponteiro_valido(p))?;
        let id = ler32(emu, lista + 0x20)?;
        let tab = ler32(emu, g + 0x88).filter(|&p| ponteiro_valido(p))?;
        combate_local(&ler(emu, tab, 4 * 0x30)?, id)
    })();
    (local, tempo)
}

fn f32_em(b: &[u8], o: usize) -> f32 {
    f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn u32_em(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// decodifica os primeiros 0x20 bytes do objeto de HP; None se os valores não forem plausíveis
pub fn decodificar_hp(b: &[u8]) -> Option<([f32; 4], [f32; 4])> {
    if b.len() < 0x20 {
        return None;
    }
    let mut hp = [0.0; 4];
    let mut max = [0.0; 4];
    for i in 0..4 {
        hp[i] = f32_em(b, i * 4);
        max[i] = f32_em(b, 0x10 + i * 4);
        let ok_max = max[i].is_finite() && max[i] >= 1.0 && max[i] <= 9999.0;
        let ok_hp = hp[i].is_finite() && hp[i] >= -9999.0 && hp[i] <= max[i] + 0.5;
        if !ok_max || !ok_hp {
            return None;
        }
        hp[i] = hp[i].max(0.0);
    }
    Some((hp, max))
}

/// posição (x, y, z) do robô a partir dos bytes do objeto de combate (≥ 0x20 bytes)
pub fn decodificar_posicao(b_comb: &[u8]) -> [f32; 3] {
    [f32_em(b_comb, OFS_POSICAO), f32_em(b_comb, OFS_POSICAO + 4), f32_em(b_comb, OFS_POSICAO + 8)]
}

/// valida a cadeia a partir de bytes já lidos: combate (≥ 0x914 bytes) e HP (≥ 0x7F8 bytes)
pub fn validar(combate: u32, b_comb: &[u8], b_hp: &[u8]) -> Option<Robo> {
    if b_comb.len() < 0x914 || b_hp.len() < 0x7F8 || u32_em(b_comb, 0) != VTABLE_COMBATE {
        return None;
    }
    let hp_obj = u32_em(b_comb, OFS_PTR_HP as usize);
    if !ponteiro_valido(hp_obj) || u32_em(b_hp, OFS_HP_VOLTA as usize) != combate {
        return None;
    }
    let (hp, hp_max) = decodificar_hp(b_hp)?;
    let pos = decodificar_posicao(b_comb);
    Some(Robo { combate, hp_obj, hp, hp_max, pos, ..Default::default() })
}

fn ler(emu: &mut Emu, a: u32, n: usize) -> Option<Vec<u8>> {
    if !emu.mem.is_mapped(a) || !emu.mem.is_mapped(a + n as u32 - 1) {
        return None;
    }
    Some(emu.mem.read_vec(a, n))
}

fn ler_robo(emu: &mut Emu, combate: u32) -> Option<Robo> {
    let bc = ler(emu, combate, 0x914)?;
    let hp_obj = u32_em(&bc, OFS_PTR_HP as usize);
    if !ponteiro_valido(hp_obj) {
        return None;
    }
    let bh = ler(emu, hp_obj, 0x7F8)?;
    let mut r = validar(combate, &bc, &bh)?;
    let mf = u32_em(&bc, OFS_PTR_MEDAFORCE as usize);
    r.medaforce = ler_medidor(emu, mf, 0xD8, 0xCC);
    let mut carga = [0.0; 4];
    let mut ok = true;
    for i in 0..4 {
        let p = u32_em(&bc, OFS_PTR_PECAS as usize + 4 * i);
        match ler_medidor(emu, p, 0xC8, 0xCC) {
            Some(v) => carga[i] = v,
            None => ok = false,
        }
    }
    r.carga = ok.then_some(carga);
    Some(r)
}

/// varre o heap pela vtable do objeto de combate (lento: só quando o cache cai)
fn varrer(emu: &mut Emu) -> Vec<u32> {
    let mut achados = Vec::new();
    let mut a = HEAP_INI;
    const BLOCO: u32 = 0x1000;
    while a < HEAP_FIM {
        if emu.mem.is_mapped(a) && emu.mem.is_mapped(a + BLOCO - 1) {
            let b = emu.mem.read_vec(a, BLOCO as usize);
            for (i, w) in b.chunks_exact(4).enumerate() {
                if u32::from_le_bytes([w[0], w[1], w[2], w[3]]) == VTABLE_COMBATE {
                    achados.push(a + (i as u32) * 4);
                }
            }
        }
        a += BLOCO;
    }
    achados
}

struct Cache {
    combates: Vec<u32>,
    ultima_varredura: u64,
}
static CACHE: Mutex<Cache> = Mutex::new(Cache { combates: Vec::new(), ultima_varredura: 0 });

/// último estado lido (para o HUD); None fora da batalha
pub static ULTIMO: Mutex<Option<EstadoBatalha>> = Mutex::new(None);

/// lê o estado da batalha; `varrer_se_preciso` permite a varredura do heap (no máximo a cada 30 quadros)
pub fn ler_batalha(emu: &mut Emu, varrer_se_preciso: bool) -> Option<EstadoBatalha> {
    let combates = CACHE.lock().unwrap().combates.clone();
    let mut robos: Vec<Robo> = combates.iter().filter_map(|&c| ler_robo(emu, c)).collect();
    if robos.len() < 2 && varrer_se_preciso {
        let quadro = emu.frames;
        let pode = { let c = CACHE.lock().unwrap(); c.ultima_varredura == 0 || quadro >= c.ultima_varredura + 30 };
        if pode {
            let novos = varrer(emu);
            if *PASSO.get().unwrap_or(&0) > 0 {
                let diag: Vec<String> = novos.iter().map(|&c| { let p = emu.mem.read32(c + OFS_PTR_HP); format!("0x{c:08X}->hp 0x{p:08X} volta 0x{:08X}", if emu.mem.is_mapped(p) { emu.mem.read32(p + OFS_HP_VOLTA) } else { 0 }) }).collect();
                eprintln!("ESTADO varredura q{} {}", quadro, diag.join(", "));
            }
            robos = novos.iter().filter_map(|&c| ler_robo(emu, c)).collect();
            let mut c = CACHE.lock().unwrap();
            c.combates = robos.iter().map(|r| r.combate).collect();
            c.ultima_varredura = quadro.max(1);
        }
    }
    robos.sort_by_key(|r| r.combate);
    if robos.is_empty() {
        return None;
    }
    let (local, tempo) = ler_gerente(emu);
    Some(EstadoBatalha { robos, local, tempo })
}

fn fmt_robo(r: &Robo) -> String {
    let p: Vec<String> = (0..4).map(|i| format!("{}={:.1}/{:.0}", PECAS[i], r.hp[i], r.hp_max[i])).collect();
    let mf = r.medaforce.map(|m| format!(" mf={:.1}%", m * 100.0)).unwrap_or_default();
    let cg = r.carga.map(|c| format!(" carga={:.2}/{:.2}/{:.2}/{:.2}", c[0], c[1], c[2], c[3])).unwrap_or_default();
    format!("comb=0x{:08X} hp=0x{:08X} pos=({:.2},{:.2},{:.2}) {}{}{}", r.combate, r.hp_obj, r.pos[0], r.pos[1], r.pos[2], p.join(" "), mf, cg)
}

/// chamado a cada VBlank; só lê memória quando a cena é batalha ou o diagnóstico pede
pub fn observar(emu: &mut Emu) {
    let passo: u64 = *PASSO.get_or_init(|| std::env::var("MEDAROT_ESTADO").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    let dump = DUMP.get_or_init(|| std::env::var("MEDAROT_ESTADO_DUMP").ok().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default());
    let em_batalha = crate::cenas::cena_atual() == crate::cenas::Cena::Batalha;
    let imprimir = passo > 0 && emu.frames % passo == 0;
    let despejar = dump.contains(&emu.frames);
    if !em_batalha && !imprimir && !despejar {
        if ULTIMO.lock().unwrap().is_some() {
            *ULTIMO.lock().unwrap() = None;
        }
        return;
    }
    let e = ler_batalha(emu, true);
    if imprimir {
        match &e {
            Some(e) => {
                let r: Vec<String> = e.robos.iter().map(fmt_robo).collect();
                let dist = if e.robos.len() >= 2 { format!(" dist={:.2}", e.robos[0].distancia_xz(&e.robos[1])) } else { String::new() };
                let loc = e.local.map(|c| format!(" local=0x{c:08X}")).unwrap_or_default();
                let t = e.tempo.map(|t| format!(" tempo={t:.2}s")).unwrap_or_default();
                eprintln!("ESTADO q{} {}{}{}{}", emu.frames, r.join(" | "), dist, loc, t);
            }
            None => eprintln!("ESTADO q{} sem robos", emu.frames),
        }
    }
    if imprimir {
        // MEDAROT_ESTADO_VIGIAR=hex,hex,...: imprime palavras soltas (u32 e f32) para validar candidatos
        if let Ok(v) = std::env::var("MEDAROT_ESTADO_VIGIAR") {
            let ws: Vec<String> = v.split(',').filter_map(|x| u32::from_str_radix(x.trim().trim_start_matches("0x"), 16).ok()).map(|a| {
                let w = if emu.mem.is_mapped(a) { emu.mem.read32(a) } else { 0 };
                format!("[{a:08X}]={w}/{:.3}", f32::from_bits(w))
            }).collect();
            eprintln!("VIGIAR q{} {}", emu.frames, ws.join(" "));
        }
    }
    if despejar {
        let dir = std::env::var("MEDAROT_ESTADO_DIR").unwrap_or_else(|_| ".".into());
        for (i, r) in e.iter().flat_map(|e| e.robos.iter()).enumerate() {
            if let Some(b) = ler(emu, r.combate, 0x1000) {
                let _ = std::fs::write(format!("{dir}/p{}_q{}_r{i}_comb.bin", std::process::id(), emu.frames), b);
            }
            if let Some(b) = ler(emu, r.hp_obj, TAM_HP) {
                let _ = std::fs::write(format!("{dir}/p{}_q{}_r{i}_hp.bin", std::process::id(), emu.frames), b);
            }
        }
        // MEDAROT_ESTADO_AMPLO=1: também grava as regiões mapeadas (app + heaps) para busca por diferença
        if std::env::var("MEDAROT_ESTADO_AMPLO").is_ok() {
            for (ini, fim, nome) in [(0x0010_0000u32, 0x0060_0000u32, "app"), (HEAP_INI, HEAP_FIM, "heap"), (0x1400_0000, 0x1C00_0000, "linear")] {
                let mut b = Vec::new();
                let mut a = ini;
                while a < fim {
                    if emu.mem.is_mapped(a) { b.extend(emu.mem.read_vec(a, 0x1000)); } else { b.extend(std::iter::repeat(0u8).take(0x1000)); }
                    a += 0x1000;
                }
                let _ = std::fs::write(format!("{dir}/p{}_q{}_{nome}.bin", std::process::id(), emu.frames), b);
            }
        }
    }
    *ULTIMO.lock().unwrap() = if em_batalha { e } else { None };
}

static PASSO: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
static DUMP: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();

#[cfg(test)]
mod testes {
    use super::*;

    fn hp_bytes(hp: [f32; 4], max: [f32; 4], volta: u32) -> Vec<u8> {
        let mut b = vec![0u8; 0x7F8];
        for i in 0..4 {
            b[i * 4..i * 4 + 4].copy_from_slice(&hp[i].to_le_bytes());
            b[0x10 + i * 4..0x14 + i * 4].copy_from_slice(&max[i].to_le_bytes());
        }
        b[0x7F4..0x7F8].copy_from_slice(&volta.to_le_bytes());
        b
    }
    fn comb_bytes(vt: u32, hp: u32) -> Vec<u8> {
        let mut b = vec![0u8; 0x914];
        b[0..4].copy_from_slice(&vt.to_le_bytes());
        b[0x910..0x914].copy_from_slice(&hp.to_le_bytes());
        b
    }

    #[test]
    fn decodifica_hp_do_estado_4() {
        // valores do dump do estado 4 (FORMULAS_FECHADAS.md §7)
        let b = hp_bytes([143.072, 190.0, 190.0, 210.0], [170.0, 190.0, 190.0, 210.0], 0);
        let (hp, max) = decodificar_hp(&b).unwrap();
        assert!((hp[0] - 143.072).abs() < 1e-3);
        assert_eq!(max, [170.0, 190.0, 190.0, 210.0]);
    }

    #[test]
    fn rejeita_lixo_e_hp_acima_do_maximo() {
        assert!(decodificar_hp(&hp_bytes([10.0; 4], [0.0; 4], 0)).is_none());
        assert!(decodificar_hp(&hp_bytes([300.0, 1.0, 1.0, 1.0], [200.0; 4], 0)).is_none());
        assert!(decodificar_hp(&hp_bytes([f32::NAN, 1.0, 1.0, 1.0], [200.0; 4], 0)).is_none());
        assert!(decodificar_hp(&[0u8; 8]).is_none());
    }

    #[test]
    fn hp_negativo_vira_zero() {
        let (hp, _) = decodificar_hp(&hp_bytes([-3.0, 1.0, 1.0, 1.0], [100.0; 4], 0)).unwrap();
        assert_eq!(hp[0], 0.0);
    }

    #[test]
    fn valida_cadeia_combate_hp_combate() {
        let c = 0x0853_2870;
        let h = 0x157B_55E4;
        let r = validar(c, &comb_bytes(VTABLE_COMBATE, h), &hp_bytes([50.0; 4], [100.0; 4], c)).unwrap();
        assert_eq!(r.hp_obj, h);
        assert_eq!(r.fracao(2), 0.5);
        // vtable errada, ponteiro fora do heap, volta errada
        assert!(validar(c, &comb_bytes(0x1234, h), &hp_bytes([50.0; 4], [100.0; 4], c)).is_none());
        assert!(validar(c, &comb_bytes(VTABLE_COMBATE, 0x100), &hp_bytes([50.0; 4], [100.0; 4], c)).is_none());
        assert!(validar(c, &comb_bytes(VTABLE_COMBATE, h), &hp_bytes([50.0; 4], [100.0; 4], c + 4)).is_none());
    }

    #[test]
    fn le_a_posicao_do_robo_no_objeto_de_combate() {
        // valores do dump de 01/12/2026 (rota de andar de lado): q10950, robô do host em (-64,97; 0,04; -220,7)
        let mut b = comb_bytes(VTABLE_COMBATE, 0x157B_55E4);
        for (i, v) in [-64.97f32, 0.04, -220.7].iter().enumerate() {
            b[0x14 + i * 4..0x18 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        assert_eq!(decodificar_posicao(&b), [-64.97, 0.04, -220.7]);
        let r = validar(0x0853_2870, &b, &hp_bytes([50.0; 4], [100.0; 4], 0x0853_2870)).unwrap();
        assert_eq!(r.pos[2], -220.7);
    }

    #[test]
    fn robos_encostados_ficam_a_105_de_distancia() {
        // rota_dano (os dois apertam para a frente): x = -52,56 e +52,56, z ≈ 0 desde q10600; é contato, não trava
        let a = Robo { pos: [-52.56, 0.04, -0.004], ..Default::default() };
        let b = Robo { pos: [52.56, 0.04, -0.012], ..Default::default() };
        assert!((a.distancia_xz(&b) - 105.12).abs() < 0.01);
    }

    #[test]
    fn medidores_e_tempo_do_gerente() {
        // rota_tiro 01/12/2026: Medaforce 113,7/400 em q13000; rifle recarregando 396/1000; tempo 3664 ticks = 183"20
        assert!((fracao_medidor(113.69657, 400.0).unwrap() - 0.28424).abs() < 1e-4);
        assert_eq!(fracao_medidor(396.0, 1000.0), Some(0.396));
        assert_eq!(fracao_medidor(5.0, 0.0), None);
        assert_eq!(fracao_medidor(f32::NAN, 400.0), None);
        assert_eq!(tempo_em_segundos(3664, 20), Some(183.2));
        assert_eq!(tempo_em_segundos(-5, 20), Some(0.0));
        assert_eq!(tempo_em_segundos(3664, 0), None);
    }

    #[test]
    fn jogador_local_pela_tabela_do_gerente() {
        // tabela do gerente na luta de rede: id 0 = 0x08532870 (host), id 2 = 0x08549D48 (convidado), 1 e 3 vazios
        let mut tab = vec![0u8; 4 * 0x30];
        tab[0x10..0x14].copy_from_slice(&0x0853_2870u32.to_le_bytes());
        tab[0x70..0x74].copy_from_slice(&0x0854_9D48u32.to_le_bytes());
        assert_eq!(combate_local(&tab, 0), Some(0x0853_2870));
        assert_eq!(combate_local(&tab, 2), Some(0x0854_9D48));
        assert_eq!(combate_local(&tab, 1), None);
        assert_eq!(combate_local(&tab, 7), None);
        let r = |c| Robo { combate: c, medaforce: Some(0.5), ..Default::default() };
        let mut e = EstadoBatalha { robos: vec![r(0x0853_2870), r(0x0854_9D48)], local: Some(0x0854_9D48), tempo: None };
        let p = papeis(&e);
        assert_eq!((p.jogador, p.inimigo, p.medaforce), (1, 0, Some(0.5)));
        e.local = None;
        assert_eq!(papeis(&e).jogador, 0);
    }
}
