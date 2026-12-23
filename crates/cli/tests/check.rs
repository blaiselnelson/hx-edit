//! `rigkeeper check`, run as a person runs it.

use std::process::{Command, Output};

use serde_json::json;

fn rigkeeper(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rigkeeper"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn check_reads_a_file_without_changing_it_and_reports_a_bad_one() {
    let dir = tempfile::tempdir().unwrap();
    let (good, bad) = (dir.path().join("good.hlx"), dir.path().join("bad.hlx"));
    let text = json!({ "schema": "L6Preset", "version": 6,
                       "data": { "meta": { "name": "Made up" }, "tone": { "dsp0": {}, "global": {} } } })
    .to_string();
    std::fs::write(&good, &text).unwrap();
    std::fs::write(&bad, &text[..text.len() / 2]).unwrap();
    let (good, bad) = (good.to_str().unwrap(), bad.to_str().unwrap());

    let out = rigkeeper(&["check", good]);
    assert_eq!(out.status.code(), Some(0));
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(said.contains("1 presets, saves correctly"), "{said}");
    assert_eq!(std::fs::read_to_string(good).unwrap(), text);

    let out = rigkeeper(&["check", good, bad]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!out.stderr.is_empty());
    assert_eq!(rigkeeper(&["check", "no such file"]).status.code(), Some(1));
}

#[test]
fn an_unknown_command_shows_the_help() {
    for args in [&["restore"][..], &[], &["check"]] {
        let out = rigkeeper(args);
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8(out.stdout)
            .unwrap()
            .contains("rigkeeper check FILE"));
    }
}
