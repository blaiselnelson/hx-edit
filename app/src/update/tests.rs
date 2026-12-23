//! Updates from a make-believe release, signed with throwaway keys. The
//! settings are the app's own, apart from the key. Nothing goes online.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;

use base64::prelude::{Engine, BASE64_STANDARD};
use minisign::{KeyAlgorithm, KeyPair};
use serde_json::{json, Value};
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};

use super::*;

const NEW: &str = "99.0.0";

fn keys() -> KeyPair {
    KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap()
}

/// A signature as `tauri signer sign --app-version` makes it.
fn sign(keys: &KeyPair, package: &[u8], version: &str) -> String {
    let comment = format!("timestamp:1\tfile:Rigkeeper.app.tar.gz\tversion:{version}");
    let signature = minisign::sign(
        Some(&keys.pk),
        &keys.sk,
        Cursor::new(package),
        Some(&comment),
        None,
    );
    BASE64_STANDARD.encode(signature.unwrap().into_string())
}

/// Serve files on this computer until the test ends.
fn serve(files: impl FnOnce(&str) -> HashMap<String, Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let files = files(&base);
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

fn release(version: &str, signature: &str, package: &[u8]) -> String {
    serve(|base| {
        let platform = json!({ "url": format!("{base}/package"), "signature": signature });
        let manifest = json!({ "version": version, "platforms": {
            "darwin-aarch64": platform, "darwin-x86_64": platform,
            "linux-x86_64": platform, "linux-aarch64": platform,
        }});
        HashMap::from([
            ("/latest.json".into(), manifest.to_string().into_bytes()),
            ("/package".into(), package.to_vec()),
        ])
    })
}

fn app(trusted: &KeyPair) -> tauri::App<MockRuntime> {
    let settings: Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let mut updater = settings["plugins"]["updater"].clone();
    updater["pubkey"] = BASE64_STANDARD
        .encode(trusted.pk.to_box().unwrap().to_string())
        .into();
    let mut context = mock_context(noop_assets());
    context.package_info_mut().version = "0.3.0".parse().unwrap();
    context
        .config_mut()
        .plugins
        .0
        .insert("updater".into(), updater);
    mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap()
}

fn get(trusted: &KeyPair, base: &str, version: &str) -> Result<Vec<u8>, String> {
    let updater = app(trusted).handle().updater_builder();
    let manifest = format!("{base}/latest.json");
    tauri::async_runtime::block_on(fetch(updater, &manifest, version, |_, _| {})).map(|(_, p)| p)
}

#[test]
fn a_properly_signed_update_is_accepted() {
    let keys = keys();
    let base = release(NEW, &sign(&keys, b"new app", NEW), b"new app");
    assert_eq!(get(&keys, &base, NEW).unwrap(), b"new app");
}

#[test]
fn anything_else_is_refused() {
    let (ours, theirs) = (keys(), keys());
    let good = sign(&ours, b"new app", NEW);
    for (what, base, expected) in [
        (
            "changed after signing",
            release(NEW, &good, b"bad app"),
            "ignature",
        ),
        (
            "signed by someone else",
            release(NEW, &sign(&theirs, b"new app", NEW), b"new app"),
            "key",
        ),
        ("not signed", release(NEW, "", b"new app"), ""),
        (
            "an old release passed off as new",
            release(NEW, &sign(&ours, b"new app", "0.1.0"), b"new app"),
            "version",
        ),
        (
            "a different version from the one agreed to",
            release("98.0.0", &sign(&ours, b"new app", "98.0.0"), b"new app"),
            "version it should",
        ),
        (
            "older than this one",
            release("0.2.0", &sign(&ours, b"new app", "0.2.0"), b"new app"),
            "version it should",
        ),
        ("no such release", serve(|_| HashMap::new()), "release"),
        ("no internet", "http://127.0.0.1:1".into(), ""),
    ] {
        let version = if what == "older than this one" {
            "0.2.0"
        } else {
            NEW
        };
        let error = get(&ours, &base, version).expect_err(what);
        println!("{what}: {error}");
        assert!(error.contains(expected), "{what}: {error}");
    }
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
    ] {
        assert!(page(bad).is_err(), "{bad}");
    }
}

#[test]
fn it_says_so_when_run_from_a_place_that_cannot_change() {
    let inside = "Rigkeeper.app/Contents/MacOS/rigkeeper-app";
    let replaceable = |folder: &str| super::replaceable(&Path::new(folder).join(inside));
    assert!(replaceable("/Applications"));
    assert!(!replaceable("/Volumes/Rigkeeper"));
    assert!(!replaceable(
        "/private/var/folders/x/T/AppTranslocation/123/d"
    ));
}

/// Swaps a real app folder. Set `RIGKEEPER_PACKAGE` to use a built one.
#[cfg(target_os = "macos")]
#[test]
fn installing_replaces_the_app_and_a_broken_package_does_not() {
    let place = tempfile::tempdir().unwrap();
    let installed = place.path().join("Rigkeeper.app");
    let program = installed.join("Contents/MacOS/rigkeeper-app");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "old").unwrap();

    let built = std::env::var_os("RIGKEEPER_PACKAGE");
    let package = match &built {
        Some(path) => std::fs::read(path).unwrap(),
        None => {
            let zip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
            let mut tar = tar::Builder::new(zip);
            let mut header = tar::Header::new_gnu();
            header.set_size(3);
            header.set_mode(0o755);
            tar.append_data(
                &mut header,
                "Rigkeeper.app/Contents/MacOS/rigkeeper-app",
                &b"new"[..],
            )
            .unwrap();
            tar.into_inner().unwrap().finish().unwrap()
        }
    };

    let keys = keys();
    let install = |package: &[u8]| {
        let base = release(NEW, &sign(&keys, package, NEW), package);
        let app = app(&keys);
        let updater = app.handle().updater_builder().executable_path(&program);
        let (update, package) = tauri::async_runtime::block_on(fetch(
            updater,
            &format!("{base}/latest.json"),
            NEW,
            |_, _| {},
        ))
        .unwrap();
        update.install(package)
    };

    install(&package[..package.len() / 2]).expect_err("half a package");
    assert_eq!(std::fs::read(&program).unwrap(), b"old");

    install(&package).unwrap();
    assert_ne!(std::fs::read(&program).unwrap(), b"old");
    if built.is_some() {
        let check = std::process::Command::new("codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&installed)
            .status();
        assert!(check.unwrap().success());
    }
}
