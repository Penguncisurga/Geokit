use anyhow::{bail, Context, Result};
use colored::Colorize;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::commands::fetch::curl_download;

const DEFAULT_LATEST_API_URL: &str =
    "https://api.github.com/repos/Penguncisurga/Geokit/releases/latest";
const DEFAULT_TAG_API_BASE: &str =
    "https://api.github.com/repos/Penguncisurga/Geokit/releases/tags";
const DEFAULT_LATEST_REDIRECT_URL: &str = "https://github.com/Penguncisurga/Geokit/releases/latest";
const DEFAULT_RELEASE_DOWNLOAD_BASE: &str =
    "https://github.com/Penguncisurga/Geokit/releases/download";

pub fn current_platform_asset() -> Result<&'static str> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Ok("geokit-windows-x86_64.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Ok("geokit-linux-x86_64")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Ok("geokit-macos-arm64")
    } else {
        bail!(
            "No prebuilt release asset configured for this OS/architecture ({}/{}). Build from source with `cargo install --path .`.",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    }
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let main_part = clean.split('-').next()?;
    let mut parts = main_part.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => current.trim().trim_start_matches('v') != latest.trim().trim_start_matches('v'),
    }
}

pub fn extract_expected_sha256(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(fname) = parts.next() else {
            continue;
        };
        let clean_name = fname.trim_start_matches('*');
        if clean_name == asset_name
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Pure-Rust FIPS 180-4 SHA-256 implementation (zero external crate dependencies).
pub fn sha256_bytes(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().enumerate().take(16) {
            let j = i * 4;
            *word = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        hex.push_str(&format!("{word:08x}"));
    }
    hex
}

fn sha256_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
    Ok(sha256_bytes(&bytes))
}

fn curl_get_github_json(url: &str) -> Result<Value> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsSL",
        "--noproxy",
        "127.0.0.1,localhost",
        "-A",
        &format!(
            "geokit-updater/{} (+https://github.com/Penguncisurga/Geokit)",
            env!("CARGO_PKG_VERSION")
        ),
        "-H",
        "Accept: application/vnd.github+json",
    ]);
    if let Some(tok) = std::env::var("GITHUB_TOKEN")
        .or_else(|_| std::env::var("GH_TOKEN"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cmd.args(["-H", &format!("Authorization: Bearer {tok}")]);
    }
    let out = cmd
        .args(["--connect-timeout", "15", "--max-time", "30", "--", url])
        .output()
        .context("Failed to execute `curl`. Ensure curl is available on PATH.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("GitHub Releases API request to {url} failed: {err}");
    }
    let v: Value =
        serde_json::from_slice(&out.stdout).context("Invalid JSON from GitHub Releases API")?;
    Ok(v)
}

pub fn parse_tag_from_redirect_url(effective_url: &str) -> Option<String> {
    let clean = effective_url
        .trim()
        .split('?')
        .next()?
        .trim_end_matches('/');
    let idx = clean.rfind("/releases/tag/")?;
    let tag = &clean[idx + "/releases/tag/".len()..];
    if tag.is_empty() || tag.contains('/') {
        None
    } else {
        Some(tag.to_string())
    }
}

/// Zero-rate-limit fallback: resolves `https://github.com/.../releases/latest` HTTP redirect
/// to the latest tag name without hitting api.github.com's 60 req/hr unauthenticated limit.
fn resolve_latest_tag_via_redirect() -> Result<(String, String)> {
    let redir_url = std::env::var("GEOKIT_UPDATE_REDIRECT_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_LATEST_REDIRECT_URL.to_string());
    let out = Command::new("curl")
        .args([
            "-fsSLI",
            "-A",
            &format!(
                "geokit-updater/{} (+https://github.com/Penguncisurga/Geokit)",
                env!("CARGO_PKG_VERSION")
            ),
            "--connect-timeout",
            "15",
            "--max-time",
            "30",
            "-o",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "-w",
            "%{url_effective}",
            "--",
            &redir_url,
        ])
        .output()
        .context("Failed to execute `curl` for GitHub redirect fallback.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("GitHub redirect check ({redir_url}) failed: {err}");
    }
    let eff = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let tag = parse_tag_from_redirect_url(&eff)
        .with_context(|| format!("Could not extract release tag from redirect URL: '{eff}'"))?;
    Ok((tag, eff))
}

fn find_asset_url(release: &Value, asset_name: &str) -> Option<String> {
    release
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|item| {
                if item.get("name").and_then(|n| n.as_str()) == Some(asset_name) {
                    item.get("browser_download_url")
                        .and_then(|u| u.as_str())
                        .map(|s| s.to_string())
                } else {
                    None
                }
            })
        })
}

