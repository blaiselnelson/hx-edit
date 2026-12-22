//! Serves the window's page to a browser on this computer, for working on
//! it without building the app. For development only.
//!
//!     cargo run -p patchwright-cli --example preview

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;

use patchwright_core::app::{data_folder, App};

fn main() {
    let data = std::env::var_os("PATCHWRIGHT_STORE").map_or_else(data_folder, Into::into);
    let mut app = App::new(data);
    let port = 4747;
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("port 4747 is free");
    println!("http://127.0.0.1:{port}");
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    for stream in listener.incoming().flatten() {
        let mut reader = BufReader::new(&stream);
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) < 3 {
                break;
            }
            lines.push(line.trim().to_ascii_lowercase());
        }
        let field = |name: &str| {
            lines
                .iter()
                .find_map(|l| l.strip_prefix(name))
                .map(str::trim)
        };
        let first = lines.first().cloned().unwrap_or_default();
        // Only this page may send commands, not another site open in the browser.
        let own = field("host:") == Some("127.0.0.1:4747")
            && field("origin:").is_none_or(|o| o == "http://127.0.0.1:4747");
        let (status, kind, body) = if !own {
            ("403 Forbidden", "text/plain", b"Not allowed".to_vec())
        } else if first.starts_with("post /run ")
            && field("content-type:") == Some("application/json")
        {
            let length = field("content-length:")
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let mut body = vec![0; length];
            let answer = reader
                .read_exact(&mut body)
                .map_err(|e| e.to_string())
                .and_then(|()| serde_json::from_slice(&body).map_err(|e| e.to_string()))
                .and_then(|command| app.run(command).map_err(|e| e.to_string()));
            let json = match answer {
                Ok(value) => serde_json::json!({ "ok": value }),
                Err(error) => serde_json::json!({ "error": error }),
            };
            ("200 OK", "application/json", json.to_string().into_bytes())
        } else {
            let (name, kind) = match first.split(' ').nth(1).unwrap_or("") {
                "/app.js" => ("app.js", "text/javascript"),
                "/style.css" => ("style.css", "text/css"),
                _ => ("index.html", "text/html; charset=utf-8"),
            };
            (
                "200 OK",
                kind,
                std::fs::read(ui.join(name)).unwrap_or_default(),
            )
        };
        let mut out = &stream;
        let _ = write!(
            out,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = out.write_all(&body);
    }
}
