//! SFTP de bout en bout contre le conteneur Docker.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test sftp_docker -- --ignored --nocapture`

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use sshrust_core::sftp::part_path;
use sshrust_core::{
    Auth, CancelFlag, Error, HostKeyPolicy, Progress, Session, Sftp, Target, Zeroizing,
};

const MB: u64 = 1024 * 1024;

fn target() -> Target {
    Target {
        host: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(
            std::env::var("SSHRUST_TEST_FP")
                .ok()
                .filter(|fp| !fp.is_empty())
                .expect("SSHRUST_TEST_FP absente ou vide (voir docker/README.md)"),
        ),
    }
}

async fn connect() -> (Session, Sftp) {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let sftp = session.open_sftp().await.expect("sftp");
    (session, sftp)
}

/// Dossier temporaire supprimé (avec ses gros fichiers) à la fin du test, même en cas d'échec.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sshrust-sftp-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Fichier pseudo-aléatoire déterministe (incompressible, pour un vrai débit).
fn make_file(path: &Path, size: u64) {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut written = 0;
    let mut block = vec![0u8; 1024 * 1024];
    while written < size {
        for chunk in block.chunks_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
        }
        let n = (size - written).min(block.len() as u64) as usize;
        file.write_all(&block[..n]).unwrap();
        written += n as u64;
    }
    file.flush().unwrap();
}

