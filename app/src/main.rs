#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use patchwright_core::app::{data_folder, App, Command};
use patchwright_core::device;
use serde_json::{json, Value};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

struct Shared {
    app: Mutex<App>,
    backing_up: AtomicBool,
    cancel: AtomicBool,
}

#[tauri::command(async)]
fn run(shared: State<Shared>, command: Command) -> Result<Value, String> {
    let mut app = shared
        .app
        .lock()
        .map_err(|_| "Please restart Patchwright.")?;
    app.run(command).map_err(|e| e.to_string())
}

/// Reading a whole Helix takes a while, so it runs beside everything else.
#[tauri::command(async)]
fn back_up(handle: AppHandle, shared: State<Shared>, folder: PathBuf) -> Result<Value, String> {
    if shared.backing_up.swap(true, Ordering::SeqCst) {
        return Err("A backup is already running.".into());
    }
    shared.cancel.store(false, Ordering::SeqCst);
    let result = device::back_up(&folder, &shared.cancel, |p| {
        let _ = handle.emit(
            "backup-progress",
            json!({ "done": p.done, "total": p.total, "label": p.label }),
        );
    });
    shared.backing_up.store(false, Ordering::SeqCst);
    let (path, manifest) = result.map_err(|e| e.to_string())?;
    Ok(json!({
        "path": path,
        "device": manifest.device,
        "firmware": manifest.firmware,
        "presets": manifest.setlist_presets().flatten().filter(|n| !n.is_empty()).count(),
        "irs": manifest.irs.len(),
        "settings": manifest.globals,
    }))
}

#[tauri::command]
fn cancel_back_up(shared: State<Shared>) {
    shared.cancel.store(true, Ordering::SeqCst);
}

/// Called once the person has agreed to lose unsaved changes.
#[tauri::command]
fn quit(handle: AppHandle) {
    handle.exit(0);
}

/// Leave now if nothing would be lost, otherwise have the window ask.
fn try_to_quit(handle: &AppHandle) {
    let shared = handle.state::<Shared>();
    let unsaved = shared.app.lock().is_ok_and(|app| app.dirty());
    // Stopping partway through a USB conversation can leave the Helix
    // needing a restart, so a backup has to be stopped first.
    if unsaved || shared.backing_up.load(Ordering::SeqCst) {
        let _ = handle.emit("menu", "quit");
    } else {
        handle.exit(0);
    }
}

fn menu(handle: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let item =
        |id: &str, text: &str, key: &str| MenuItem::with_id(handle, id, text, true, Some(key));
    let line = || PredefinedMenuItem::separator(handle);
    Menu::with_items(
        handle,
        &[
            &Submenu::with_items(
                handle,
                "Patchwright",
                true,
                &[
                    &PredefinedMenuItem::about(handle, None, None)?,
                    &line()?,
                    &PredefinedMenuItem::hide(handle, None)?,
                    &PredefinedMenuItem::hide_others(handle, None)?,
                    &line()?,
                    &item("quit", "Quit Patchwright", "CmdOrCtrl+Q")?,
                ],
            )?,
            &Submenu::with_items(
                handle,
                "File",
                true,
                &[
                    &item("open", "Open…", "CmdOrCtrl+O")?,
                    &line()?,
                    &item("save", "Save", "CmdOrCtrl+S")?,
                    &item("saveAs", "Save As…", "CmdOrCtrl+Shift+S")?,
                ],
            )?,
            &Submenu::with_items(
                handle,
                "Edit",
                true,
                &[
                    &item("undo", "Undo", "CmdOrCtrl+Z")?,
                    &item("redo", "Redo", "CmdOrCtrl+Shift+Z")?,
                    &line()?,
                    &PredefinedMenuItem::cut(handle, None)?,
                    &PredefinedMenuItem::copy(handle, None)?,
                    &PredefinedMenuItem::paste(handle, None)?,
                    &PredefinedMenuItem::select_all(handle, None)?,
                ],
            )?,
        ],
    )
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Shared {
            app: Mutex::new(App::new(data_folder())),
            backing_up: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        })
        .menu(menu)
        .on_menu_event(|handle, event| match event.id().as_ref() {
            "quit" => try_to_quit(handle),
            id => {
                let _ = handle.emit("menu", id);
            }
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                try_to_quit(window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![run, back_up, cancel_back_up, quit])
        .run(tauri::generate_context!())
        .expect("Patchwright could not start");
}
