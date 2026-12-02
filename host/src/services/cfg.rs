//! cfg:u, blocos de configuração (ref/zakuro/services/cfg.rs:30-146)

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Header};

pub struct CfgState {
    /// 0 Japão (padrão, o jogo é japonês, INFERÊNCIA), 1 EUA, 2 Europa
    pub region: u8,
    /// 0 japonês
    pub language: u8,
}

/// o hash do console que GenHashConsoleUnique dá (ref/zakuro/services/cfg.rs:27-28)
const CONSOLE_HASH: u64 = 0x0000_5255_3341_5A55;

/// os parâmetros de fábrica da câmera estéreo; zeros viram NaN no 3D (ref/zakuro/services/cfg.rs:72-75, 136-142)
const STEREO_CAMERA: [f32; 8] = [62.0, 289.0, 76.8, 46.08, 10.0, 5.0, 55.58, 21.57];

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    let region = emu.services.cfg.region as u32;
    match command {
        // GetConfigInfoBlk2(tamanho, bloco, buffer de saída)
        0x0001 => {
            let size = buffer.get(&mut emu.mem, 1);
            let block = buffer.get(&mut emu.mem, 2);
            let out = buffer.get(&mut emu.mem, 4);
            let data = config_block(emu, block, size.min(0x1000));
            emu.mem.write_bytes(out, &data);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        // SecureInfoGetRegion
        0x0002 => buffer.reply(&mut emu.mem, command, &[region]),
        // GenHashConsoleUnique
        0x0003 => buffer.reply(&mut emu.mem, command, &[CONSOLE_HASH as u32, (CONSOLE_HASH >> 32) as u32]),
        // GetRegionCanadaUSA
        0x0004 => buffer.reply(&mut emu.mem, command, &[(region == 1) as u32]),
        // GetSystemModel, 0 old 3DS
        0x0005 => buffer.reply(&mut emu.mem, command, &[0]),
        // GetModelNintendo2DS, 1 = não é 2DS
        0x0006 => buffer.reply(&mut emu.mem, command, &[1]),
        _ => return false,
    }
    true
}

fn config_block(emu: &mut Emu, block: u32, size: u32) -> Vec<u8> {
    let mut data = vec![0u8; size as usize];
    match block {
        // nome do usuário em UTF-16
        0x000A_0000 => {
            for (i, unit) in "Host".encode_utf16().enumerate() {
                if i * 2 + 1 < data.len() {
                    data[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
                }
            }
        }
        // aniversário, mês e dia
        0x000A_0001 if data.len() >= 2 => {
            data[0] = 1;
            data[1] = 1;
        }
        // idioma
        0x000A_0002 if !data.is_empty() => data[0] = emu.services.cfg.language,
        // país no último byte: 1 Japão, 49 EUA, 110 Reino Unido (INFERÊNCIA para o Japão)
        0x000B_0000 | 0x000B_0001 if data.len() >= 4 => {
            data[3] = match emu.services.cfg.region {
                0 => 1,
                1 => 49,
                _ => 110,
            };
        }
        // versão do EULA
        0x000D_0000 if data.len() >= 2 => {
            data[0] = 1;
            data[1] = 1;
        }
        // saída de som estéreo
        0x0007_0001 if !data.is_empty() => data[0] = 1,
        // controle dos pais (desligado) e 3D, zeros
        0x000C_0000 | 0x0005_0001 => {}
        0x0005_0005 => {
            for (chunk, value) in data.chunks_exact_mut(4).zip(STEREO_CAMERA) {
                chunk.copy_from_slice(&value.to_le_bytes());
            }
        }
        other => warn!("cfg: bloco 0x{other:08X} não implementado, devolve 0x{size:X} zeros"),
    }
    data
}
