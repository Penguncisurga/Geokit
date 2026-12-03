use std::fs;
use std::process::Command;
use tempfile::tempdir;

fn geokit_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_geokit"))
}

fn run_organize_with_vector_folder(target: &str) -> (bool, String, bool) {
    let dir = tempdir().unwrap();
    let proj = dir.path().join("proj");
    fs::create_dir_all(&proj).unwrap();

    let shp = proj.join("batas.shp");
    fs::write(&shp, b"shp").unwrap();
    fs::write(proj.join("batas.shx"), b"shx").unwrap();
    fs::write(proj.join("batas.dbf"), b"dbf").unwrap();
    fs::write(
        proj.join("geokit.toml"),
        format!("[folders]\nvector = \"{}\"\n", target.replace('\\', "\\\\")),
    )
    .unwrap();

    let out = geokit_bin()
        .env("GEOKIT_WORKSPACE_ROOT", dir.path())
        .args(["organize", proj.to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.success(), stderr, shp.is_file())
}

#[test]
fn organize_refuses_dot_and_windows_reserved_device_names_l6() {
    // Rules per Microsoft Learn "Naming Files, Paths, and Namespaces":
    // https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file
    // - Current-directory segments ("." / "./")
    // - Reserved device names: CON, PRN, AUX, NUL, COM1-COM9, LPT1-LPT9
    //   and superscript variants COM1/2/3, LPT1/2/3 (case-insensitive, with or without extension)
    // - Trailing spaces or periods in any path segment (including "CON .", "nul...", "01_Vector.")
    let bad_targets = [
        ".",
        "./",
        "./.",
        "01_Vector/.",
        "CON",
        "PRN",
        "AUX",
        "NUL",
        "COM1",
        "COM9",
        "LPT1",
        "LPT9",
        "con",
        "Nul",
        "com3",
        "Lpt5",
        "NUL.txt",
        "con.a.b",
        "COM1.shp",
        "CON .",
        "nul...",
        "01_Data/CON",
        "01_Data/NUL.txt",
        r"01_Data\aux\sub",
        "01_Data/CON /sub",
        "01_Vector.",
        "01_Vector ",
        "COM\u{00B9}",
        "COM\u{00B2}",
        "COM\u{00B3}",
        "LPT\u{00B9}",
        "LPT\u{00B2}",
        "LPT\u{00B3}",
    ];

    for target in bad_targets {
        let (ok, stderr, source_intact) = run_organize_with_vector_folder(target);
        assert!(
            !ok,
            "L6: organize must refuse [folders] target {target:?}, but it succeeded"
        );
        assert!(
            source_intact,
            "L6: source shapefile must remain untouched for target {target:?}"
        );
        assert!(
            !stderr.trim().is_empty(),
            "L6: expected diagnostic message on stderr for target {target:?}"
        );
    }
}

#[test]
fn organize_allows_safe_lookalike_folder_names_l6() {
    // Valid names that look similar to reserved device names or start with a leading dot.
    let good_targets = [
        "01_Vector",
        "01_Data/Vector",
        "CONSOLE",
        "NULL",
        "AUXILIARY",
        "COM0",
        "COM10",
        "LPT0",
        "LPT10",
        "CON1",
        ".hidden_vector",
    ];

    for target in good_targets {
        let (ok, stderr, source_intact) = run_organize_with_vector_folder(target);
        assert!(
            ok,
            "L6: valid [folders] target {target:?} was wrongly refused; stderr: {stderr}"
        );
        assert!(source_intact);
    }
}
