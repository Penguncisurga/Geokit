//! MRRpy idea M2: inputs are checked in Rust before the ArcGIS runner is started. A fake
//! propy.bat stands in for ArcGIS Pro and only says that it was reached (Windows only).
#![cfg(windows)]

use std::fs;
use std::process::Command;
use tempfile::tempdir;

#[test]
fn interpolate_refuses_a_missing_mask_before_arcgis_starts() {
    let dir = tempdir().unwrap();
    let propy = dir.path().join("fake_propy.bat");
    fs::write(&propy, "@echo RUNNER_REACHED\r\n@exit /b 1\r\n").unwrap();
    let points = dir.path().join("titik.shp");
    fs::write(&points, b"").unwrap();
    let mask = dir.path().join("tidak_ada.shp");
    let out = Command::new(env!("CARGO_BIN_EXE_geokit"))
        .env_remove("GEOKIT_WORKSPACE_ROOT")
        .env("GEOKIT_PROPY", &propy)
        .env("GEOKIT_ENGINE", "arcgis")
        .args(["raster", "interpolate"])
        .arg(&points)
        .args(["--field", "CH"])
        .arg("--out")
        .arg(dir.path().join("ch.tif"))
        .arg("--mask")
        .arg(&mask)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{text}");
    assert!(
        !text.contains("RUNNER_REACHED"),
        "ArcGIS was started: {text}"
    );
    assert!(
        text.contains("Mask") && text.contains("tidak_ada.shp"),
        "{text}"
    );
}
