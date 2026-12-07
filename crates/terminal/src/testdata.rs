//! Données synthétiques pour les mesures de performance (aucun usage en production).

/// Produit environ `len` octets de sortie « réaliste » : mots, couleurs ANSI 16/256/RVB,
/// gras, soulignement, lignes de longueurs variables. Déterministe (pas d'aléa système).
pub fn flood(len: usize) -> Vec<u8> {
    const WORDS: [&str; 12] = [
        "drwxr-xr-x",
        "root",
        "4096",
        "Dec",
        "src",
        "target",
        "Cargo.toml",
        "README.md",
        "-rw-r--r--",
        "terminal",
        "06:12",
        "lib.rs",
    ];
    let mut state: u32 = 0x2545_F491;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    let mut out = Vec::with_capacity(len + 256);
    let mut col = 0;
    while out.len() < len {
        let r = next();
        match r % 7 {
            0 => out.extend_from_slice(format!("\x1b[{}m", 31 + r % 7).as_bytes()),
            1 => out.extend_from_slice(format!("\x1b[1;38;5;{}m", r % 256).as_bytes()),
            2 => out.extend_from_slice(
                format!(
                    "\x1b[38;2;{};{};{}m",
                    r % 256,
                    (r >> 8) % 256,
                    (r >> 16) % 256
                )
                .as_bytes(),
            ),
            3 => out.extend_from_slice(b"\x1b[4m"),
            _ => out.extend_from_slice(b"\x1b[0m"),
        }
        let word = WORDS[(r >> 3) as usize % WORDS.len()];
        out.extend_from_slice(word.as_bytes());
        out.push(b' ');
        col += word.len() + 1;
        if col > 60 + (r % 60) as usize {
            out.extend_from_slice(b"\x1b[0m\r\n");
            col = 0;
        }
    }
    out
}
