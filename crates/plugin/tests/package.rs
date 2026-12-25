//! Paquets publiés dans une release GitHub : lecture, signatures, refus, installation,
//! version précédente et désinstallation (sans réseau).

use std::path::PathBuf;

use sshrust_plugin::package::{
    self, Downloaded, Expect, PackageError, Release, Repo, has_previous, key_id, parse_release,
};
use sshrust_plugin::test_sign::TestKey;
use sshrust_plugin::{discovery, scan};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sshrust-package-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest(version: &str, key: &TestKey) -> String {
    format!(
        "id = \"hello\"\nname = \"Hello\"\nversion = \"{version}\"\napi = \"0.1\"\n\
         permissions = [\"storage\"]\npublic_key = \"{}\"\n",
        key.public()
    )
}

fn release_json(version: &str, names: &[String]) -> String {
    let assets: Vec<String> = names
        .iter()
        .map(|n| {
            format!(
                "{{\"name\":\"{n}\",\"browser_download_url\":\"https://example.invalid/{n}\",\"size\":10}}"
            )
        })
        .collect();
    format!(
        "{{\"tag_name\":\"v{version}\",\"html_url\":\"https://github.com/me/hello/releases/v{version}\",\"assets\":[{}]}}",
        assets.join(",")
    )
}

fn standard_names(version: &str) -> Vec<String> {
    let base = format!("hello-{version}");
    vec![
        format!("{base}.toml"),
        format!("{base}.toml.minisig"),
        format!("{base}.wasm"),
        format!("{base}.wasm.minisig"),
        "README.md".into(),
    ]
}

/// Release et fichiers signés par `key`, comme le workflow de publication les produit.
fn published(version: &str, key: &TestKey, wasm: &[u8]) -> (Release, Downloaded) {
    let release = parse_release(&release_json(version, &standard_names(version))).unwrap();
    let text = manifest(version, key);
    let files = Downloaded {
        manifest_sig: key.sign(text.as_bytes(), &release.manifest.name),
        manifest: text.into_bytes(),
        module_sig: key.sign(wasm, &release.module.name),
        module: wasm.to_vec(),
    };
    (release, files)
}

fn repo() -> Repo {
    Repo::parse("me/hello").unwrap()
}

