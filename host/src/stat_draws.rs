//! Estatísticas de draws e classificação de interpolação (fase 9)
//! Classifica cada draw por quadro do jogo:
//! - interpolado (casado e interpolado)
//! - parado (casado mas parado / changes falso)
//! - sem_par (SEM PAR / novo)
//! - saltou (jumped)
//! Registra assinaturas (vertex count, textura, shader/blend, destinos) dos draws que NÃO interpolam.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use zakuro_gpu::{DrawClassification, DrawRecord};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DrawSignature {
    pub classification: &'static str,
    pub vertex_count: u32,
    pub texture0: u32,
    pub shader_fp: u64,
    pub color_op: u32,
    pub blend_func: u32,
    pub color_buf: u32,
    pub depth_buf: u32,
}

pub struct StatDraws {
    writer: BufWriter<File>,
    pub total_draws: usize,
    pub count_interpolated: usize,
    pub count_static: usize,
    pub count_unmatched: usize,
    pub count_jumped: usize,
    pub signature_counts: HashMap<DrawSignature, usize>,
    pub signature_first_frame: HashMap<DrawSignature, u64>,
    pub signature_frame_count: HashMap<DrawSignature, usize>,
}

impl StatDraws {
    pub fn new(path: &Path) -> Result<Self, String> {
        let file = File::create(path).map_err(|e| format!("não criei {}: {e}", path.display()))?;
        let mut writer = BufWriter::new(file);
        let _ = writeln!(
            writer,
            "quadro,draw,status,vcount,tex0,shader,blend_op,blend_func,color_buf,depth_buf"
        );
        Ok(Self {
            writer,
            total_draws: 0,
            count_interpolated: 0,
            count_static: 0,
            count_unmatched: 0,
            count_jumped: 0,
            signature_counts: HashMap::new(),
            signature_first_frame: HashMap::new(),
            signature_frame_count: HashMap::new(),
        })
    }

    pub fn on_game_frame(&mut self, frame: u64, records: &[DrawRecord]) {
        let mut frame_sigs = std::collections::HashSet::new();
        for (draw_idx, r) in records.iter().enumerate() {
            let (status_str, is_interp) = match r.classification {
                DrawClassification::Interpolated => ("interpolado", true),
                DrawClassification::Static => ("parado", false),
                DrawClassification::Unmatched => ("sem_par", false),
                DrawClassification::Jumped => ("saltou", false),
            };

            self.total_draws += 1;
            match r.classification {
                DrawClassification::Interpolated => self.count_interpolated += 1,
                DrawClassification::Static => self.count_static += 1,
                DrawClassification::Unmatched => self.count_unmatched += 1,
                DrawClassification::Jumped => self.count_jumped += 1,
            }

            let _ = writeln!(
                self.writer,
                "{},{},{},{},0x{:08X},0x{:016X},0x{:04X},0x{:04X},0x{:08X},0x{:08X}",
                frame,
                draw_idx,
                status_str,
                r.vertex_count,
                r.texture0,
                r.shader_fp,
                r.color_op,
                r.blend_func,
                r.color_buf,
                r.depth_buf
            );

            if !is_interp {
                let sig = DrawSignature {
                    classification: status_str,
                    vertex_count: r.vertex_count,
                    texture0: r.texture0,
                    shader_fp: r.shader_fp,
                    color_op: r.color_op,
                    blend_func: r.blend_func,
                    color_buf: r.color_buf,
                    depth_buf: r.depth_buf,
                };
                *self.signature_counts.entry(sig.clone()).or_insert(0) += 1;
                self.signature_first_frame.entry(sig.clone()).or_insert(frame);
                frame_sigs.insert(sig);
            }
        }

        for sig in frame_sigs {
            *self.signature_frame_count.entry(sig).or_insert(0) += 1;
        }
        let _ = self.writer.flush();
    }

    pub fn finish(&mut self, sem_par_twinned: u64) {
        let _ = self.writer.flush();
        println!("============================================================");
        println!("RESUMO DE CLASSIFICAÇÃO DE DRAWS (--stat-draws):");
        let total = self.total_draws.max(1);
        println!(
            "  Total draws: {} | Interpolados: {} ({:.1}%) | Parados: {} ({:.1}%) | Sem par: {} ({:.1}%) [{} apresentados nos passos 0 e 1] | Saltou: {} ({:.1}%)",
            self.total_draws,
            self.count_interpolated,
            self.count_interpolated as f64 * 100.0 / total as f64,
            self.count_static,
            self.count_static as f64 * 100.0 / total as f64,
            self.count_unmatched,
            self.count_unmatched as f64 * 100.0 / total as f64,
            sem_par_twinned,
            self.count_jumped,
            self.count_jumped as f64 * 100.0 / total as f64,
        );

        let mut sorted_sigs: Vec<_> = self.signature_counts.iter().collect();
        sorted_sigs.sort_by(|a, b| b.1.cmp(a.1));

        println!("\nTop 15 assinaturas de draws NÃO interpolados:");
        println!("| Status | Ocorrências | Quadros | Vertices | Textura0 | Shader FP | Blend (Op:Func) | ColorBuf | DepthBuf |");
        println!("|---|---:|---:|---:|---|---|---|---|---|");
        for (sig, count) in sorted_sigs.iter().take(15) {
            let frames = self.signature_frame_count.get(sig).copied().unwrap_or(0);
            println!(
                "| {} | {} | {} | {} | 0x{:08X} | 0x{:016X} | 0x{:04X}:0x{:04X} | 0x{:08X} | 0x{:08X} |",
                sig.classification,
                count,
                frames,
                sig.vertex_count,
                sig.texture0,
                sig.shader_fp,
                sig.color_op,
                sig.blend_func,
                sig.color_buf,
                sig.depth_buf
            );
        }
        println!("============================================================");
    }
}
