//! Appends numeric columns to an existing dBase III `.dbf`, keeping every original byte of the
//! header fields and records (order, types, widths, code page, deleted records).

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;

const DESCRIPTOR_LEN: usize = 32;
const HEADER_FIXED_LEN: usize = 32;
const HEADER_END: u8 = 0x0D;
const FILE_END: u8 = 0x1A;
const DBASE3: u8 = 0x03;
const MAX_NAME_LEN: usize = 10;
/// Width and decimals of every appended column (type N).
pub const NUM_WIDTH: u8 = 16;
pub const NUM_DECIMALS: u8 = 6;

/// One column to append: its name and one value per physical record (None writes a blank).
pub struct NumColumn<'a> {
    pub name: &'a str,
    pub values: &'a [Option<f64>],
}

fn u16_at(b: &[u8], off: usize) -> usize {
    u16::from_le_bytes([b[off], b[off + 1]]) as usize
}

/// Existing column names of a dBase III table (upper case).
fn column_names(data: &[u8], n_fields: usize) -> Vec<String> {
    (0..n_fields)
        .map(|i| {
            let d = &data[HEADER_FIXED_LEN + i * DESCRIPTOR_LEN..][..MAX_NAME_LEN + 1];
            let end = d.iter().position(|&c| c == 0).unwrap_or(MAX_NAME_LEN);
            String::from_utf8_lossy(&d[..end])
                .trim()
                .to_ascii_uppercase()
        })
        .collect()
}

fn descriptor(name: &str) -> [u8; DESCRIPTOR_LEN] {
    let mut d = [0u8; DESCRIPTOR_LEN];
    d[..name.len()].copy_from_slice(name.as_bytes());
    d[11] = b'N';
    d[16] = NUM_WIDTH;
    d[17] = NUM_DECIMALS;
    d
}

fn cell(v: Option<f64>) -> Vec<u8> {
    let w = NUM_WIDTH as usize;
    match v {
        Some(x) => format!("{x:>w$.prec$}", prec = NUM_DECIMALS as usize).into_bytes(),
        None => vec![b' '; w],
    }
}

