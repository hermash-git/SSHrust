//! Signataire minisign de TEST (option `test-signing`) : clés jetables et signatures au format
//! de `minisign -S` (Ed25519 sur BLAKE2b-512, commentaire de confiance signé). Jamais compilé
//! dans l'application publiée.

use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signer, SigningKey};

/// Clé de test.
pub struct TestKey {
    signing: SigningKey,
    id: [u8; 8],
}

fn encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl TestKey {
    /// Clé déterministe tirée de `seed` (deux graines différentes = deux clés différentes).
    pub fn new(seed: u8) -> Self {
        let signing = SigningKey::from_bytes(&[seed; 32]);
        Self {
            signing,
            id: [seed, 1, 2, 3, 4, 5, 6, 7],
        }
    }

    /// Clé publique en base64 (comme la 2e ligne d'un `.pub` de minisign).
    pub fn public(&self) -> String {
        let mut bin = b"Ed".to_vec();
        bin.extend_from_slice(&self.id);
        bin.extend_from_slice(self.signing.verifying_key().as_bytes());
        encode(&bin)
    }

    /// Signature `.minisig` de `bytes` avec ce commentaire de confiance.
    pub fn sign_with_comment(&self, bytes: &[u8], trusted: &str) -> String {
        let hash = Blake2b512::digest(bytes);
        let signature = self.signing.sign(&hash).to_bytes();
        let mut bin = b"ED".to_vec();
        bin.extend_from_slice(&self.id);
        bin.extend_from_slice(&signature);
        let mut global = signature.to_vec();
        global.extend_from_slice(trusted.as_bytes());
        let global = self.signing.sign(&global).to_bytes();
        format!(
            "untrusted comment: signature from a test key\n{}\ntrusted comment: {trusted}\n{}\n",
            encode(&bin),
            encode(&global)
        )
    }

    /// Signature qui nomme `file` (comme le fait le workflow de publication).
    pub fn sign(&self, bytes: &[u8], file: &str) -> String {
        self.sign_with_comment(bytes, &format!("timestamp:0 file:{file}"))
    }
}
