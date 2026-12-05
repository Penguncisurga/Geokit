//! `geokit live save --out` keeps Safe Mode (audit T6).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use tempfile::tempdir;

fn geokit_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_geokit"));
    cmd.env_remove("GEOKIT_WORKSPACE_ROOT")
        .env_remove("GEOKIT_OVERWRITE");
    cmd
}

/// A one-shot mock bridge that answers `ok` and returns the request it received.
fn mock_bridge() -> (u16, thread::JoinHandle<serde_json::Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let req: serde_json::Value = serde_json::from_str(&line).unwrap();
        let resp = serde_json::json!({ "ok": true, "saved": req["out"] });
        stream.write_all(format!("{resp}\n").as_bytes()).unwrap();
        req
    });
    (port, handle)
}

#[test]
fn live_save_copy_refuses_an_existing_file_without_overwrite() {
    let dir = tempdir().unwrap();
    let copy = dir.path().join("salinan.aprx");
    fs::write(&copy, b"old").unwrap();
    let copy_s = copy.to_str().unwrap();

    // Refused before any bridge is contacted (port 1: nothing listens there).
    let o = geokit_bin()
        .args(["live", "save", "--out", copy_s, "--port", "1"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(fs::read(&copy).unwrap(), b"old");

    // With --overwrite the request reaches the bridge.
    let (port, handle) = mock_bridge();
    let o = geokit_bin()
        .args(["live", "--overwrite", "save", "--out", copy_s])
        .args(["--port", &port.to_string()])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let req = handle.join().unwrap();
    assert_eq!(req["action"], "save_mxd");
    assert!(req["out"].as_str().unwrap().ends_with("salinan.aprx"));
}
