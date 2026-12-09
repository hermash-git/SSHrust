//! Clés d'hôtes connues (format OpenSSH `known_hosts`).
//!
//! SSHRUST écrit dans SON fichier ; d'autres fichiers (typiquement `~/.ssh/known_hosts`) sont
//! consultés en LECTURE SEULE. Règles, plus strictes que la simple recherche de russh :
//! - une clé enregistrée du même type mais différente, dans N'IMPORTE QUEL fichier, donne
//!   [`HostKeyStatus::Changed`] (connexion bloquée), même si un autre fichier la connaît ;
//! - seule exception : une clé approuvée dans le fichier de SSHRUST fait foi pour l'hôte (elle
//!   y a été écrite par une décision explicite de l'utilisateur, par exemple un remplacement
//!   après avoir retapé le nom de l'hôte) ; les fichiers en lecture seule ne sont alors pas lus ;
//! - une clé inconnue alors que l'hôte est connu avec d'autres types de clé est signalée
//!   (`other_types`), comme le fait OpenSSH.

use std::path::{Path, PathBuf};

use russh::keys::{HashAlg, PublicKey};

use crate::{Error, Result};

/// Résultat de la vérification d'une clé d'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// Clé déjà approuvée.
    Known,
    /// Clé jamais vue : demander confirmation. `other_types` : l'hôte est connu avec des clés
    /// d'autres types (avertissement renforcé).
    Unknown { other_types: bool },
    /// Une AUTRE clé du même type (`recorded`) est enregistrée dans `file` : connexion
    /// bloquée.
    Changed { file: PathBuf, recorded: PublicKey },
}

/// Ensemble des fichiers `known_hosts` consultés.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KnownHosts {
    own: PathBuf,
    read_only: Vec<PathBuf>,
}

impl KnownHosts {
    /// `own` : fichier de SSHRUST (lu et complété) ; `read_only` : fichiers seulement lus.
    pub fn new(own: impl Into<PathBuf>, read_only: Vec<PathBuf>) -> Self {
        Self {
            own: own.into(),
            read_only,
        }
    }

    pub fn own_file(&self) -> &Path {
        &self.own
    }

    fn files(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.own).chain(&self.read_only)
    }

    /// Vérifie la clé présentée par `host:port`. Un fichier absent est ignoré ; une entrée
    /// illisible pour cet hôte est une erreur (on refuse plutôt que de deviner).
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<HostKeyStatus> {
        let mut known = false;
        let mut other_types = false;
        for file in self.files() {
            let entries = russh::keys::known_hosts::known_host_keys_path(host, port, file)
                .map_err(|source| Error::KnownHosts {
                    path: file.clone(),
                    source,
                })?;
            for (_, recorded) in entries {
                if recorded.algorithm() != key.algorithm() {
                    other_types = true;
                } else if recorded.key_data() == key.key_data() {
                    known = true;
                } else {
                    return Ok(HostKeyStatus::Changed {
                        file: file.clone(),
                        recorded,
                    });
                }
            }
            // Le fichier de SSHRUST est lu en premier : une clé qu'il approuve fait foi.
            if known && file == &self.own {
                return Ok(HostKeyStatus::Known);
            }
        }
        Ok(if known {
            HostKeyStatus::Known
        } else {
            HostKeyStatus::Unknown { other_types }
        })
    }

    /// Ajoute la clé au fichier de SSHRUST (jamais aux fichiers en lecture seule).
    pub fn learn(&self, host: &str, port: u16, key: &PublicKey) -> Result<()> {
        russh::keys::known_hosts::learn_known_hosts_path(host, port, key, &self.own).map_err(
            |source| Error::KnownHosts {
                path: self.own.clone(),
                source,
            },
        )
    }
}

