//! Updates from a make-believe release, signed with throwaway keys. Nothing
//! goes online.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use p256::ecdsa::signature::Signer;
use p256::ecdsa::SigningKey;
use p256::pkcs8::{EncodePublicKey, LineEnding};

use super::*;

const NOW: &str = "0.3.0";
const NEW: &str = "99.0.0";

fn signer(seed: u8) -> SigningKey {
    SigningKey::from_slice(&[seed; 32]).unwrap()
}

fn public(key: &SigningKey) -> String {
    key.verifying_key()
        .to_public_key_pem(LineEnding::LF)
        .unwrap()
}

type Files = HashMap<&'static str, Vec<u8>>;

fn release(key: &SigningKey, app: &str, version: &str, package: &[u8]) -> Files {
    let sum: String = Sha256::digest(package)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let manifest = format!(r#"{{"app":"{app}","version":"{version}","sha256":"{sum}"}}"#);
    let signature: DerSignature = key.sign(manifest.as_bytes());
    HashMap::from([
        ("/update.json", manifest.into_bytes()),
        ("/update.json.sig", signature.as_bytes().to_vec()),
        ("/Rigkeeper.app.tar.gz", package.to_vec()),
    ])
}

/// Serve files on this computer until the tests end.
fn serve(files: Files) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let first = lines.next().unwrap().unwrap();
            while !lines.next().unwrap().unwrap().is_empty() {}
            let file = files.get(first.split(' ').nth(1).unwrap());
            let status = if file.is_some() {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let body = file.map_or(&b""[..], |f| f);
            let length = body.len();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(body));
        }
    });
    base
}

#[test]
fn a_properly_signed_update_is_accepted_and_progress_reaches_the_end() {
    let package = vec![7; 300_000];
    let base = serve(release(&signer(1), "Rigkeeper", NEW, &package));
    let mut heard = Vec::new();
    let got = fetch(&base, &public(&signer(1)), NOW, NEW, |p| heard.push(p)).unwrap();
    assert!(got == package);
    assert_eq!(heard.last(), Some(&100));
    assert!(heard.is_sorted());
}

/// Releases are signed by openssl, so its signatures have to be understood.
#[test]
fn a_signature_made_by_openssl_is_accepted() {
    let base = serve(HashMap::from([
        (
            "/update.json",
            include_bytes!("openssl/update.json").to_vec(),
        ),
        (
            "/update.json.sig",
            include_bytes!("openssl/update.json.sig").to_vec(),
        ),
        ("/Rigkeeper.app.tar.gz", b"new app".to_vec()),
    ]));
    let key = include_str!("openssl/key.pem");
    assert_eq!(fetch(&base, key, NOW, NEW, |_| {}).unwrap(), b"new app");
}

#[test]
fn anything_else_is_refused() {
    let ours = signer(1);
    let good = || release(&ours, "Rigkeeper", NEW, b"new app");
    let with = |name, data: &[u8]| {
        let mut files = good();
        files.insert(name, data.to_vec());
        files
    };
    let without = |name| {
        let mut files = good();
        files.remove(name);
        files
    };
    let relabelled = String::from_utf8(good()["/update.json"].clone())
        .unwrap()
        .replace(NEW, "99.0.1");
    for (what, files, version, expected) in [
        (
            "package changed",
            with("/Rigkeeper.app.tar.gz", b"bad app"),
            NEW,
            "was changed",
        ),
        (
            "package cut short",
            with("/Rigkeeper.app.tar.gz", b"new"),
            NEW,
            "was changed",
        ),
        (
            "manifest changed",
            with("/update.json", relabelled.as_bytes()),
            "99.0.1",
            "wasn't signed",
        ),
        (
            "signed by someone else",
            release(&signer(2), "Rigkeeper", NEW, b"new app"),
            NEW,
            "wasn't signed",
        ),
        (
            "empty signature",
            with("/update.json.sig", b""),
            NEW,
            "wasn't signed",
        ),
        (
            "nonsense signature",
            with("/update.json.sig", &[0x30; 70]),
            NEW,
            "wasn't signed",
        ),
        ("no signature", without("/update.json.sig"), NEW, "404"),
        (
            "an old release passed off as new",
            release(&ours, "Rigkeeper", "0.1.0", b"new app"),
            NEW,
            "different version",
        ),
        (
            "another app signed with the same key",
            release(&ours, "Other", NEW, b"new app"),
            NEW,
            "different version",
        ),
        (
            "older than this one",
            release(&ours, "Rigkeeper", "0.2.9", b"new app"),
            "0.2.9",
            "isn't newer",
        ),
        (
            "the same as this one",
            release(&ours, "Rigkeeper", NOW, b"new app"),
            NOW,
            "isn't newer",
        ),
        ("no package", without("/Rigkeeper.app.tar.gz"), NEW, "404"),
    ] {
        let error = fetch(&serve(files), &public(&ours), NOW, version, |_| {}).expect_err(what);
        assert!(error.contains(expected), "{what}: {error}");
    }
    let offline = fetch("http://127.0.0.1:1", &public(&ours), NOW, NEW, |_| {});
    assert!(offline.unwrap_err().contains("download failed"));
    let no_key = fetch(&serve(good()), "not a key", NOW, NEW, |_| {});
    assert!(no_key.unwrap_err().contains("no key"));
}

