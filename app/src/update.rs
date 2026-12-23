//! Replacing Rigkeeper with a newer release.
//!
//! The window finds out which versions exist. This downloads the one the
//! person agreed to, and installs it only if it was signed, for that exact
//! version, with the key that matches `pubkey` in `tauri.conf.json`. Until
//! that has been checked nothing on the disk changes.

use std::path::Path;
use std::time::Duration;

use tauri::{AppHandle, Runtime};
use tauri_plugin_updater::{Update, UpdaterBuilder, UpdaterExt};

const RELEASES: &str = "https://github.com/blaiselnelson/hx-edit/releases";

/// The window passes a version, never an address, so nothing downloaded can
/// choose where these go.
fn address(kind: &str, version: &str) -> Result<String, String> {
    let plain = version.split('.').count() == 3
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    if !plain {
        return Err("That is not a version number.".into());
    }
    Ok(format!("{RELEASES}/{kind}/v{version}"))
}

/// The release's page, for reading in a browser.
pub fn page(version: &str) -> Result<String, String> {
    address("tag", version)
}

/// Download a version and install it. The app that is running carries on
/// until it is restarted.
pub async fn install<R: Runtime>(
    handle: &AppHandle<R>,
    version: &str,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<(), String> {
    let manifest = address("download", version)? + "/latest.json";
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    if !replaceable(&here) {
        return Err("Quit Rigkeeper, drag it to your Applications folder, and open it from there. Then try again.".into());
    }
    let (update, package) = fetch(handle.updater_builder(), &manifest, version, progress).await?;
    update.install(package).map_err(|e| e.to_string())
}

/// macOS runs an app from a read-only place if it is still in its disk image
/// or was never moved out of Downloads.
fn replaceable(program: &Path) -> bool {
    !program.starts_with("/Volumes") && !program.iter().any(|part| part == "AppTranslocation")
}

/// Download a version and check its signature.
async fn fetch(
    updater: UpdaterBuilder,
    manifest: &str,
    version: &str,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<(Update, Vec<u8>), String> {
    let manifest = manifest.parse().map_err(|_| "That is not an address.")?;
    let update = updater
        .endpoints(vec![manifest])
        .map_err(|e| e.to_string())?
        // Give up on a connection that has gone quiet, not on a slow one.
        .configure_client(|client| {
            client
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(30))
        })
        .build()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .filter(|update| update.version == version)
        .ok_or("The release doesn't hold the version it should.")?;
    let mut done = 0;
    let package = update
        .download(
            |size, total| {
                done += size as u64;
                progress(done, total);
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok((update, package))
}

#[cfg(test)]
mod tests;