/// Comparaison octet par octet, par blocs (sans tout charger en mémoire).
fn same_content(a: &Path, b: &Path) -> bool {
    let (mut fa, mut fb) = (
        std::fs::File::open(a).unwrap(),
        std::fs::File::open(b).unwrap(),
    );
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let na = fa.read(&mut ba).unwrap();
        let mut nb = 0;
        while nb < na {
            let n = fb.read(&mut bb[nb..na]).unwrap();
            if n == 0 {
                return false;
            }
            nb += n;
        }
        if na == 0 {
            return fb.read(&mut bb).unwrap() == 0;
        }
        if ba[..na] != bb[..na] {
            return false;
        }
    }
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn lists_home_directory() {
    let (session, sftp) = connect().await;
    let home = sftp.home().await.unwrap();
    assert!(home.starts_with('/'), "{home}");
    let entries = sftp.list(&home).await.unwrap();
    assert!(!entries.is_empty());
    assert!(entries.iter().all(|e| e.name != "." && e.name != ".."));
    // Dossiers d'abord.
    let first_file = entries
        .iter()
        .position(|e| !e.is_dir())
        .unwrap_or(entries.len());
    assert!(entries[first_file..].iter().all(|e| !e.is_dir()));
    let err = sftp.list("/n/existe/pas").await.unwrap_err();
    assert!(err.to_string().contains("no such file"), "{err}");
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn round_trip_100_mb_with_progress() {
    let dir = TempDir::new("roundtrip");
    let (local, back) = (dir.join("source.bin"), dir.join("retour.bin"));
    make_file(&local, 100 * MB);
    let (session, sftp) = connect().await;
    let remote = "/tmp/sshrust-100m.bin";
    let cancel = CancelFlag::default();

    let mut last = Progress { done: 0, total: 0 };
    let mut updates = 0;
    let start = Instant::now();
    let sent = sftp
        .upload(
            &local,
            remote,
            &mut |p| {
                assert!(p.done >= last.done, "progression monotone");
                last = p;
                updates += 1;
            },
            &cancel,
        )
        .await
        .unwrap();
    let up = start.elapsed();
    assert_eq!(sent, 100 * MB);
    assert_eq!(
        last,
        Progress {
            done: 100 * MB,
            total: 100 * MB
        }
    );
    assert!(updates > 10);

    let start = Instant::now();
    let received = sftp
        .download(remote, &back, &mut |_| {}, &cancel)
        .await
        .unwrap();
    let down = start.elapsed();
    assert_eq!(received, 100 * MB);
    assert!(!part_path(&back).exists(), "le .part est renommé");
    assert!(
        same_content(&local, &back),
        "contenu identique octet par octet"
    );

    println!(
        "100 Mo : envoi {:.2} s ({:.0} Mo/s), téléchargement {:.2} s ({:.0} Mo/s)",
        up.as_secs_f64(),
        100.0 / up.as_secs_f64(),
        down.as_secs_f64(),
        100.0 / down.as_secs_f64()
    );
    let _ = sftp.remove(remote).await;
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn cancelled_transfers_leave_no_partial_file() {
    let dir = TempDir::new("cancel");
    let local = dir.join("gros.bin");
    make_file(&local, 50 * MB);
    let (session, sftp) = connect().await;
    let remote = "/tmp/sshrust-annule.bin";

    // Envoi annulé après ~10 Mo : erreur `Cancelled`, rien ne reste côté serveur.
    let cancel = CancelFlag::default();
    let flag = cancel.clone();
    let err = sftp
        .upload(
            &local,
            remote,
            &mut |p| {
                if p.done >= 10 * MB {
                    flag.cancel();
                }
            },
            &cancel,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(
        !sftp.exists(remote).await.unwrap(),
        "fichier distant partiel supprimé"
    );

    // Téléchargement annulé : ni fichier final, ni `.part`.
    let complete = "/tmp/sshrust-complet.bin";
    sftp.upload(&local, complete, &mut |_| {}, &CancelFlag::default())
        .await
        .unwrap();
    let back = dir.join("retour.bin");
    let cancel = CancelFlag::default();
    let flag = cancel.clone();
    let err = sftp
        .download(
            complete,
            &back,
            &mut |p| {
                if p.done >= 10 * MB {
                    flag.cancel();
                }
            },
            &cancel,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(!back.exists() && !part_path(&back).exists());
    let _ = sftp.remove(complete).await;
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn permission_errors_are_clear() {
    let dir = TempDir::new("perm");
    let local = dir.join("petit.txt");
    std::fs::write(&local, b"bonjour").unwrap();
    let (session, sftp) = connect().await;
    let err = sftp
        .upload(
            &local,
            "/root/interdit.txt",
            &mut |_| {},
            &CancelFlag::default(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("permission denied"), "{err}");
    let err = sftp
        .download(
            "/n/existe/pas",
            &dir.join("x"),
            &mut |_| {},
            &CancelFlag::default(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no such file"), "{err}");
    assert!(!dir.join("x").exists() && !part_path(&dir.join("x")).exists());
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn folders_and_several_files_go_both_ways() {
    use sshrust_core::sftp::{plan_upload, remote_join};

    let dir = TempDir::new("lot");
    let source = dir.join("source");
    std::fs::create_dir_all(source.join("projet/src/vide")).unwrap();
    make_file(&source.join("projet/gros.bin"), 3 * MB);
    std::fs::write(source.join("projet/src/main.rs"), b"fn main() {}").unwrap();
    std::fs::write(source.join("seul.txt"), b"seul").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc", source.join("projet/lien")).unwrap();

    let (session, sftp) = connect().await;
    let remote_dir = remote_join(
        &sftp.home().await.unwrap(),
        &format!("sshrust-lot-{}", std::process::id()),
    );
    sftp.make_dir(&remote_dir).await.unwrap();
    // Un dossier qui existe déjà convient.
    sftp.make_dir(&remote_dir).await.unwrap();

    // Envoi : un dossier entier et un fichier, en un seul transfert.
    let names = vec!["projet".to_owned(), "seul.txt".to_owned()];
    let plan = plan_upload(&source, &names, &remote_dir).unwrap();
    let mut last = None;
    let sent = sftp
        .upload_plan(&plan, &mut |p| last = Some(p), &CancelFlag::default())
        .await
        .unwrap();
    assert_eq!((sent.files, sent.dirs), (3, 3));
    assert_eq!(sent.bytes, 3 * MB + 12 + 4);
    assert_eq!(sent.skipped, usize::from(cfg!(unix)), "lien ignoré");
    let last = last.expect("progression");
    assert_eq!(
        (last.done, last.total, last.count),
        (sent.bytes, sent.bytes, 3)
    );
    assert_eq!(sftp.existing(&remote_dir, &names).await.unwrap(), names);

    // Téléchargement du tout vers un autre dossier, puis comparaison.
    let back = dir.join("retour");
    std::fs::create_dir_all(&back).unwrap();
    let plan = sftp
        .plan_download(&remote_dir, &names, &back)
        .await
        .unwrap();
    let got = sftp
        .download_plan(&plan, &mut |_| {}, &CancelFlag::default())
        .await
        .unwrap();
    assert_eq!((got.files, got.bytes), (3, sent.bytes));
    assert!(back.join("projet/src/vide").is_dir(), "dossier vide recréé");
    for file in ["projet/gros.bin", "projet/src/main.rs", "seul.txt"] {
        assert!(same_content(&source.join(file), &back.join(file)), "{file}");
    }
    assert!(!back.join("projet/lien").exists());

    // Annulé avant de commencer : rien n'est transféré.
    let cancel = CancelFlag::default();
    cancel.cancel();
    let err = sftp
        .download_plan(&plan, &mut |_| {}, &cancel)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");

    // Nettoyage côté serveur.
    for file in &plan.files {
        sftp.remove(&file.remote).await.unwrap();
    }
    session.disconnect().await.unwrap();
}