#[test]
fn the_key_built_into_the_app_can_be_read_and_did_not_sign_the_tests() {
    VerifyingKey::from_public_key_pem(KEY).unwrap();
    let base = serve(release(&signer(1), "Rigkeeper", NEW, b"new app"));
    let error = fetch(&base, KEY, NOW, NEW, |_| {}).unwrap_err();
    assert!(error.contains("wasn't signed"), "{error}");
}

#[test]
fn only_plain_versions_become_addresses() {
    assert_eq!(page("0.3.0").unwrap(), format!("{RELEASES}/tag/v0.3.0"));
    for bad in [
        "",
        "1.2",
        "1.2.3.4",
        "1..3",
        "1.2.3/../../evil",
        "1.2.x",
        "v1.2.3",
        "+1.2.3",
    ] {
        assert!(page(bad).is_err(), "{bad}");
    }
    assert!(numbers("0.10.0") > numbers("0.9.9"));
}

#[test]
fn it_finds_the_app_and_says_so_when_it_cannot_be_replaced() {
    let replaceable = |folder: &str| {
        super::replaceable(&Path::new(folder).join("Rigkeeper.app/Contents/MacOS/rigkeeper-app"))
    };
    assert_eq!(
        replaceable("/Applications").unwrap(),
        Path::new("/Applications/Rigkeeper.app")
    );
    assert!(replaceable("/Volumes/Rigkeeper").is_err());
    assert!(replaceable("/private/var/folders/x/T/AppTranslocation/123/d").is_err());
    assert!(super::replaceable(Path::new("/usr/bin/rigkeeper-app")).is_err());
}

fn pack(name: &str) -> Vec<u8> {
    let zip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    let mut tar = tar::Builder::new(zip);
    let mut header = tar::Header::new_gnu();
    header.set_size(3);
    header.set_mode(0o755);
    tar.append_data(&mut header, name, &b"new"[..]).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

/// Swaps a real app folder. Set `RIGKEEPER_PACKAGE` to use a built one.
#[test]
fn installing_replaces_the_app_and_a_broken_package_does_not() {
    let place = tempfile::tempdir().unwrap();
    // It may have been renamed, and has to keep that name.
    let app = place.path().join("My Rigkeeper.app");
    let program = app.join("Contents/MacOS/rigkeeper-app");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "old").unwrap();
    std::fs::write(app.join("leftover"), "old").unwrap();
    let alone = || std::fs::read_dir(place.path()).unwrap().count() == 1;

    let built = std::env::var_os("RIGKEEPER_PACKAGE");
    let package = match &built {
        Some(path) => std::fs::read(path).unwrap(),
        None => pack("Rigkeeper.app/Contents/MacOS/rigkeeper-app"),
    };
    for broken in [
        &package[..package.len() / 2],
        b"",
        &pack("Else.app/Contents/x"),
    ] {
        replace(&app, broken).unwrap_err();
        assert_eq!(std::fs::read(&program).unwrap(), b"old");
        assert!(alone());
    }

    replace(&app, &package).unwrap();
    assert_ne!(std::fs::read(&program).unwrap(), b"old");
    assert!(!app.join("leftover").exists());
    assert!(alone());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode(&program) & 0o111, 0o111, "it can be started");
        assert_eq!(mode(&app) & 0o055, 0o055, "by every account");
    }
    if built.is_some() {
        let check = std::process::Command::new("codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&app)
            .status();
        assert!(check.unwrap().success());
    }
}

/// Follows GitHub's own redirect to a published file. The build runs this.
#[test]
#[ignore = "goes online"]
fn it_can_download_from_github() {
    let url = address("download", "0.2.0").unwrap() + "/Rigkeeper_0.2.0_universal.dmg";
    assert!(download(&url, LARGEST, |_| {}).unwrap().len() > 1_000_000);
    assert!(download(&url, 1000, |_| {}).is_err(), "too large");
}