#[test]
fn repositories_are_read_like_github_names_them() {
    let r = Repo::parse(" https://github.com/hermash-git/sshrust-docker.git ").unwrap();
    assert_eq!(r.to_string(), "hermash-git/sshrust-docker");
    assert_eq!(
        r.latest_release_path(),
        "repos/hermash-git/sshrust-docker/releases/latest"
    );
    for bad in [
        "hello", "a/b/c", "../x", "me/..", "-me/x", "me/x y", "", "me/",
    ] {
        assert!(Repo::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn key_ids_match_minisign() {
    // Clé des mises à jour de SSHRUST : minisign affiche A1801DA882CBF805.
    assert_eq!(
        key_id("RWQF+MuCqB2AoepLchzZDtvgPotdVU23j16blG9DBiaMIAQRRyZCW+a+").as_deref(),
        Some("A1801DA882CBF805")
    );
    assert_eq!(key_id("not a key"), None);
}

#[test]
fn a_release_names_one_plugin_and_all_its_files() {
    let release = parse_release(&release_json("1.2.0", &standard_names("1.2.0"))).unwrap();
    assert_eq!(release.id, "hello");
    assert_eq!(release.version, "1.2.0");
    assert_eq!(release.module.name, "hello-1.2.0.wasm");
    assert_eq!(release.module_sig.name, "hello-1.2.0.wasm.minisig");

    let mut missing = standard_names("1.2.0");
    missing.retain(|n| !n.ends_with(".wasm.minisig"));
    assert_eq!(
        parse_release(&release_json("1.2.0", &missing)),
        Err(PackageError::Missing("hello-1.2.0.wasm.minisig".into()))
    );
    // Fichiers d'une autre version : rien pour celle du tag.
    assert_eq!(
        parse_release(&release_json("1.3.0", &standard_names("1.2.0"))),
        Err(PackageError::NoPackage("1.3.0".into()))
    );
    assert!(matches!(
        parse_release(&release_json("next", &[])),
        Err(PackageError::Tag(_))
    ));
}

#[test]
fn a_well_signed_package_is_verified() {
    let key = TestKey::new(7);
    let (release, files) = published("1.0.0", &key, b"\0asm-one");
    let verified = package::verify(&repo(), &release, files, Expect::default()).unwrap();
    assert_eq!(verified.manifest.id, "hello");
    assert_eq!(verified.key, key.public());
    assert_eq!(verified.sha256, discovery::sha256_hex(b"\0asm-one"));
}

#[test]
fn forged_renamed_replayed_or_rekeyed_packages_are_refused() {
    let key = TestKey::new(7);
    let other = TestKey::new(9);

    // Module modifié après la signature.
    let (release, mut files) = published("1.0.0", &key, b"\0asm-one");
    files.module.push(0);
    assert_eq!(
        package::verify(&repo(), &release, files, Expect::default()),
        Err(PackageError::BadSignature("hello-1.0.0.wasm".into()))
    );

    // Signature d'un autre fichier (ancienne version renommée).
    let (release, mut files) = published("1.1.0", &key, b"\0asm-old");
    files.module_sig = key.sign(&files.module, "hello-1.0.0.wasm");
    assert_eq!(
        package::verify(&repo(), &release, files, Expect::default()),
        Err(PackageError::OtherFile("hello-1.1.0.wasm".into()))
    );

    // Signé par quelqu'un d'autre que la clé annoncée.
    let (release, mut files) = published("1.0.0", &key, b"\0asm-one");
    files.manifest_sig = other.sign(&files.manifest, &release.manifest.name);
    assert_eq!(
        package::verify(&repo(), &release, files, Expect::default()),
        Err(PackageError::BadSignature("hello-1.0.0.toml".into()))
    );

    // Mise à jour publiée avec une autre clé que celle retenue : refusée, même bien signée.
    let (release, files) = published("1.1.0", &other, b"\0asm-two");
    let pinned = key.public();
    assert!(matches!(
        package::verify(
            &repo(),
            &release,
            files,
            Expect {
                pinned_key: Some(&pinned),
                installed_version: Some("1.0.0"),
                ..Expect::default()
            }
        ),
        Err(PackageError::KeyChanged { .. })
    ));

    // Version déjà installée ou plus ancienne.
    let (release, files) = published("1.0.0", &key, b"\0asm-one");
    assert!(matches!(
        package::verify(
            &repo(),
            &release,
            files,
            Expect {
                pinned_key: Some(&pinned),
                installed_version: Some("1.0.0"),
                ..Expect::default()
            }
        ),
        Err(PackageError::NotNewer { .. })
    ));

    // Manifeste d'une autre version que la release.
    let (release, mut files) = published("1.1.0", &key, b"\0asm-two");
    let text = manifest("1.0.0", &key);
    files.manifest_sig = key.sign(text.as_bytes(), &release.manifest.name);
    files.manifest = text.into_bytes();
    assert!(matches!(
        package::verify(&repo(), &release, files, Expect::default()),
        Err(PackageError::VersionMismatch { .. })
    ));

    // Pas de clé dans le manifeste.
    let (release, mut files) = published("1.0.0", &key, b"\0asm-one");
    let text = "id = \"hello\"\nname = \"Hello\"\nversion = \"1.0.0\"\napi = \"0.1\"\n";
    files.manifest_sig = key.sign(text.as_bytes(), &release.manifest.name);
    files.manifest = text.as_bytes().to_vec();
    assert_eq!(
        package::verify(&repo(), &release, files, Expect::default()),
        Err(PackageError::NoKey)
    );
}

#[test]
fn install_keeps_the_previous_version_and_rolls_back() {
    let plugins = temp_dir("install");
    let key = TestKey::new(7);
    let (release, files) = published("1.0.0", &key, b"\0asm-one");
    let one = package::verify(&repo(), &release, files, Expect::default()).unwrap();
    let dir = package::install(&plugins, &one).unwrap();
    assert!(!has_previous(&dir));
    let found = scan(&plugins);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].as_ref().unwrap().sha256, one.sha256);

    let (release, files) = published("1.1.0", &key, b"\0asm-two");
    let pinned = key.public();
    let two = package::verify(
        &repo(),
        &release,
        files,
        Expect {
            pinned_key: Some(&pinned),
            installed_version: Some("1.0.0"),
            ..Expect::default()
        },
    )
    .unwrap();
    package::install(&plugins, &two).unwrap();
    assert!(has_previous(&dir));
    let found = scan(&plugins);
    // Pas de dossier de travail visible, pas de « previous » pris pour un plugin.
    assert_eq!(found.len(), 1);
    let found = found[0].clone().unwrap();
    assert_eq!(found.manifest.version, "1.1.0");
    assert_eq!(found.sha256, two.sha256);

    package::rollback(&plugins, "hello").unwrap();
    let back = scan(&plugins)[0].clone().unwrap();
    assert_eq!(back.manifest.version, "1.0.0");
    assert_eq!(back.sha256, one.sha256);
    // La version quittée devient la précédente : on peut y retourner.
    package::rollback(&plugins, "hello").unwrap();
    assert_eq!(scan(&plugins)[0].clone().unwrap().manifest.version, "1.1.0");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join(discovery::MODULE_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    package::uninstall(&plugins, "hello").unwrap();
    assert!(scan(&plugins).is_empty());
    assert!(package::uninstall(&plugins, "../etc").is_err());
}

const LIST: &str = "serial = 3\n\n[[plugin]]\nid = \"hello\"\nrepo = \"SSHRUST/hello\"\n\n\
                    [[revoked]]\nid = \"hello\"\nversion = \"1.0.1\"\n";

#[test]
fn the_official_list_is_signed_named_and_never_goes_back() {
    use sshrust_plugin::official::{Listing, OFFICIAL_FILE, OfficialError, OfficialList};
    let plugins = TestKey::new(9);
    let other = TestKey::new(10);
    let list = OfficialList::verify(
        LIST,
        &plugins.sign(LIST.as_bytes(), OFFICIAL_FILE),
        &plugins.public(),
    )
    .unwrap();
    assert_eq!(list.serial, 3);

    // Dépôt listé (casse ignorée, comme GitHub), identifiant réservé, communautaire.
    assert_eq!(
        list.listing("hello", &Repo::parse("sshrust/Hello").unwrap()),
        Listing::Official
    );
    assert_eq!(list.listing("hello", &repo()), Listing::Reserved);
    assert_eq!(list.listing("other", &repo()), Listing::Community);
    assert!(list.is_revoked("hello", "1.0.1"));
    assert!(!list.is_revoked("hello", "1.0.2"));

    // Autre clé, autre fichier signé, texte modifié : refusés.
    let key = plugins.public();
    assert!(OfficialList::verify(LIST, &other.sign(LIST.as_bytes(), OFFICIAL_FILE), &key).is_err());
    assert!(
        OfficialList::verify(LIST, &plugins.sign(LIST.as_bytes(), "hello.toml"), &key).is_err()
    );
    let changed = LIST.replace("serial = 3", "serial = 4");
    assert!(
        OfficialList::verify(
            &changed,
            &plugins.sign(LIST.as_bytes(), OFFICIAL_FILE),
            &key
        )
        .is_err()
    );

    // Une liste plus ancienne que celle retenue est refusée ; la même est acceptée.
    let old_text = LIST.replace("serial = 3", "serial = 2");
    let old = OfficialList::verify(
        &old_text,
        &plugins.sign(old_text.as_bytes(), OFFICIAL_FILE),
        &key,
    )
    .unwrap();
    assert_eq!(
        old.not_older_than(Some(&list)),
        Err(OfficialError::Older { known: 3, found: 2 })
    );
    assert!(list.not_older_than(Some(&list)).is_ok());
    assert!(old.not_older_than(None).is_ok());

    // Entrée invalide.
    let bad = LIST.replace("SSHRUST/hello", "pas un dépôt");
    assert!(matches!(
        OfficialList::verify(&bad, &plugins.sign(bad.as_bytes(), OFFICIAL_FILE), &key),
        Err(OfficialError::Entry(_))
    ));
}

#[test]
fn an_official_release_must_be_signed_by_the_plugins_key() {
    let plugins = TestKey::new(9);
    let author = TestKey::new(11);
    let wasm = b"\0asm\x01\0\0\0".to_vec();
    let official = Expect {
        official_key: Some(&plugins.public()),
        ..Expect::default()
    };
    // Signée par la clé « plugins » : officielle, et la clé retenue est celle-là.
    let (release, files) = published("1.0.0", &plugins, &wasm);
    let verified = package::verify(&repo(), &release, files, official).unwrap();
    assert!(verified.official);
    assert_eq!(verified.key, plugins.public());
    // Signée par l'auteur (même avec sa clé dans le manifeste) : refusée.
    let (release, files) = published("1.0.0", &author, &wasm);
    assert!(matches!(
        package::verify(&repo(), &release, files, official),
        Err(PackageError::BadSignature(_))
    ));
    // Hors liste, la même release signée par l'auteur reste communautaire.
    let (release, files) = published("1.0.0", &author, &wasm);
    assert!(
        !package::verify(&repo(), &release, files, Expect::default())
            .unwrap()
            .official
    );
}

#[test]
fn the_catalog_is_signed_apart_and_drops_bad_entries() {
    use sshrust_plugin::official::{CATALOG_FILE, Catalog, OFFICIAL_FILE, OfficialList};
    let plugins = TestKey::new(9);
    let key = plugins.public();
    let text = r#"
[[plugin]]
id = "docker"
name = { fr = "Docker", en = "Docker" }
description = { fr = "Conteneurs par SSH", en = "Containers over SSH" }
future = "ignoré"

[[plugin]]
id = "tailscale"
name = { fr = "Tailscale" }
description = { fr = "Machines du tailnet", de = "ignoré" }

[[plugin]]
id = "piege"
name = { fr = "Faux\u001b[31m" }
description = { fr = "x" }
"#;
    let catalog =
        Catalog::verify(text, &plugins.sign(text.as_bytes(), CATALOG_FILE), &key).unwrap();
    let ids: Vec<_> = catalog.plugins.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["docker", "tailscale"]);
    let docker = catalog.entry("docker").unwrap();
    assert_eq!(docker.description.get("en"), "Containers over SSH");
    assert_eq!(docker.description.get("fr"), "Conteneurs par SSH");
    // Anglais absent : le français sert.
    assert_eq!(
        catalog.entry("tailscale").unwrap().name.get("en"),
        "Tailscale"
    );

    // Signature d'un autre fichier, d'une autre clé, texte modifié : refusés.
    assert!(Catalog::verify(text, &plugins.sign(text.as_bytes(), OFFICIAL_FILE), &key).is_err());
    assert!(
        Catalog::verify(
            text,
            &TestKey::new(10).sign(text.as_bytes(), CATALOG_FILE),
            &key
        )
        .is_err()
    );
    let changed = text.replace("Docker", "Dockr");
    assert!(Catalog::verify(&changed, &plugins.sign(text.as_bytes(), CATALOG_FILE), &key).is_err());

    // Une liste avec un champ inconnu au premier niveau reste lue (versions futures).
    let list = "serial = 3\nnote = \"futur\"\n[[plugin]]\nid = \"docker\"\nrepo = \"hermash-git/sshrust-docker\"\n";
    let read =
        OfficialList::verify(list, &plugins.sign(list.as_bytes(), OFFICIAL_FILE), &key).unwrap();
    assert_eq!(read.serial, 3);
}
