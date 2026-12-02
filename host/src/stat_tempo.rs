//! Estatísticas de tempo de apresentação e ritmo de quadro (fase 9)
//! Mede com custo desprezível e sem readback:
//! - Instante de apresentação (ns)
//! - Intervalo desde a anterior (ns/ms)
//! - Passo de interpolação (0, 1, 2)
//! - Tempo de computação do quadro do jogo (ms) e contagem de draws

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;

pub struct StatTempo {
    pub writer: BufWriter<File>,
    start: Instant,
    last_present: Option<Instant>,
    game_frame_start: Instant,
    last_game_time_ms: f64,
    last_game_draws: u32,

    present_intervals_ms: Vec<f64>,
    game_times_ms: Vec<f64>,
    intervals_gt_20: usize,
    intervals_gt_33: usize,
    game_gt_50: usize,
    total_presentations: u64,
}

impl StatTempo {
    pub fn new(path: &Path) -> Result<Self, String> {
        let file = File::create(path).map_err(|e| format!("não criei {}: {e}", path.display()))?;
        let mut writer = BufWriter::new(file);
        let _ = writeln!(writer, "instante_ns,intervalo_ns,passo,tempo_jogo_ms,draws");
        let now = Instant::now();
        Ok(Self {
            writer,
            start: now,
            last_present: None,
            game_frame_start: now,
            last_game_time_ms: 0.0,
            last_game_draws: 0,
            present_intervals_ms: Vec::with_capacity(3600),
            game_times_ms: Vec::with_capacity(1200),
            intervals_gt_20: 0,
            intervals_gt_33: 0,
            game_gt_50: 0,
            total_presentations: 0,
        })
    }

    pub fn on_game_frame(&mut self, draws: u32) {
        let now = Instant::now();
        let time_ms = now.duration_since(self.game_frame_start).as_secs_f64() * 1000.0;
        self.game_frame_start = now;
        self.last_game_time_ms = time_ms;
        self.last_game_draws = draws;
        self.game_times_ms.push(time_ms);
        if time_ms > 50.0 {
            self.game_gt_50 += 1;
        }
    }

    pub fn on_present(&mut self, step: usize) {
        let now = Instant::now();
        let instante_ns = now.duration_since(self.start).as_nanos();
        let intervalo_ns = match self.last_present {
            Some(last) => now.duration_since(last).as_nanos(),
            None => 0,
        };
        self.last_present = Some(now);
        self.total_presentations += 1;

        if intervalo_ns > 0 {
            let intervalo_ms = intervalo_ns as f64 / 1_000_000.0;
            self.present_intervals_ms.push(intervalo_ms);
            if intervalo_ms > 20.0 {
                self.intervals_gt_20 += 1;
            }
            if intervalo_ms > 33.333 {
                self.intervals_gt_33 += 1;
            }
        }

        let _ = writeln!(
            self.writer,
            "{},{},{},{:.2},{}",
            instante_ns, intervalo_ns, step, self.last_game_time_ms, self.last_game_draws
        );

        if self.total_presentations % 600 == 0 {
            self.print_summary();
        }
    }

    pub fn print_summary(&self) {
        let mut intervals = self.present_intervals_ms.clone();
        intervals.sort_by(|a, b| a.total_cmp(b));

        let mut game_times = self.game_times_ms.clone();
        game_times.sort_by(|a, b| a.total_cmp(b));

        let percentile = |v: &[f64], pct: f64| -> f64 {
            if v.is_empty() {
                return 0.0;
            }
            let idx = ((v.len() as f64) * pct / 100.0).round() as usize;
            v[idx.min(v.len() - 1)]
        };

        let p50 = percentile(&intervals, 50.0);
        let p95 = percentile(&intervals, 95.0);
        let p99 = percentile(&intervals, 99.0);
        let pmax = intervals.last().copied().unwrap_or(0.0);

        let gp50 = percentile(&game_times, 50.0);
        let gp95 = percentile(&game_times, 95.0);
        let gp99 = percentile(&game_times, 99.0);
        let gpmax = game_times.last().copied().unwrap_or(0.0);

        let total_time_s = self.start.elapsed().as_secs_f64();
        let fps = if total_time_s > 0.0 {
            self.total_presentations as f64 / total_time_s
        } else {
            0.0
        };

        let pct20 = if intervals.is_empty() {
            0.0
        } else {
            self.intervals_gt_20 as f64 * 100.0 / intervals.len() as f64
        };
        let pct33 = if intervals.is_empty() {
            0.0
        } else {
            self.intervals_gt_33 as f64 * 100.0 / intervals.len() as f64
        };
        let gpct50 = if game_times.is_empty() {
            0.0
        } else {
            self.game_gt_50 as f64 * 100.0 / game_times.len() as f64
        };

        println!("============================================================");
        println!(
            "RESUMO DE TEMPO E RITMO DE APRESENTAÇÃO (após {} apresentações, {:.2}s):",
            self.total_presentations, total_time_s
        );
        println!("  FPS médio real: {:.2}", fps);
        println!(
            "  Intervalo entre apresentações: p50={:.2}ms | p95={:.2}ms | p99={:.2}ms | máx={:.2}ms",
            p50, p95, p99, pmax
        );
        println!(
            "  Intervalos > 20 ms: {} ({:.1}%) | > 33 ms: {} ({:.1}%)",
            self.intervals_gt_20, pct20, self.intervals_gt_33, pct33
        );
        println!("  Quadros do jogo (total: {}):", game_times.len());
        println!(
            "  Tempo de computação do jogo: p50={:.2}ms | p95={:.2}ms | p99={:.2}ms | máx={:.2}ms",
            gp50, gp95, gp99, gpmax
        );
        println!(
            "  Quadros do jogo > 50 ms (orçamento de 20 Hz): {} ({:.1}%)",
            self.game_gt_50, gpct50
        );
        println!("============================================================");
    }

    pub fn finish(&mut self) {
        let _ = self.writer.flush();
        self.print_summary();
    }
}
