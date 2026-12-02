//! srv:, o diretório de serviços (ref/zakuro/services/srv.rs:16-90)

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Header};
use crate::kernel::{KObject, Session};

#[derive(Default)]
pub struct SrvState {
    /// o semáforo de notificações, feito no primeiro EnableNotification
    pub semaphore: Option<u32>,
    /// os serviços que o jogo pediu, em ordem
    pub requested: Vec<String>,
}

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    match command {
        // RegisterClient
        0x0001 => buffer.reply(&mut emu.mem, command, &[]),
        // EnableNotification, devolve o semáforo
        0x0002 => {
            let handle = match emu.services.srv.semaphore {
                Some(handle) => handle,
                None => {
                    let (_, handle) = emu.kernel.create_handle(KObject::Semaphore { count: 0, max: 16 }, "srv:notification");
                    emu.services.srv.semaphore = Some(handle);
                    handle
                }
            };
            buffer.reply_with_handle(&mut emu.mem, command, handle);
        }
        // GetServiceHandle(nome[8], tamanho, flags)
        0x0005 => {
            let mut bytes = [0u8; 8];
            bytes[..4].copy_from_slice(&buffer.get(&mut emu.mem, 1).to_le_bytes());
            bytes[4..].copy_from_slice(&buffer.get(&mut emu.mem, 2).to_le_bytes());
            let length = buffer.get(&mut emu.mem, 3).min(8) as usize;
            let name = String::from_utf8_lossy(&bytes[..length]).trim_end_matches('\0').to_owned();
            let (_, handle) = emu.kernel.create_handle(KObject::Session(Session { service: name.clone(), sub: 0 }), &name);
            debug!("srv:GetServiceHandle(\"{name}\") -> 0x{handle:X}");
            if !emu.services.srv.requested.contains(&name) {
                info!("o jogo pediu o serviço {name}");
                emu.services.srv.requested.push(name);
            }
            buffer.reply_with_handle(&mut emu.mem, command, handle);
        }
        // Subscribe, Unsubscribe
        0x0009 | 0x000A => buffer.reply(&mut emu.mem, command, &[]),
        // ReceiveNotification, nenhuma
        0x000B => buffer.reply(&mut emu.mem, command, &[0]),
        // IsServiceRegistered
        0x000E => buffer.reply(&mut emu.mem, command, &[1]),
        _ => return false,
    }
    true
}
