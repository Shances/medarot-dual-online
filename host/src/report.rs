//! o relatório que o binário imprime no fim (markdown)

use std::fmt::Write;

use crate::clock::{ticks_to_nanos, CPU_HZ};
use crate::emu::Emu;

pub fn render(emu: &Emu) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# medarot-host: relatório da execução\n");
    let _ = writeln!(out, "- parou: {}", emu.stop.as_deref().unwrap_or("(sem motivo registrado)"));
    let _ = writeln!(out, "- quadros GSP (VBlank a 60 Hz): {}", emu.frames);
    if let Some(live) = &emu.live {
        let shown = *live.frames_shown.lock().unwrap();
        let _ = writeln!(out, "- quadros apresentados na janela: {}", shown);
    }
    if let Some(presenter) = &emu.gpu_presenter {
        use zakuro_gpu::Presenter;
        let _ = writeln!(
            out,
            "- apresentador GPU (Vulkan): layout {:?}, filtro {:?}, passe de apresentação: {:.2} ms/quadro",
            emu.config.layout, emu.config.filter, presenter.pass_time_ms()
        );
    }
    if emu.config.interpolate {
        let _ = writeln!(
            out,
            "- interpolação 60 FPS: {} quadros interpolados de {} apresentados (pacing gap 3)",
            emu.pacing.shown_interpolated, emu.pacing.shown_total
        );
    }
    let tick = emu.next_vblank.saturating_sub(crate::clock::TICKS_PER_FRAME);
    let _ = writeln!(
        out,
        "- tempo do guest: {:.2} s (pulados no modo rápido: {:.2} s)",
        ticks_to_nanos(tick) as f64 / 1e9,
        emu.clock.skipped() as f64 / CPU_HZ as f64
    );
    let _ = writeln!(
        out,
        "- fatias de código: {}, trocas de thread: {}, GetSystemTick dentro do código: {}",
        emu.stats.slices, emu.stats.thread_switches, emu.stats.ticks_in_place
    );
    let _ = writeln!(
        out,
        "- memória: APPLICATION usada 0x{:X} de 0x{:X}, BASE usada 0x{:X}; acessos sem mapeamento: {}, escritas em só-leitura: {}",
        emu.mem.app.used(),
        emu.mem.app.size(),
        emu.mem.base.used(),
        emu.mem.faults,
        emu.mem.protected_writes
    );
    for line in emu.mem.fault_log.iter().take(8) {
        let _ = writeln!(out, "  - {line}");
    }
    let _ = writeln!(out, "- RomFS lido: {} bytes; pedidos IPC: {} ({} malformados)", emu.services.fs.bytes_read, emu.stats.ipc_total, emu.stats.ipc_parse_errors);

    let _ = writeln!(out, "\n## Threads\n");
    for (i, thread) in emu.kernel.threads.iter().enumerate() {
        let regs = thread.regs();
        let _ = writeln!(
            out,
            "- {} (id {}, prioridade 0x{:X}): {}; pc 0x{:08X} lr 0x{:08X} sp 0x{:08X}",
            thread.name,
            thread.guest_id,
            thread.priority,
            emu.kernel.describe_wait(i),
            regs[15],
            regs[14],
            regs[13]
        );
    }

    let _ = writeln!(out, "\n## SVCs\n\n| svc | nome | chamadas |\n|---|---|---:|");
    for (number, count) in &emu.stats.svcs {
        let _ = writeln!(out, "| 0x{number:02X} | {} | {count} |", crate::svc::name(*number));
    }
    if !emu.stats.svc_unimplemented.is_empty() {
        let list: Vec<String> = emu.stats.svc_unimplemented.iter().map(|(n, c)| format!("0x{n:02X}×{c}")).collect();
        let _ = writeln!(out, "\nSVCs não implementadas: {}", list.join(", "));
    }

    let _ = writeln!(out, "\n## IPC por (serviço, comando)\n\n| serviço | cmd | chamadas | 1º quadro |\n|---|---|---:|---:|");
    for ((service, command), count) in &emu.stats.ipc {
        let first = emu.stats.first_frame.get(&(service.clone(), *command)).copied().unwrap_or(0);
        let _ = writeln!(out, "| {service} | 0x{command:04X} | {count} | {first} |");
    }
    if !emu.services.unimplemented.is_empty() {
        let _ = writeln!(out, "\nNão implementados (respondidos com 0x{:08X}{}):", crate::services::NAO_IMPLEMENTADO, if emu.config.stub_success { ", ou sucesso com --stub-sucesso" } else { "" });
        for ((service, command), count) in &emu.services.unimplemented {
            let _ = writeln!(out, "- {service} 0x{command:04X} ×{count}");
        }
    }
    let gx: Vec<String> = emu.services.gsp.gx.iter().map(|(id, c)| format!("0x{id:02X}×{c}")).collect();
    {
        let g = &emu.pica.gpu;
        let _ = writeln!(out, "\nGPU: {} desenhos, {} transferências de display, {} preenchimentos, tempo da GPU {:.1?}", g.draw_calls, g.transfers, g.fills, g.busy);
        for (i, f) in g.framebuffers.iter().enumerate() {
            let _ = writeln!(out, "framebuffer {i}: esquerdo 0x{:08X} direito 0x{:08X} stride {} formato 0x{:X} ativo {}", f.address_left(), f.address_right(), f.stride, f.format, f.active);
        }
    }
    let _ = writeln!(out, "\nGX consumidos: {}; interrupções GSP postadas: {}", if gx.is_empty() { "nenhum".to_owned() } else { gx.join(", ") }, emu.services.gsp.interrupts);

    if let Some(path) = &emu.config.oracle {
        let _ = writeln!(out, "\n## Comparação com o oráculo ({})\n", path.display());
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let oracle = crate::oracle::parse_log(&text);
                let _ = writeln!(out, "{}\n", crate::oracle::summary(&emu.stats.trace, &oracle));
                out.push_str(&crate::oracle::table(&emu.stats.trace, &oracle));
            }
            Err(error) => {
                let _ = writeln!(out, "não li o oráculo: {error}");
            }
        }
    }
    out
}