impl KnownHosts {
    /// Remplace la clé enregistrée pour `host:port` dans le fichier de SSHRUST (action
    /// volontaire après une clé modifiée) : retire les entrées de cet hôte, garde une copie
    /// `<fichier>.old` comme `ssh-keygen -R`, puis enregistre `key`.
    ///
    /// Ne touche JAMAIS aux fichiers en lecture seule : si l'ancienne clé s'y trouve, elle y
    /// reste, mais la clé de SSHRUST fait désormais foi pour cet hôte. Seules les entrées en clair sont retirées (SSHRUST
    /// n'écrit pas de noms hachés).
    pub fn replace(&self, host: &str, port: u16, key: &PublicKey) -> Result<()> {
        let io = |source| Error::KnownHosts {
            path: self.own.clone(),
            source: russh::keys::Error::IO(source),
        };
        match std::fs::read_to_string(&self.own) {
            Ok(text) => {
                let entry = host_entry(host, port);
                let kept: String = text
                    .lines()
                    .filter(|line| {
                        let hosts = line.split_whitespace().next().unwrap_or("");
                        line.starts_with('#') || !hosts.split(',').any(|h| h == entry)
                    })
                    .map(|line| format!("{line}\n"))
                    .collect();
                std::fs::write(self.own.with_extension("old"), &text).map_err(io)?;
                let tmp = self.own.with_extension("tmp");
                std::fs::write(&tmp, kept).map_err(io)?;
                std::fs::rename(&tmp, &self.own).map_err(io)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
        self.learn(host, port, key)
    }
}

/// Nom d'hôte tel qu'écrit dans `known_hosts` : `hôte` (port 22) ou `[hôte]:port`.
fn host_entry(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

/// Empreinte SHA256 au format de `ssh-keygen -lf` (`SHA256:…`).
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Type de clé lisible (`ssh-ed25519`, `ecdsa-sha2-nistp256`…).
pub fn key_type(key: &PublicKey) -> String {
    key.algorithm().as_str().to_owned()
}

/// Commande OpenSSH standard pour retirer les clés enregistrées d'un hôte d'un fichier
/// (fonctionne aussi avec les noms d'hôtes hachés).
pub fn removal_command(host: &str, port: u16, file: &Path) -> String {
    let entry = host_entry(host, port);
    format!("ssh-keygen -R \"{entry}\" -f \"{}\"", file.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::tests::temp_dir;

    const ED: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIPkAnffpA+KhYd6Qd0ONW1c6iXpSnnjRK+KzSXf6szJW";
    const ED_OTHER: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const ECDSA: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBDx+u8J4VL6uy0mA9UIiluZUlg3J9FoSqD00NYejTogFEBzWAOumsjwseg8KWD7PxcbC1EVO6AIr66HqG3FlyJw=";
    /// `example.org` haché par `ssh-keygen -H`, clé `ED`.
    const HASHED: &str = "|1|WRJ2ni9SlPP1G6+FaYqZE8pt6M0=|Yw/yxe9GKDGGqPNFAuGsy8jIoe8= ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPkAnffpA+KhYd6Qd0ONW1c6iXpSnnjRK+KzSXf6szJW";

    fn key(b64: &str) -> PublicKey {
        russh::keys::parse_public_key_base64(b64).unwrap()
    }

    /// Dossier avec le fichier de SSHRUST (`own`) et un fichier « OpenSSH » en lecture seule.
    fn setup(own: &str, openssh: &str) -> (KnownHosts, PathBuf, PathBuf) {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let own_path = dir.join("known_hosts");
        let openssh_path = dir.join("openssh_known_hosts");
        if !own.is_empty() {
            std::fs::write(&own_path, own).unwrap();
        }
        std::fs::write(&openssh_path, openssh).unwrap();
        let kh = KnownHosts::new(&own_path, vec![openssh_path.clone()]);
        (kh, own_path, openssh_path)
    }

    #[test]
    fn known_unknown_and_other_types() {
        let lines =
            format!("[127.0.0.1]:2222 ssh-ed25519 {ED}\nexample.com ecdsa-sha2-nistp256 {ECDSA}\n");
        let (kh, _, _) = setup("", &lines);
        assert_eq!(
            kh.check("127.0.0.1", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        // Même hôte, autre port : inconnu.
        assert_eq!(
            kh.check("127.0.0.1", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown { other_types: false }
        );
        // Hôte connu avec une clé ECDSA seulement : une clé Ed25519 est inconnue, avec alerte.
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown { other_types: true }
        );
    }

    #[test]
    fn changed_key_is_detected_in_read_only_file() {
        let (kh, _, openssh) = setup("", &format!("[10.0.0.1]:2222 ssh-ed25519 {ED_OTHER}\n"));
        assert_eq!(
            kh.check("10.0.0.1", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Changed {
                file: openssh,
                recorded: key(ED_OTHER)
            }
        );
    }

    #[test]
    fn own_approval_wins_over_read_only_files() {
        // Approuvée dans SSHRUST (décision explicite), OpenSSH garde une autre clé : SSHRUST
        // fait foi pour cet hôte.
        let (kh, own, _) = setup(
            &format!("srv ssh-ed25519 {ED}\n"),
            &format!("srv ssh-ed25519 {ED_OTHER}\n"),
        );
        assert_eq!(kh.check("srv", 22, &key(ED)).unwrap(), HostKeyStatus::Known);
        // La clé d'OpenSSH, elle, est refusée : celle de SSHRUST est différente.
        assert_eq!(
            kh.check("srv", 22, &key(ED_OTHER)).unwrap(),
            HostKeyStatus::Changed {
                file: own,
                recorded: key(ED)
            }
        );
    }

    #[test]
    fn known_in_read_only_does_not_hide_a_change_elsewhere() {
        // Connue d'un fichier en lecture seule mais pas de SSHRUST : un autre fichier en
        // lecture seule qui connaît une autre clé bloque toujours.
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, format!("srv ssh-ed25519 {ED}\n")).unwrap();
        std::fs::write(&b, format!("srv ssh-ed25519 {ED_OTHER}\n")).unwrap();
        let kh = KnownHosts::new(dir.join("own"), vec![a, b.clone()]);
        assert!(matches!(
            kh.check("srv", 22, &key(ED)).unwrap(),
            HostKeyStatus::Changed { file, .. } if file == b
        ));
    }

    #[test]
    fn hashed_host_names_are_matched() {
        let (kh, _, _) = setup("", &format!("{HASHED}\n"));
        assert_eq!(
            kh.check("example.org", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        assert!(matches!(
            kh.check("example.org", 22, &key(ED_OTHER)).unwrap(),
            HostKeyStatus::Changed { .. }
        ));
    }

    #[test]
    fn learn_writes_only_own_file() {
        let (kh, own, openssh) = setup("", "# vide\n");
        kh.learn("127.0.0.1", 2222, &key(ED)).unwrap();
        kh.learn("srv", 22, &key(ECDSA)).unwrap();
        assert_eq!(
            kh.check("127.0.0.1", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        let text = std::fs::read_to_string(own).unwrap();
        assert!(
            text.contains(&format!("[127.0.0.1]:2222 ssh-ed25519 {ED}")),
            "{text}"
        );
        assert!(text.contains("srv ecdsa-sha2-nistp256 "), "{text}");
        assert_eq!(std::fs::read_to_string(openssh).unwrap(), "# vide\n");
    }

    #[test]
    fn missing_files_mean_unknown_and_bad_entries_fail_closed() {
        let kh = KnownHosts::new(temp_dir().join("absent"), vec![temp_dir().join("absent2")]);
        assert_eq!(
            kh.check("srv", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown { other_types: false }
        );
        let (kh, _, _) = setup("", "srv ssh-ed25519 PAS_DU_BASE64!\n");
        assert!(matches!(
            kh.check("srv", 22, &key(ED)),
            Err(Error::KnownHosts { .. })
        ));
    }

    #[test]
    fn replace_swaps_key_in_own_file_only() {
        let own_lines = format!(
            "# commentaire\n[10.0.0.1]:2222 ssh-ed25519 {ED_OTHER}\nautre ssh-ed25519 {ED_OTHER}\n\
             [10.0.0.1]:22 ssh-ed25519 {ED_OTHER}\n"
        );
        let (kh, own, _) = setup(&own_lines, "");
        assert!(matches!(
            kh.check("10.0.0.1", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Changed { .. }
        ));
        kh.replace("10.0.0.1", 2222, &key(ED)).unwrap();
        assert_eq!(
            kh.check("10.0.0.1", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        let text = std::fs::read_to_string(&own).unwrap();
        // Les autres hôtes (et le même hôte sur un autre port) sont conservés.
        assert!(text.contains("# commentaire"), "{text}");
        assert!(
            text.contains(&format!("autre ssh-ed25519 {ED_OTHER}")),
            "{text}"
        );
        assert!(
            text.contains(&format!("[10.0.0.1]:22 ssh-ed25519 {ED_OTHER}")),
            "{text}"
        );
        assert!(
            !text.contains(&format!("[10.0.0.1]:2222 ssh-ed25519 {ED_OTHER}")),
            "{text}"
        );
        // Copie de sauvegarde de l'ancien fichier.
        let backup = std::fs::read_to_string(own.with_extension("old")).unwrap();
        assert_eq!(backup, own_lines);
    }

    #[test]
    fn replace_never_touches_read_only_files() {
        let openssh_lines = format!("srv ssh-ed25519 {ED_OTHER}\n");
        let (kh, _, openssh) = setup("", &openssh_lines);
        kh.replace("srv", 22, &key(ED)).unwrap();
        assert_eq!(std::fs::read_to_string(&openssh).unwrap(), openssh_lines);
        // L'ancienne clé reste chez OpenSSH, mais la clé remplacée dans SSHRUST fait foi.
        assert_eq!(kh.check("srv", 22, &key(ED)).unwrap(), HostKeyStatus::Known);
    }

    #[test]
    fn helpers() {
        assert_eq!(key_type(&key(ED)), "ssh-ed25519");
        assert!(fingerprint(&key(ED)).starts_with("SHA256:"));
        assert_eq!(
            removal_command("10.0.0.1", 2222, Path::new("/h/.ssh/known_hosts")),
            "ssh-keygen -R \"[10.0.0.1]:2222\" -f \"/h/.ssh/known_hosts\""
        );
        assert_eq!(
            removal_command("srv", 22, Path::new("/k")),
            "ssh-keygen -R \"srv\" -f \"/k\""
        );
    }
}
