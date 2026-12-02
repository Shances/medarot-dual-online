//! APT:U, o gerenciador de applets (ref/zakuro/services/apt.rs:135-470, só o que o jogo usa no começo)

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::{KObject, ObjectId, ResetType};

/// o sinal que acorda um título (ref/zakuro/services/apt.rs:8-10)
pub const SIGNAL_WAKEUP: u32 = 1;
/// "nenhum parâmetro esperando" (ref/zakuro/services/apt.rs:291)
const NO_PARAMETER: u32 = 0xC8A0_CFFC;

#[derive(Debug, Clone)]
pub struct Parameter {
    pub sender: u32,
    pub destination: u32,
    pub signal: u32,
    pub buffer: Vec<u8>,
}

#[derive(Default)]
pub struct AptState {
    pub lock: Option<u32>,
    pub parameter_event: Option<ObjectId>,
    pub notification_event: Option<ObjectId>,
    pub parameter: Option<Parameter>,
    pub cpu_time_limit: u32,
}

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    match command {
        // GetLockHandle(flags) => resultado, atributos, estado de energia, lock
        0x0001 => {
            let attributes = buffer.get(&mut emu.mem, 1);
            let lock = match emu.services.apt.lock {
                Some(lock) => lock,
                None => {
                    let (_, lock) = emu.kernel.create_handle(KObject::Mutex { owner: None, count: 0 }, "APT:lock");
                    emu.services.apt.lock = Some(lock);
                    lock
                }
            };
            for (i, value) in [Header::new(command, 3, 2).0, 0, attributes, 0, Descriptor::handles(1), lock].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // Initialize(app id, atributos) => eventos de notificação e de parâmetro; o Wakeup fica esperando
        0x0002 => {
            let (notification_object, notification) = emu.kernel.create_event(ResetType::OneShot, "APT:notification");
            let (parameter_object, parameter) = emu.kernel.create_event(ResetType::OneShot, "APT:parameter");
            emu.services.apt.notification_event = Some(notification_object);
            emu.services.apt.parameter_event = Some(parameter_object);
            let destination = buffer.get(&mut emu.mem, 1);
            emu.services.apt.parameter = Some(Parameter { sender: 0, destination, signal: SIGNAL_WAKEUP, buffer: Vec::new() });
            emu.kernel.signal_event(parameter_object);
            for (i, value) in [Header::new(command, 1, 3).0, 0, Descriptor::handles(2), notification, parameter].into_iter().enumerate() {
                buffer.set(&mut emu.mem, i as u32, value);
            }
        }
        // Enable, Finalize
        0x0003 | 0x0004 => buffer.reply(&mut emu.mem, command, &[]),
        // GetAppletManInfo (ref/zakuro/services/apt.rs:204-206)
        0x0005 => buffer.reply(&mut emu.mem, command, &[0, 0, 0x101, 0x300]),
        // GetAppletInfo (ref/zakuro/services/apt.rs:209-216)
        0x0006 => buffer.reply(&mut emu.mem, command, &[0, 0, 0, 1, 1, 0]),
        // IsRegistered (ref/zakuro/services/apt.rs:221-226)
        0x0009 => buffer.reply(&mut emu.mem, command, &[1]),
        // InquireNotification => nenhuma
        0x000B => buffer.reply(&mut emu.mem, command, &[0]),
        // ReceiveParameter, GlanceParameter
        0x000D | 0x000E => {
            let parameter = if command == 0x000E { emu.services.apt.parameter.clone() } else { emu.services.apt.parameter.take() };
            match parameter {
                Some(parameter) => {
                    let (pointer, capacity) = buffer.static_buffer(&mut emu.mem, 0);
                    let size = (parameter.buffer.len() as u32).min(capacity);
                    let words = [
                        Header::new(command, 4, 4).0,
                        0,
                        parameter.sender,
                        parameter.signal,
                        size,
                        Descriptor::move_handles(1),
                        0,
                        Descriptor::static_buffer(size, 0),
                        pointer,
                    ];
                    for (i, value) in words.into_iter().enumerate() {
                        buffer.set(&mut emu.mem, i as u32, value);
                    }
                    if size > 0 && pointer != 0 {
                        emu.mem.write_bytes(pointer, &parameter.buffer[..size as usize]);
                    }
                    debug!("APT: parâmetro sinal {} de 0x{:X} para 0x{:X}", parameter.signal, parameter.sender, parameter.destination);
                }
                None => buffer.reply_error(&mut emu.mem, command, NO_PARAMETER),
            }
        }
        // CancelParameter
        0x000F => {
            emu.services.apt.parameter = None;
            buffer.reply(&mut emu.mem, command, &[1]);
        }
        // PrepareToStartApplication, StartApplication e similares (ref/zakuro/services/apt.rs:349-351)
        0x0015 | 0x0017 | 0x0019 | 0x001B | 0x001F => buffer.reply(&mut emu.mem, command, &[]),
        // ReplySleepQuery, ReplySleepNotificationComplete
        0x003E | 0x003F => buffer.reply(&mut emu.mem, command, &[]),
        // NotifyToWait
        0x0043 => buffer.reply(&mut emu.mem, command, &[]),
        // AppletUtility => resultado e uma palavra de saída (ref/zakuro/services/apt.rs:425-429)
        0x004B => buffer.reply(&mut emu.mem, command, &[0]),
        // SetAppCpuTimeLimit, GetAppCpuTimeLimit (ref/zakuro/services/apt.rs:431-440)
        0x004F => {
            emu.services.apt.cpu_time_limit = buffer.get(&mut emu.mem, 2);
            buffer.reply(&mut emu.mem, command, &[]);
        }
        0x0050 => {
            let limit = emu.services.apt.cpu_time_limit;
            buffer.reply(&mut emu.mem, command, &[limit]);
        }
        // SetScreenCapPostPermission, GetScreenCapPostPermission (ref/zakuro/services/apt.rs:442-448)
        0x0055 => buffer.reply(&mut emu.mem, command, &[]),
        0x0056 => buffer.reply(&mut emu.mem, command, &[1]),
        // CheckNew3DSApp, CheckNew3DS: old 3DS
        0x0101 | 0x0102 => buffer.reply(&mut emu.mem, command, &[0]),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apt_applet_info_e_cpu_limit() {
        let mut emu = Emu::for_tests();
        let thread_id = emu.kernel.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let tls = emu.kernel.threads[thread_id].tls;
        let buffer = CommandBuffer::new(tls);


        // GetAppletManInfo (0x0005)
        assert!(handle(&mut emu, &buffer, Header::new(0x0005, 0, 0)));
        assert_eq!(buffer.get(&mut emu.mem, 1), 0); // result = ok
        assert_eq!(buffer.get(&mut emu.mem, 4), 0x101);

        // IsRegistered (0x0009)
        assert!(handle(&mut emu, &buffer, Header::new(0x0009, 1, 0)));
        assert_eq!(buffer.get(&mut emu.mem, 1), 0);
        assert_eq!(buffer.get(&mut emu.mem, 2), 1);

        // SetAppCpuTimeLimit (0x004F) / GetAppCpuTimeLimit (0x0050)
        buffer.set(&mut emu.mem, 2, 80);
        assert!(handle(&mut emu, &buffer, Header::new(0x004F, 2, 0)));
        assert!(handle(&mut emu, &buffer, Header::new(0x0050, 1, 0)));
        assert_eq!(buffer.get(&mut emu.mem, 1), 0);
        assert_eq!(buffer.get(&mut emu.mem, 2), 80);
    }
}

