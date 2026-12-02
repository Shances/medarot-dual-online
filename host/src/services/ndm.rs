//! ndm:u: daemons de rede (ref/zakuro/services/misc.rs:74-81)
//! no-ops seguros que apenas confirmam o estado offline

use crate::emu::Emu;
use crate::ipc::{CommandBuffer, Header};

pub fn handle(emu: &mut Emu, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command();
    match command {
        // EnterExclusiveState, LeaveExclusiveState, SuspendDaemons, ResumeDaemons, OverrideDefaultDaemons
        0x0001 | 0x0002 | 0x0006 | 0x0007 | 0x0008 | 0x0009 | 0x000A | 0x000E | 0x0014 => {
            buffer.reply(&mut emu.mem, command, &[]);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::Header;

    #[test]
    fn ndm_comandos_offline_respondem_sucesso() {
        let mut emu = Emu::for_tests();
        let thread_id = emu.kernel.create_thread("main", 0x0010_0000, 0x1000_0000, 0, 0x30, 0);
        let tls = emu.kernel.threads[thread_id].tls;
        let buffer = CommandBuffer::new(tls);

        for cmd in [0x0001, 0x0002, 0x0006, 0x0007, 0x0008, 0x0009, 0x000A, 0x000E, 0x0014] {
            let header = Header::new(cmd, 1, 0);
            assert!(handle(&mut emu, &buffer, header));
            assert_eq!(buffer.header(&mut emu.mem).command(), cmd);
            assert_eq!(buffer.get(&mut emu.mem, 1), 0); // sucesso
        }
        assert!(!handle(&mut emu, &buffer, Header::new(0xFFFF, 1, 0)));
    }
}


