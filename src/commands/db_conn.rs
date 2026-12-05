//! PostGIS connection details that must not reach a child's argv (audit S9).

use anyhow::{bail, Result};
use std::process::Command;

/// A `PG:` connection for GDAL: the DSN without its password (safe for argv and logs), and
/// the password, which libpq reads from PGPASSWORD in the child's environment.
pub struct PgTarget {
    pub dsn: String,
    password: Option<String>,
}

impl PgTarget {
    pub fn parse(raw: &str) -> Result<Self> {
        let full = super::db::normalize_pg_dsn(raw)?;
        let (dsn, password) = split_pg_password(&full);
        Ok(Self { dsn, password })
    }

    /// Hand the password to a GDAL child through its environment, never its arguments.
    pub fn apply(&self, cmd: &mut Command) {
        if let Some(p) = &self.password {
            cmd.env("PGPASSWORD", p);
        }
    }
}

/// `PG:` DSN without `password=...`, and that password unquoted.
fn split_pg_password(pg_dsn: &str) -> (String, Option<String>) {
    let rest = pg_dsn.strip_prefix("PG:").unwrap_or(pg_dsn);
    let mut kept = Vec::new();
    let mut password = None;
    for (key, raw, value) in pg_params(rest) {
        if key.eq_ignore_ascii_case("password") {
            password = Some(value);
        } else {
            kept.push(raw);
        }
    }
    (format!("PG:{}", kept.join(" ")), password)
}

/// `key=value` items of a libpq connection string: (key, item as written, unquoted value).
/// Values may be 'single-quoted' with backslash escapes, as libpq allows.
fn pg_params(s: &str) -> Vec<(String, String, String)> {
    let c: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        while i < c.len() && c[i].is_whitespace() {
            i += 1;
        }
        if i >= c.len() {
            break;
        }
        let start = i;
        while i < c.len() && c[i] != '=' && !c[i].is_whitespace() {
            i += 1;
        }
        let key: String = c[start..i].iter().collect();
        let mut value = String::new();
        if i < c.len() && c[i] == '=' {
            i += 1;
            i = read_pg_value(&c, i, &mut value);
        }
        out.push((key, c[start..i].iter().collect(), value));
    }
    out
}

/// Reads one value starting at `i` into `value`; returns the index just past it.
fn read_pg_value(c: &[char], mut i: usize, value: &mut String) -> usize {
    let quoted = i < c.len() && c[i] == '\'';
    if quoted {
        i += 1;
    }
    while i < c.len() {
        let ch = c[i];
        if (quoted && ch == '\'') || (!quoted && ch.is_whitespace()) {
            break;
        }
        if ch == '\\' && i + 1 < c.len() {
            i += 1;
        }
        value.push(c[i]);
        i += 1;
    }
    if quoted && i < c.len() {
        i += 1; // closing quote
    }
    i
}

/// `%XX` escapes of a URI component (RFC 3986), e.g. `p%40ss` -> `p@ss`. A `%` not
/// followed by two hex digits is kept as written.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 1..i + 3)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit));
        if let (b'%', Some(h)) = (b[i], hex) {
            // Two ASCII hex digits always parse.
            let v = u8::from_str_radix(std::str::from_utf8(h).unwrap_or("00"), 16).unwrap_or(0);
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Audit S9: a `--where` filter needs neither a second statement nor a comment.
pub fn validate_where(w: &str) -> Result<&str> {
    for bad in [";", "--", "/*"] {
        if w.contains(bad) {
            bail!(
                "--where must be a single filter expression: '{bad}' is not allowed \
                 (it could start another SQL statement or comment out the rest)."
            );
        }
    }
    Ok(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_password_leaves_the_dsn_and_is_decoded() {
        let t = PgTarget::parse("postgresql://u:p%40ss%20w@h:5432/db").unwrap();
        assert_eq!(t.password.as_deref(), Some("p@ss w"));
        assert!(!t.dsn.contains("password"), "{}", t.dsn);
        assert!(
            t.dsn.contains("host=h") && t.dsn.contains("user=u"),
            "{}",
            t.dsn
        );
    }

    #[test]
    fn quoted_pg_password_is_unescaped() {
        let (dsn, pw) = split_pg_password(r"PG:host=h password='it\'s secret' dbname=g");
        assert_eq!(pw.as_deref(), Some("it's secret"));
        assert_eq!(dsn, "PG:host=h dbname=g");
    }

    #[test]
    fn dsn_without_password_is_unchanged() {
        let (dsn, pw) = split_pg_password("PG:host=h dbname=g user=u");
        assert_eq!(pw, None);
        assert_eq!(dsn, "PG:host=h dbname=g user=u");
    }

    #[test]
    fn password_reaches_the_child_environment_only() {
        let t = PgTarget::parse("PG:host=h dbname=g password=s3cret").unwrap();
        let mut cmd = Command::new("ogrinfo");
        cmd.arg(&t.dsn);
        t.apply(&mut cmd);
        assert!(cmd
            .get_args()
            .all(|a| !a.to_string_lossy().contains("s3cret")));
        let env: Vec<_> = cmd.get_envs().collect();
        assert!(env
            .iter()
            .any(|(k, v)| *k == "PGPASSWORD" && v.is_some_and(|v| v == "s3cret")));
    }

    #[test]
    fn percent_decode_cases() {
        assert_eq!(percent_decode("a%40b"), "a@b");
        assert_eq!(percent_decode("a%2Fb"), "a/b");
        assert_eq!(percent_decode("100%zz"), "100%zz");
        assert_eq!(percent_decode("end%4"), "end%4");
    }

    #[test]
    fn where_refuses_statements_and_comments() {
        for bad in ["1=1; DROP TABLE x", "a = 1 -- x", "a = 1 /* x */"] {
            assert!(validate_where(bad).is_err(), "{bad}");
        }
        assert!(validate_where("kode = 'A' AND luas_ha > 10").is_ok());
    }
}
