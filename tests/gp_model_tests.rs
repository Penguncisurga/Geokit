//! Integration tests for `geokit gp model-info|model-run` and `geokit live model-*`:
//! everything here is refused before ArcGIS is started.

use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tempfile::tempdir;

fn geokit_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_geokit"));
    cmd.env_remove("GEOKIT_WORKSPACE_ROOT")
        .env_remove("GEOKIT_MCP_READONLY")
        .env_remove("GEOKIT_MCP_CHILD")
        .env_remove("GEOKIT_MCP_ALLOW_RUN_GP")
        .env_remove("GEOKIT_MCP_TRUSTED_TOOLBOXES")
        .env_remove("GEOKIT_OVERWRITE");
    cmd
}

fn run(env: &[(&str, &str)], args: &[&str]) -> Output {
    let mut cmd = geokit_bin();
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.args(args).output().unwrap()
}

fn assert_refused(out: &Output, needle: &str) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "accepted, want refusal with {needle:?}"
    );
    assert!(err.contains(needle), "stderr lacks {needle:?}:\n{err}");
}

fn toolbox(dir: &Path) -> String {
    let p = dir.join("Uji.pyt");
    std::fs::write(&p, "# placeholder, never imported by these tests\n").unwrap();
    p.to_str().unwrap().to_string()
}

#[test]
fn model_inputs_are_checked_before_arcgis_starts() {
    let dir = tempdir().unwrap();
    let tbx = toolbox(dir.path());
    let zip = dir.path().join("model.zip");
    std::fs::write(&zip, "").unwrap();
    let missing = dir.path().join("hilang.atbx");

    assert_refused(
        &run(&[], &["gp", "model-info", zip.to_str().unwrap()]),
        ".atbx, .tbx or .pyt",
    );
    assert_refused(
        &run(
            &[],
            &["gp", "model-run", missing.to_str().unwrap(), "Model"],
        ),
        "Toolbox not found",
    );
    assert_refused(
        &run(&[], &["gp", "model-run", &tbx, "1Model"]),
        "Invalid tool name",
    );
    assert_refused(
        &run(&[], &["gp", "model-run", &tbx, "Model", "--param", "jarak"]),
        "NAME=VALUE",
    );
    assert_refused(
        &run(
            &[],
            &[
                "gp",
                "model-run",
                &tbx,
                "Model",
                "--param",
                "a=1",
                "--param",
                "A=2",
            ],
        ),
        "given twice",
    );
    assert_refused(
        &run(&[], &["gp", "model-run", &tbx, "Model", "--param", "a b=1"]),
        "Invalid parameter name",
    );
    // live checks the same before it contacts the bridge
    assert_refused(
        &run(
            &[],
            &["live", "model-run", &tbx, "Model", "--param", "jarak"],
        ),
        "NAME=VALUE",
    );
    assert_refused(
        &run(&[], &["live", "model-info", zip.to_str().unwrap()]),
        ".atbx, .tbx or .pyt",
    );
}

#[test]
fn agents_need_an_owner_trusted_toolbox() {
    let dir = tempdir().unwrap();
    let tbx = toolbox(dir.path());
    let child = ("GEOKIT_MCP_CHILD", "1");
    for sub in ["gp", "live"] {
        assert_refused(
            &run(&[child], &[sub, "model-run", &tbx, "Model", "--param", "x"]),
            "GEOKIT_MCP_TRUSTED_TOOLBOXES",
        );
        assert_refused(
            &run(&[child], &[sub, "model-info", &tbx]),
            "GEOKIT_MCP_TRUSTED_TOOLBOXES",
        );
    }
    // Listed (among others, `;`-separated): the gate passes, the next check speaks.
    let trusted = format!("C:\\lain\\Other.atbx; {tbx}");
    for sub in ["gp", "live"] {
        assert_refused(
            &run(
                &[child, ("GEOKIT_MCP_TRUSTED_TOOLBOXES", &trusted)],
                &[sub, "model-run", &tbx, "Model", "--param", "x"],
            ),
            "NAME=VALUE",
        );
    }
}

/// tools/call requests to `geokit mcp`; one parsed response per request.
fn mcp_calls(env: &[(&str, &str)], calls: &[(&str, String)]) -> Vec<Value> {
    let mut cmd = geokit_bin();
    cmd.arg("mcp");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let lines: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(i, (tool, args))| {
            format!(
                r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"{tool}","arguments":{args}}}}}"#,
                i + 1
            )
        })
        .collect();
    let writer = std::thread::spawn(move || {
        for l in lines {
            writeln!(stdin, "{l}").unwrap();
        }
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn text(resp: &Value) -> String {
    resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn model_actions_over_mcp() {
    let dir = tempdir().unwrap();
    let tbx = serde_json::to_string(&toolbox(dir.path())).unwrap();
    let calls = [
        (
            "geokit_gp",
            format!(
                r#"{{"action":"model-run","input":{tbx},"tool":"Model","params":{{"Cell_Size":"30"}}}}"#
            ),
        ),
        (
            "geokit_live",
            format!(r#"{{"action":"model-info","path":{tbx}}}"#),
        ),
    ];
    let untrusted = mcp_calls(&[], &calls);
    assert_eq!(untrusted.len(), 2);
    for r in &untrusted {
        assert!(
            text(r).contains("GEOKIT_MCP_TRUSTED_TOOLBOXES"),
            "not blocked: {}",
            text(r)
        );
    }
    // Trusted: `params` arrive as --param NAME=VALUE (a bad name proves the plumbing).
    let raw: String = serde_json::from_str(&tbx).unwrap();
    let trusted = mcp_calls(
        &[("GEOKIT_MCP_TRUSTED_TOOLBOXES", &raw)],
        &[(
            "geokit_gp",
            format!(
                r#"{{"action":"model-run","input":{tbx},"tool":"Model","params":{{"cell size":"30"}}}}"#
            ),
        )],
    );
    let t = text(&trusted[0]);
    assert!(
        t.contains("Invalid parameter name \"cell size\""),
        "unexpected: {t}"
    );
}