struct ResolvedRelease {
    tag_name: String,
    html_url: String,
    asset_url: Option<String>,
    sums_url: Option<String>,
}

fn resolve_release(target_version: Option<&str>, asset_name: &str) -> Result<ResolvedRelease> {
    let custom_api = std::env::var("GEOKIT_UPDATE_API_URL")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let api_url = if let Some(tag) = target_version {
        let clean_tag = if tag.starts_with('v') {
            tag.to_string()
        } else {
            format!("v{tag}")
        };
        let base = std::env::var("GEOKIT_UPDATE_TAG_API_BASE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_TAG_API_BASE.to_string());
        format!("{}/{clean_tag}", base.trim_end_matches('/'))
    } else {
        custom_api
            .clone()
            .unwrap_or_else(|| DEFAULT_LATEST_API_URL.to_string())
    };

    match curl_get_github_json(&api_url) {
        Ok(release) => {
            let tag_name = release
                .get("tag_name")
                .and_then(|v| v.as_str())
                .context("GitHub release JSON missing 'tag_name'")?
                .to_string();
            let html_url = release
                .get("html_url")
                .and_then(|v| v.as_str())
                .unwrap_or("https://github.com/Penguncisurga/Geokit/releases")
                .to_string();
            let asset_url = find_asset_url(&release, asset_name);
            let sums_url = find_asset_url(&release, "SHA256SUMS.txt");
            Ok(ResolvedRelease {
                tag_name,
                html_url,
                asset_url,
                sums_url,
            })
        }
        Err(api_err) => {
            // If an explicit mock API URL was configured (tests), propagate error directly
            if custom_api.is_some() {
                return Err(api_err);
            }
            // Fallback without api.github.com 60 req/hr rate limit
            let (tag_name, html_url) = if let Some(tag) = target_version {
                let t = if tag.starts_with('v') {
                    tag.to_string()
                } else {
                    format!("v{tag}")
                };
                (
                    t.clone(),
                    format!("https://github.com/Penguncisurga/Geokit/releases/tag/{t}"),
                )
            } else {
                resolve_latest_tag_via_redirect().with_context(|| {
                    format!("GitHub API failed ({api_err}) and web redirect fallback also failed")
                })?
            };
            let dl_base = DEFAULT_RELEASE_DOWNLOAD_BASE;
            Ok(ResolvedRelease {
                asset_url: Some(format!("{dl_base}/{tag_name}/{asset_name}")),
                sums_url: Some(format!("{dl_base}/{tag_name}/SHA256SUMS.txt")),
                tag_name,
                html_url,
            })
        }
    }
}

pub fn run(
    check_only: bool,
    target_version: Option<&str>,
    force: bool,
    json_out: bool,
) -> Result<()> {
    let current = env!("CARGO_PKG_VERSION");
    let asset_name = current_platform_asset()?;
    let rel = resolve_release(target_version, asset_name)?;
    let latest_tag = rel.tag_name.as_str();
    let html_url = rel.html_url.as_str();
    let update_available = is_newer_version(current, latest_tag);
    let asset_url = rel.asset_url;
    let sums_url = rel.sums_url;

    if check_only {
        let report = json!({
            "ok": true,
            "current_version": format!("v{current}"),
            "latest_version": latest_tag,
            "update_available": update_available,
            "platform_asset": asset_name,
            "asset_available": asset_url.is_some(),
            "release_url": html_url,
        });
        if json_out {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else if update_available {
            println!(
                "{} Update available: v{current} -> {} ({html_url})",
                "[update]".cyan().bold(),
                latest_tag.green().bold()
            );
            println!("Run `geokit update` to download, verify SHA-256, and install automatically.");
        } else {
            println!(
                "{} GeoKit v{current} is already up to date (latest: {latest_tag}).",
                "[OK]".green().bold()
            );
        }
        return Ok(());
    }

    if !update_available && target_version.is_none() && !force {
        let report = json!({
            "ok": true,
            "updated": false,
            "current_version": format!("v{current}"),
            "latest_version": latest_tag,
            "message": "Already up to date",
        });
        if json_out {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            println!(
                "{} GeoKit v{current} is already up to date (latest: {latest_tag}). Pass --force to reinstall.",
                "[OK]".green().bold()
            );
        }
        return Ok(());
    }

    let Some(dl_url) = asset_url else {
        bail!(
            "Release {latest_tag} does not include asset '{asset_name}'. Check {html_url} (CI build may still be running)."
        );
    };

    let current_exe =
        std::env::current_exe().context("Cannot determine current geokit executable path")?;
    let exe_dir = current_exe
        .parent()
        .context("Cannot determine executable directory")?;
    let new_bin = exe_dir.join(format!(
        "{}.new",
        current_exe
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("geokit")
    ));
    let old_bin = exe_dir.join(format!(
        "{}.old",
        current_exe
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("geokit")
    ));
    let sums_file = exe_dir.join("SHA256SUMS.txt.tmp");

    let _ = fs::remove_file(&old_bin);
    let _ = fs::remove_file(&new_bin);
    let _ = fs::remove_file(&sums_file);

    if !json_out {
        println!(
            "{} Downloading {} ({})...",
            "[update]".cyan().bold(),
            latest_tag,
            asset_name
        );
    }
    curl_download(&dl_url, &new_bin)?;

    let actual_sha = sha256_file(&new_bin)?;
    let mut checksum_verified = false;
    if let Some(ref su) = sums_url {
        if curl_download(su, &sums_file).is_ok() {
            let sums_txt = fs::read_to_string(&sums_file).unwrap_or_default();
            let _ = fs::remove_file(&sums_file);
            if let Some(expected_sha) = extract_expected_sha256(&sums_txt, asset_name) {
                if actual_sha != expected_sha {
                    let _ = fs::remove_file(&new_bin);
                    bail!(
                        "SHA-256 verification FAILED for {asset_name}!\nExpected: {expected_sha}\nActual:   {actual_sha}\nAborted update and deleted downloaded binary."
                    );
                }
                checksum_verified = true;
            }
        }
    }

    // Stop any running warm ArcPy daemons best-effort before replacing binary
    let _ = Command::new(&current_exe).args(["daemon", "stop"]).output();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&new_bin)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&new_bin, perms)?;
        fs::rename(&new_bin, &current_exe).with_context(|| {
            format!(
                "Failed to replace {} with downloaded update",
                current_exe.display()
            )
        })?;
    }

    #[cfg(windows)]
    {
        // Windows permits renaming a running .exe, then moving the verified replacement into place
        fs::rename(&current_exe, &old_bin).with_context(|| {
            format!(
                "Failed to stage current executable {} for replacement (check write permissions).",
                current_exe.display()
            )
        })?;
        if let Err(e) = fs::rename(&new_bin, &current_exe) {
            let _ = fs::rename(&old_bin, &current_exe);
            return Err(e)
                .context("Failed to install new executable; rolled back previous binary.");
        }
    }

    let report = json!({
        "ok": true,
        "updated": true,
        "previous_version": format!("v{current}"),
        "installed_version": latest_tag,
        "path": current_exe.to_string_lossy(),
        "sha256": actual_sha,
        "checksum_verified": checksum_verified,
        "release_url": html_url,
    });
    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "{} Updated GeoKit: v{current} -> {} (SHA-256 {}: {})",
            "[OK]".green().bold(),
            latest_tag.green().bold(),
            if checksum_verified {
                "verified"
            } else {
                "computed"
            },
            actual_sha
        );
        println!(
            "Tip: If you use ArcMap 10.x, close ArcMap and run `geokit live install-addin` to refresh the Add-In."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sha256_nist_vectors_and_semver_comparison() {
        // Official NIST FIPS 180-4 SHA-256 test vectors
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );

        assert!(is_newer_version("2.12.0", "v2.13.0"));
        assert!(is_newer_version("2.9.0", "v2.10.0"));
        assert!(!is_newer_version("2.13.0", "v2.13.0"));
        assert!(!is_newer_version("2.13.0", "v2.12.9"));

        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  geokit-windows-x86_64.exe\n\
                    e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  geokit-linux-x86_64\n";
        assert_eq!(
            extract_expected_sha256(sums, "geokit-windows-x86_64.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(extract_expected_sha256(sums, "missing.exe").is_none());

        assert_eq!(
            parse_tag_from_redirect_url(
                "https://github.com/Penguncisurga/Geokit/releases/tag/v2.14.0"
            )
            .as_deref(),
            Some("v2.14.0")
        );
        assert_eq!(
            parse_tag_from_redirect_url(
                "https://github.com/Penguncisurga/Geokit/releases/tag/v2.14.0/?ref=x"
            )
            .as_deref(),
            Some("v2.14.0")
        );
        assert!(
            parse_tag_from_redirect_url("https://github.com/Penguncisurga/Geokit/releases")
                .is_none()
        );
    }
}
