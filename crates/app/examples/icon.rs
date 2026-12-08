//! Génère l'icône de SSHRUST (PNG, plusieurs tailles) : carré arrondi sombre, invite `>_`
//! sarcelle, dessinée par fonctions de distance avec anticrénelage.
//!
//! `cargo run -p sshrust-app --example icon` → `crates/app/assets/icons/`

use std::path::Path;

/// Couleurs de la palette sombre (`theme.rs`) : fond, bordure, sarcelle.
const BACKGROUND: [f32; 3] = [0x0B as f32, 0x0F as f32, 0x17 as f32];
const SURFACE: [f32; 3] = [0x1A as f32, 0x23 as f32, 0x36 as f32];
const PRIMARY: [f32; 3] = [0x2D as f32, 0xD4 as f32, 0xBF as f32];

/// Distance signée à un carré arrondi centré en (0,5 ; 0,5).
fn rounded_square(x: f32, y: f32, half: f32, radius: f32) -> f32 {
    let (dx, dy) = (
        (x - 0.5).abs() - half + radius,
        (y - 0.5).abs() - half + radius,
    );
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

/// Distance à un segment épais (« capsule »).
fn capsule(x: f32, y: f32, a: (f32, f32), b: (f32, f32), width: f32) -> f32 {
    let (px, py) = (x - a.0, y - a.1);
    let (bx, by) = (b.0 - a.0, b.1 - a.1);
    let t = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
    ((px - bx * t).powi(2) + (py - by * t).powi(2)).sqrt() - width / 2.0
}

/// Couverture anticrénelée d'une forme (distance négative à l'intérieur).
fn coverage(distance: f32, pixel: f32) -> f32 {
    (0.5 - distance / pixel).clamp(0.0, 1.0)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn render(size: u32) -> Vec<u8> {
    let pixel = 1.0 / size as f32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for j in 0..size {
        for i in 0..size {
            let (x, y) = ((i as f32 + 0.5) * pixel, (j as f32 + 0.5) * pixel);
            let shape = coverage(rounded_square(x, y, 0.46, 0.2), pixel);
            let inner = coverage(rounded_square(x, y, 0.44, 0.18), pixel);
            // Bordure fine (surface) puis fond, puis l'invite `>_`.
            let mut color = mix(SURFACE, BACKGROUND, inner);
            let stroke = 0.085;
            let chevron = capsule(x, y, (0.27, 0.32), (0.45, 0.5), stroke).min(capsule(
                x,
                y,
                (0.45, 0.5),
                (0.27, 0.68),
                stroke,
            ));
            let underscore = capsule(x, y, (0.53, 0.68), (0.73, 0.68), stroke);
            color = mix(
                color,
                PRIMARY,
                coverage(chevron.min(underscore), pixel) * inner,
            );
            rgba.extend(color.map(|c| c.round() as u8));
            rgba.push((shape * 255.0).round() as u8);
        }
    }
    rgba
}

fn write_png(path: &Path, size: u32, rgba: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("création du PNG"));
    let mut encoder = png::Encoder::new(file, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("en-tête PNG");
    writer.write_image_data(rgba).expect("données PNG");
}

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
    std::fs::create_dir_all(&dir).expect("dossier des icônes");
    for size in [32, 64, 128, 256, 512] {
        let path = dir.join(format!("{size}x{size}.png"));
        write_png(&path, size, &render(size));
        println!("{}", path.display());
    }
}
