//! Reading from a connected Helix.
//!
//! This is the only module that talks to hardware, and it offers two things:
//! say what is plugged in, and copy everything off it. Nothing here writes to
//! the device. The protocol code is TonePush's (see `vendor/`), whose authors
//! report it working on a Helix Floor with firmware 3.80.
//!
//! Patchwright itself has not been tried on real hardware yet.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use hx_proto::{Preset, HELIX_FLOOR};
use hx_usb::backup::{self, Capture, Manifest, Step};
use serde_json::{json, Value};

use crate::catalog::Catalog;
use crate::document::{Document, Setlist};
use crate::{invalid, Result};

pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub label: String,
}

/// Every Helix-family device plugged in. This does not open them.
pub fn list() -> Result<Vec<Value>> {
    Ok(hx_usb::list()?
        .into_iter()
        .map(|found| {
            json!({
                "name": found.profile.name,
                "supported": found.profile.product_id == HELIX_FLOOR.product_id,
            })
        })
        .collect())
}

/// Copy every preset, setting and impulse response into a new folder inside
/// `parent`. The device keeps playing the preset it is on.
pub fn back_up(
    parent: &Path,
    cancelled: &AtomicBool,
    progress: impl FnMut(Progress),
) -> Result<(PathBuf, Manifest)> {
    let found: Vec<_> = hx_usb::list()?
        .into_iter()
        .filter(|f| f.profile.product_id == HELIX_FLOOR.product_id)
        .collect();
    let [helix] = &found[..] else {
        return invalid(match found.len() {
            0 => "No Helix Floor is connected. Check the USB cable and that it is switched on.",
            _ => "More than one Helix Floor is connected. Unplug all but one.",
        });
    };
    let mut session = helix.open()?;
    capture(&mut session, parent, cancelled, progress)
}

/// [`back_up`] on a session that is already open.
pub fn capture(
    session: &mut hx_usb::Session,
    parent: &Path,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<(PathBuf, Manifest)> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let dir = parent.join(format!("Helix backup {}.hxbundle", timestamp(now)));
    if dir.exists() {
        return invalid("A backup from this moment already exists. Try again.");
    }
    let options = Capture {
        reuse_irs: false,
        cancelled: Some(cancelled),
    };
    let manifest = backup::capture_with(session, &dir, now, options, |step| {
        progress(match step {
            Step::Presets {
                done, total, name, ..
            } => Progress {
                done,
                total,
                label: format!("Preset {name}"),
            },
            Step::Globals => Progress {
                done: 0,
                total: 0,
                label: "Global settings".into(),
            },
            Step::Irs { done, total } => Progress {
                done,
                total,
                label: "Impulse responses".into(),
            },
            Step::Done => Progress {
                done: 1,
                total: 1,
                label: "Finished".into(),
            },
        })
    })?;
    verify(&dir, &manifest)?;
    Ok((dir, manifest))
}

/// Read the finished folder again and check that every preset the device
/// listed is on disk.
fn verify(dir: &Path, manifest: &Manifest) -> Result<()> {
    if !manifest.holds_every_setlist() {
        return invalid("The backup is incomplete: a setlist is missing. Do not rely on it.");
    }
    let unreadable = backup::unreadable(dir);
    for (number, names) in manifest.setlist_presets().enumerate() {
        let files = backup::setlist_slot_files(dir, number);
        for (slot, name) in names.iter().enumerate() {
            let good = match files.get(&slot) {
                Some(path) => std::fs::read(path).is_ok_and(|b| {
                    !b.is_empty()
                        && (Preset::parse(&b).is_some() || unreadable.contains(&(number, slot)))
                }),
                None => name.is_empty(),
            };
            if !good {
                return invalid(format!(
                    "The backup is incomplete: \"{name}\" is missing. Do not rely on it."
                ));
            }
        }
    }
    Ok(())
}

/// Show a folder made by [`back_up`]. For viewing only: see
/// [`crate::document::Kind::DeviceCopy`].
pub fn open_backup(dir: &Path, catalog: &Catalog) -> Result<Document> {
    let manifest = backup::open(dir)?;
    let mut setlists = Vec::new();
    let mut unread = 0;
    for (number, names) in manifest.setlist_presets().enumerate() {
        let files = backup::setlist_slot_files(dir, number);
        let mut presets = Vec::new();
        for (slot, name) in names.iter().enumerate() {
            let parsed = files
                .get(&slot)
                .and_then(|path| std::fs::read(path).ok())
                .map(|bytes| Preset::parse(&bytes));
            unread += usize::from(matches!(parsed, Some(None)));
            presets.push(match parsed.flatten() {
                Some(preset) => {
                    let written =
                        hx_catalog::to_hlx_for_device(&preset, &catalog.inner, &HELIX_FLOOR, name);
                    let mut data = written.document["data"].clone();
                    data["device"] = json!(HELIX_FLOOR.device_id);
                    data
                }
                None => json!({ "meta": { "name": name }, "device": HELIX_FLOOR.device_id }),
            });
        }
        setlists.push(Setlist {
            name: manifest
                .setlists
                .get(number)
                .cloned()
                .unwrap_or_else(|| format!("Setlist {}", number + 1)),
            presets,
        });
    }
    let mut notes = Vec::new();
    if unread > 0 {
        notes.push(format!(
            "{unread} presets are saved in this backup but cannot be shown."
        ));
    }
    Ok(Document::device_copy(dir, setlists, notes))
}

/// `2026-12-22 21.30.05`, in UTC.
fn timestamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days to a calendar date, counting years from March so that a leap day
    // comes last.
    let z = days as i64 + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}.{:02}.{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESET: &[u8] =
        include_bytes!("../../../vendor/hx-proto/tests/fixtures/gen-04-full-rig.hxpreset");

    fn bundle(dir: &Path) -> Manifest {
        std::fs::create_dir_all(dir.join("presets")).unwrap();
        std::fs::create_dir_all(dir.join("presets-1")).unwrap();
        std::fs::write(dir.join("presets/000 Rig.hxpreset"), PRESET).unwrap();
        std::fs::write(dir.join("presets-1/001 Rig 2.hxpreset"), PRESET).unwrap();
        serde_json::from_value(json!({
            "version": 1, "device": "Helix Floor", "firmware": "3.80", "captured": 0,
            "setlists": ["ONE", "TWO"], "presets": ["Rig", ""], "more_setlists": [["", "Rig 2"]],
            "irs": {}, "globals": 0,
        }))
        .unwrap()
    }

    #[test]
    fn a_backup_with_anything_missing_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = bundle(dir.path());
        verify(dir.path(), &manifest).unwrap();
        let file = dir.path().join("presets-1/001 Rig 2.hxpreset");
        std::fs::write(&file, &PRESET[..PRESET.len() / 2]).unwrap();
        assert!(verify(dir.path(), &manifest).is_err(), "cut short");
        std::fs::remove_file(&file).unwrap();
        assert!(verify(dir.path(), &manifest).is_err(), "missing");
        let mut partial = manifest.clone();
        partial.more_setlists.clear();
        assert!(verify(dir.path(), &partial).is_err(), "a setlist short");
    }

    #[test]
    fn timestamps_are_calendar_dates() {
        assert_eq!(super::timestamp(0), "1970-01-01 00.00.00");
        assert_eq!(super::timestamp(951_827_696), "2000-02-29 12.34.56");
        assert_eq!(super::timestamp(1_798_061_405), "2026-12-23 21.30.05");
    }
}