/// Writes `dst` = `src` with `cols` appended. Refuses dBase variants other than III, a column
/// name that already exists or is not 1-10 ASCII characters, and value counts that differ
/// from the record count.
pub fn append_numeric_columns(src: &Path, dst: &Path, cols: &[NumColumn]) -> Result<()> {
    let data = fs::read(src).with_context(|| format!("Cannot read {}", src.display()))?;
    if data.len() < HEADER_FIXED_LEN || data[0] != DBASE3 {
        bail!(
            "{} is not a dBase III table (the attribute table of a shapefile).",
            src.display()
        );
    }
    let n_records = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let header_len = u16_at(&data, 8);
    let record_len = u16_at(&data, 10);
    let n_fields = (header_len.saturating_sub(HEADER_FIXED_LEN + 1)) / DESCRIPTOR_LEN;
    let records_end = header_len + n_records * record_len;
    if header_len != HEADER_FIXED_LEN + n_fields * DESCRIPTOR_LEN + 1
        || data.get(header_len - 1) != Some(&HEADER_END)
        || data.len() < records_end
    {
        bail!("{} has a damaged or non-standard header.", src.display());
    }
    let existing = column_names(&data, n_fields);
    for c in cols {
        let up = c.name.to_ascii_uppercase();
        if c.name.is_empty() || c.name.len() > MAX_NAME_LEN || !c.name.is_ascii() {
            bail!("Column name '{}' must be 1-10 ASCII characters.", c.name);
        }
        if existing.contains(&up) {
            bail!(
                "{} already has a column {}; rename or remove it first.",
                src.display(),
                c.name
            );
        }
        if c.values.len() != n_records {
            bail!(
                "{} values for {} records in column {}.",
                c.values.len(),
                n_records,
                c.name
            );
        }
    }
    let new_header_len = header_len + cols.len() * DESCRIPTOR_LEN;
    let new_record_len = record_len + cols.len() * NUM_WIDTH as usize;
    if new_header_len > u16::MAX as usize || new_record_len > u16::MAX as usize {
        bail!("{}: too many columns to append.", src.display());
    }
    let mut out = Vec::with_capacity(new_header_len + n_records * new_record_len + 1);
    out.extend_from_slice(&data[..header_len - 1]);
    out[8..10].copy_from_slice(&(new_header_len as u16).to_le_bytes());
    out[10..12].copy_from_slice(&(new_record_len as u16).to_le_bytes());
    for c in cols {
        out.extend_from_slice(&descriptor(c.name));
    }
    out.push(HEADER_END);
    for i in 0..n_records {
        let start = header_len + i * record_len;
        out.extend_from_slice(&data[start..start + record_len]);
        for c in cols {
            out.extend_from_slice(&cell(c.values[i]));
        }
    }
    out.push(FILE_END);
    fs::write(dst, out).with_context(|| format!("Cannot write {}", dst.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Map, Value};

    #[test]
    fn appends_after_original_columns_and_keeps_deleted_records() {
        let dir = tempfile::tempdir().unwrap();
        let shp = dir.path().join("tanah.shp");
        let rows: Vec<Map<String, Value>> = [
            json!({"NAMA": "Andosol", "SAND": 30}),
            json!({"NAMA": "Latosol", "SAND": 20}),
        ]
        .into_iter()
        .map(|v| v.as_object().unwrap().clone())
        .collect();
        crate::gis::shp::write_dbf(&shp, &rows).unwrap();
        let src = shp.with_extension("dbf");
        // mark the second record deleted, as an editor would
        let mut bytes = fs::read(&src).unwrap();
        let hl = u16_at(&bytes, 8);
        let rl = u16_at(&bytes, 10);
        bytes[hl + rl] = b'*';
        fs::write(&src, &bytes).unwrap();

        let dst = dir.path().join("out.dbf");
        let k = [Some(0.268267), None];
        append_numeric_columns(
            &src,
            &dst,
            &[NumColumn {
                name: "K_US",
                values: &k,
            }],
        )
        .unwrap();
        let recs = crate::gis::shp::read_dbf_records_indexed(&dst).unwrap();
        assert_eq!(recs.len(), 2);
        let first = recs[0].as_ref().unwrap();
        assert_eq!(first["NAMA"], json!("Andosol"));
        assert_eq!(first["SAND"], json!(30));
        assert!((first["K_US"].as_f64().unwrap() - 0.268267).abs() < 1e-9);
        assert!(recs[1].is_none(), "deleted record stays deleted");
        let out = fs::read(&dst).unwrap();
        assert_eq!(
            &out[hl + 32..hl + 32 + rl],
            &bytes[hl..hl + rl],
            "record bytes kept"
        );
        assert_eq!(*out.last().unwrap(), FILE_END);
    }

    #[test]
    fn refuses_an_existing_column_and_a_wrong_count() {
        let dir = tempfile::tempdir().unwrap();
        let shp = dir.path().join("t.shp");
        let rows = vec![json!({"K_US": 0.1}).as_object().unwrap().clone()];
        crate::gis::shp::write_dbf(&shp, &rows).unwrap();
        let src = shp.with_extension("dbf");
        let dst = dir.path().join("o.dbf");
        let e = append_numeric_columns(
            &src,
            &dst,
            &[NumColumn {
                name: "k_us",
                values: &[Some(1.0)],
            }],
        );
        assert!(e.unwrap_err().to_string().contains("already has a column"));
        let e = append_numeric_columns(
            &src,
            &dst,
            &[NumColumn {
                name: "K_SI",
                values: &[],
            }],
        );
        assert!(e
            .unwrap_err()
            .to_string()
            .contains("0 values for 1 records"));
    }
}
