//! Mesure headless : débit d'analyse du moteur et coût d'un instantané.
//!
//! `cargo run --release -p sshrust-terminal --example throughput`

use std::time::Instant;

use sshrust_terminal::{Engine, Palette, Rgb, testdata};

fn main() {
    // Couleurs quelconques : seule la vitesse compte ici.
    let palette = Palette {
        foreground: Rgb::new(232, 236, 244),
        background: Rgb::new(7, 10, 16),
        cursor: Rgb::new(45, 212, 191),
        selection: Rgb::new(18, 51, 47),
        search_match: Rgb::new(58, 47, 18),
        search_focus: Rgb::new(251, 191, 36),
        search_focus_text: Rgb::new(7, 10, 16),
        ansi: [Rgb::new(128, 128, 128); 16],
    };
    let data = testdata::flood(64 * 1024 * 1024);
    let mb = data.len() as f64 / 1_048_576.0;

    for (cols, rows) in [(100, 30), (200, 50)] {
        let mut engine = Engine::new(cols, rows, palette);
        let start = Instant::now();
        for chunk in data.chunks(64 * 1024) {
            engine.feed(chunk);
        }
        let secs = start.elapsed().as_secs_f64();

        let n = 2000;
        let start = Instant::now();
        for _ in 0..n {
            std::hint::black_box(engine.snapshot());
        }
        let snap_ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);

        println!(
            "{cols}x{rows} : {mb:.0} Mo analysés en {secs:.2} s -> {:.1} Mo/s ; instantané {snap_ms:.3} ms",
            mb / secs
        );
    }
}
