//! Patchwright without a window: check files, and back up a Helix.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use patchwright_core::document::{is_empty, Document};
use patchwright_core::{app, catalog, device, Result};

const HELP: &str = "\
patchwright check FILE...     Read Helix files and test that they save correctly
patchwright devices           Show connected Helix devices
patchwright backup [FOLDER]   Copy everything off a connected Helix Floor
patchwright import-data [APP] Copy the model data from your HX Edit

None of these write to the Helix.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let result = match args.first().map(String::as_str) {
        Some("check") if !rest.is_empty() => rest.iter().try_for_each(|f| check(Path::new(f))),
        Some("devices") => devices(),
        Some("backup") => backup(rest.first().map_or(".", String::as_str)),
        Some("import-data") => import(rest.first()),
        _ => {
            println!("{HELP}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn check(path: &Path) -> Result<()> {
    let doc = Document::open(path)?;
    let back = Document::from_bytes(&doc.encode()?, path)?;
    let same = doc.setlists.len() == back.setlists.len()
        && doc
            .setlists
            .iter()
            .zip(&back.setlists)
            .all(|(a, b)| a.presets == b.presets);
    let used: usize = doc
        .setlists
        .iter()
        .map(|s| s.presets.iter().filter(|p| !is_empty(p)).count())
        .sum();
    println!(
        "{}: {:?}, {} setlists, {used} presets, {}",
        path.display(),
        doc.kind,
        doc.setlists.len(),
        if same {
            "saves correctly"
        } else {
            "DOES NOT SAVE CORRECTLY"
        }
    );
    if same {
        Ok(())
    } else {
        Err(patchwright_core::Error::Invalid(
            "Please report this file.".into(),
        ))
    }
}

fn devices() -> Result<()> {
    let found = device::list()?;
    if found.is_empty() {
        println!("No Helix is connected.");
    }
    for d in found {
        let note = if d["supported"] == true {
            ""
        } else {
            " (backup not supported)"
        };
        println!("{}{note}", d["name"].as_str().unwrap_or("Unknown"));
    }
    Ok(())
}

fn backup(folder: &str) -> Result<()> {
    println!("Quit HX Edit first, and leave the Helix alone until this finishes.");
    let never = AtomicBool::new(false);
    let (dir, manifest) = device::back_up(Path::new(folder), &never, |p| {
        if p.done % 32 == 0 {
            println!("{} ({}/{})", p.label, p.done, p.total);
        }
    })?;
    println!(
        "Saved {} setlists, {} settings and {} impulse responses from a {} with firmware {}.\n{}",
        manifest.setlist_presets().count(),
        manifest.globals,
        manifest.irs.len(),
        manifest.device,
        manifest.firmware,
        dir.display()
    );
    Ok(())
}

fn import(chosen: Option<&String>) -> Result<()> {
    let Some(from) = chosen.map(PathBuf::from).or_else(catalog::installed) else {
        return Err(patchwright_core::Error::Invalid(
            "HX Edit was not found. Give the path to HX Edit.app.".into(),
        ));
    };
    let store = app::data_folder().join("hx-edit-data");
    std::fs::create_dir_all(app::data_folder()).map_err(|source| patchwright_core::Error::Io {
        what: "Could not create the app's folder".into(),
        source,
    })?;
    let data = catalog::import(&from, &store)?;
    println!("Copied data for {} models.", data.inner.len());
    Ok(())
}
