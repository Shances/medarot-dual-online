//! o relógio do guest: ticks do ARM11 a 268.111.856 Hz derivados do relógio do host
//! (ref/zakuro/kernel/thread.rs:11-17 dá a frequência e a conversão de ns para ticks)
//! no modo rápido, quando todas as threads esperam, o relógio pula até o próximo evento em vez de dormir

use std::time::Instant;

pub const CPU_HZ: u64 = 268_111_856;
/// um quadro a 60 Hz
pub const TICKS_PER_FRAME: u64 = CPU_HZ / 60;

pub const fn nanos_to_ticks(nanos: u64) -> u64 {
    (nanos / 1_000_000_000) * CPU_HZ + (nanos % 1_000_000_000) * CPU_HZ / 1_000_000_000
}

pub const fn ticks_to_nanos(ticks: u64) -> u64 {
    (ticks / CPU_HZ) * 1_000_000_000 + (ticks % CPU_HZ) * 1_000_000_000 / CPU_HZ
}

pub struct Clock {
    start: Instant,
    /// ticks pulados no modo rápido
    skipped: u64,
    /// o maior valor já dado, para nunca andar para trás
    last: u64,
    /// o último GetSystemTick, dois seguidos nunca são iguais
    last_tick: u64,
    pub fast: bool,
}

impl Clock {
    pub fn new(fast: bool) -> Clock {
        Clock { start: Instant::now(), skipped: 0, last: 0, last_tick: 0, fast }
    }

    /// o tick de agora
    pub fn now(&mut self) -> u64 {
        let nanos = self.start.elapsed().as_nanos();
        let ticks = (nanos * CPU_HZ as u128 / 1_000_000_000) as u64 + self.skipped;
        self.last = self.last.max(ticks);
        self.last
    }

    /// o que o svcGetSystemTick devolve, estritamente crescente
    pub fn system_tick(&mut self) -> u64 {
        let now = self.now();
        self.last_tick = now.max(self.last_tick + 1);
        self.last = self.last.max(self.last_tick);
        self.last_tick
    }

    /// avança o relógio até at (modo rápido)
    pub fn skip_to(&mut self, at: u64) {
        let now = self.now();
        if at > now {
            self.skipped += at - now;
            self.last = at;
        }
    }

    pub fn skipped(&self) -> u64 {
        self.skipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn um_segundo_e_a_frequencia_do_arm11() {
        assert_eq!(nanos_to_ticks(1_000_000_000), CPU_HZ);
        assert!(ticks_to_nanos(nanos_to_ticks(16_666_666)).abs_diff(16_666_666) < 10);
    }

    #[test]
    fn o_tick_so_cresce_e_pula_no_modo_rapido() {
        let mut clock = Clock::new(true);
        let a = clock.system_tick();
        let b = clock.system_tick();
        assert!(b > a);
        clock.skip_to(a + 10 * CPU_HZ);
        assert!(clock.now() >= a + 10 * CPU_HZ);
        assert!(clock.skipped() > 0);
    }
}
