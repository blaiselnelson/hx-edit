//! Replacing Rigkeeper with a newer release.
//!
//! The window finds out which versions exist. This downloads the one the
//! person agreed to. A release holds three files for it:
//!
//! - `update.json`: the version, and the SHA-256 of the package
//! - `update.json.sig`: an ECDSA P-256 signature of exactly those bytes
//! - `Rigkeeper.app.tar.gz`: the package, which is the app itself
//!
//! The signature is checked with the public key built into this copy, so it
//! vouches for the version as well as the package: an old release can't be
//! passed off as a new one. Until everything has been checked, nothing on the
//! disk changes.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{DerSignature, VerifyingKey};
use p256::pkcs8::DecodePublicKey;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RELEASES: &str = "https://github.com/blaiselnelson/hx-edit/releases";
const KEY: &str = include_str!("../update-key.pem");
const LARGEST: u64 = 200 << 20;

/// `update.json`
#[derive(Deserialize)]
struct Manifest {
    app: String,
    version: String,
    sha256: String,
}

/// Three plain numbers, or nothing.
fn numbers(version: &str) -> Option<[u64; 3]> {
    if !version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let parts: Vec<u64> = version
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The window passes a version, never an address, so nothing downloaded can
/// choose where these go.
fn address(kind: &str, version: &str) -> Result<String, String> {
    numbers(version).ok_or("That is not a version number.")?;
    Ok(format!("{RELEASES}/{kind}/v{version}"))
}

/// The release's page, for reading in a browser.
pub fn page(version: &str) -> Result<String, String> {
    address("tag", version)
}

/// Download a version and install it. The app that is running carries on
/// until it is restarted. `progress` hears percentages.
pub fn install(current: &str, version: &str, progress: impl FnMut(u64)) -> Result<(), String> {
    let folder = address("download", version)?;
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let app = replaceable(&program)?;
    let package = fetch(&folder, KEY, current, version, progress)?;
    replace(&app, &package)
}

/// The app folder this program is in, if it can be replaced.
fn replaceable(program: &Path) -> Result<PathBuf, String> {
    let app = program
        .ancestors()
        .find(|folder| folder.extension() == Some(OsStr::new("app")))
        .ok_or("Only the Mac app can update itself.")?;
    // macOS runs an app from a read-only place if it is still in its disk
    // image or was never moved out of Downloads.
    if app.starts_with("/Volumes") || app.iter().any(|part| part == "AppTranslocation") {
        return Err("Quit Rigkeeper, drag it to your Applications folder, and open it from there. Then try again.".into());
    }
    Ok(app.into())
}

/// Download a version's package and make sure it is what was signed.
fn fetch(
    folder: &str,
    key: &str,
    current: &str,
    version: &str,
    mut progress: impl FnMut(u64),
) -> Result<Vec<u8>, String> {
    let key = VerifyingKey::from_public_key_pem(key)
        .map_err(|_| "This copy has no key to check updates with.")?;

    let signed = download(&format!("{folder}/update.json"), 10_000, |_| {})?;
    let signature = download(&format!("{folder}/update.json.sig"), 10_000, |_| {})?;
    DerSignature::from_bytes(&signature)
        .and_then(|signature| key.verify(&signed, &signature))
        .map_err(|_| "The update wasn't signed with Rigkeeper's key.")?;

    let manifest: Manifest =
        serde_json::from_slice(&signed).map_err(|_| "The update can't be read.")?;
    if manifest.app != "Rigkeeper" || manifest.version != version {
        return Err("The update was signed for a different version.".into());
    }
    if numbers(version) <= numbers(current) {
        return Err("That version isn't newer than this one.".into());
    }

    let package = download(
        &format!("{folder}/Rigkeeper.app.tar.gz"),
        LARGEST,
        &mut progress,
    )?;
    let sum: String = Sha256::digest(&package)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if sum != manifest.sha256 {
        return Err("The download is damaged or was changed.".into());
    }
    Ok(package)
}

fn download(url: &str, largest: u64, mut progress: impl FnMut(u64)) -> Result<Vec<u8>, String> {
    let failed = |e: &dyn std::fmt::Display| format!("The download failed ({e}).");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(!cfg!(test))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(20 * 60)))
        .build()
        .into();
    let mut answer = agent.get(url).call().map_err(|e| failed(&e))?;
    let total = answer.body().content_length();
    let mut from = answer.body_mut().with_config().limit(largest).reader();
    let mut data = Vec::new();
    loop {
        let read = (&mut from)
            .take(64 * 1024)
            .read_to_end(&mut data)
            .map_err(|e| failed(&e))?;
        if read == 0 {
            return Ok(data);
        }
        if let Some(total) = total.filter(|total| *total > 0) {
            progress(data.len() as u64 * 100 / total);
        }
    }
}

/// Unpack the new app beside the old one, then exchange them. If anything
/// fails, the old one is still in place.
fn replace(app: &Path, package: &[u8]) -> Result<(), String> {
    let failed = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            "This account may not change the folder Rigkeeper is in.".to_string()
        } else {
            format!("The new version couldn't be put in place ({e}).")
        }
    };
    // Exchanging only works within one disk, so not in the usual temporary
    // folder. Whatever is left in here is deleted at the end.
    let beside = tempfile::Builder::new()
        .prefix(".rigkeeper-update-")
        .tempdir_in(app.parent().ok_or("Rigkeeper isn't in a folder.")?)
        .map_err(failed)?;
    tar::Archive::new(flate2::read::GzDecoder::new(package))
        .unpack(beside.path())
        .map_err(failed)?;
    let new = beside.path().join("Rigkeeper.app");
    if !new.join("Contents/MacOS/rigkeeper-app").is_file() {
        return Err("The update doesn't hold Rigkeeper.".into());
    }
    if exchange(app, &new).is_ok() {
        return Ok(());
    }
    // Some disks can't exchange two folders in one step.
    let old = beside.path().join("old.app");
    std::fs::rename(app, &old).map_err(failed)?;
    if let Err(error) = std::fs::rename(&new, app) {
        if std::fs::rename(&old, app).is_err() {
            // Don't delete the only copy left.
            let kept = beside.keep().join("old.app");
            return Err(format!(
                "Rigkeeper was moved to {} and couldn't be moved back. Drag it to Applications.",
                kept.display()
            ));
        }
        return Err(failed(error));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: both are NUL-terminated strings that outlive the call, which
    // only reads them.
    match unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

#[cfg(not(target_os = "macos"))]
fn exchange(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests;
