//! Monthly CSV reader for `geokit hydro water-balance`.

use anyhow::{bail, Result};

use super::water_balance::MonthInput;

/// Column names used to read the monthly CSV.
#[derive(Debug, Clone)]
pub struct Columns {
    pub month: String,
    pub rain: String,
    pub pet: String,
    pub days: String,
}

pub(crate) fn split_row(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        if in_q {
            if c == '"' {
                if it.peek() == Some(&'"') {
                    it.next();
                    cur.push('"');
                } else {
                    in_q = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.trim().is_empty() {
            in_q = true;
        } else if c == delim {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).collect()
}

pub(crate) fn parse_num(raw: &str, decimal_comma: bool, line: usize, col: &str) -> Result<f64> {
    let s = if decimal_comma {
        raw.replace(',', ".")
    } else {
        raw.to_string()
    };
    match s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => bail!("CSV line {line}, column {col}: '{raw}' is not a number."),
    }
}

pub fn parse_monthly_csv(text: &str, cols: &Columns) -> Result<Vec<MonthInput>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The monthly CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let decimal_comma = delim == ';';
    let header = split_row(header_line, delim);
    let find = |name: &str| {
        header
            .iter()
            .position(|h| h.eq_ignore_ascii_case(name.trim()))
    };
    let need = |name: &str, flag: &str| {
        find(name).ok_or_else(|| {
            anyhow::anyhow!(
                "Column '{name}' not found in the CSV header ({}). Rename it or pass {flag}.",
                header.join(", ")
            )
        })
    };
    let month_idx = find(&cols.month).or_else(|| find("DATE"));
    let Some(month_idx) = month_idx else {
        bail!(
            "Column '{}' (or DATE) not found in the CSV header ({}). Rename it or pass --col-month.",
            cols.month,
            header.join(", ")
        );
    };
    let rain_idx = need(&cols.rain, "--col-rain")?;
    let pet_idx = need(&cols.pet, "--col-pet")?;
    let rd_idx = find(&cols.days);
    let dim_idx = find("DAYS_IN_MONTH");

    let mut out = Vec::new();
    for (i, line) in lines {
        let line_no = i + 1;
        let cells = split_row(line, delim);
        let cell = |idx: usize| cells.get(idx).map(String::as_str).unwrap_or("");
        let label = cell(month_idx).to_string();
        let p_mm = parse_num(cell(rain_idx), decimal_comma, line_no, &cols.rain)?;
        let pet_mm = parse_num(cell(pet_idx), decimal_comma, line_no, &cols.pet)?;
        let rain_days = match rd_idx.map(cell) {
            Some(raw) if !raw.is_empty() => {
                Some(parse_num(raw, decimal_comma, line_no, &cols.days)?)
            }
            _ => None,
        };
        let days = match dim_idx.map(cell) {
            Some(raw) if !raw.is_empty() => {
                Some(parse_num(raw, decimal_comma, line_no, "DAYS_IN_MONTH")?)
            }
            _ => days_from_label(&label),
        };
        out.push(MonthInput {
            label,
            days,
            p_mm,
            pet_mm,
            rain_days,
        });
    }
    if out.is_empty() {
        bail!("The monthly CSV has a header but no data rows.");
    }
    Ok(out)
}

const DAYS_NON_LEAP: [f64; 12] = [
    31.0, 28.0, 31.0, 30.0, 31.0, 30.0, 31.0, 31.0, 30.0, 31.0, 30.0, 31.0,
];

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in a month from a label such as `2020-02`, `2021-03-15`, `3`, `Mar` or `Maret`.
/// Labels without a year use the non-leap calendar.
pub fn days_from_label(label: &str) -> Option<f64> {
    let (year, month) = year_month_from_label(label)?;
    Some(if month == 2 && year.is_some_and(is_leap) {
        29.0
    } else {
        DAYS_NON_LEAP[month - 1]
    })
}

/// Calendar month (1-12) of a label such as `2020-02`, `3`, `Mar` or `Maret`.
pub fn month_from_label(label: &str) -> Option<usize> {
    year_month_from_label(label).map(|(_, m)| m)
}

fn year_month_from_label(label: &str) -> Option<(Option<i32>, usize)> {
    let s = label.trim();
    // YYYY-MM or YYYY/MM, optionally followed by a day.
    let b = s.as_bytes();
    if b.len() >= 6 && b[..4].iter().all(u8::is_ascii_digit) && (b[4] == b'-' || b[4] == b'/') {
        let year: i32 = s[..4].parse().ok()?;
        let rest = &s[5..];
        let mm: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let month: usize = mm.parse().ok()?;
        if !(1..=12).contains(&month) {
            return None;
        }
        return Some((Some(year), month));
    }
    if let Ok(month) = s.parse::<usize>() {
        return (1..=12).contains(&month).then_some((None, month));
    }
    let word: String = s
        .chars()
        .take_while(|c| c.is_alphabetic())
        .collect::<String>()
        .to_lowercase();
    let prefix: String = word.chars().take(3).collect();
    let month = match prefix.as_str() {
        "jan" => 1,
        "feb" | "peb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" | "mei" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" | "agu" | "ags" => 8,
        "sep" => 9,
        "oct" | "okt" => 10,
        "nov" | "nop" => 11,
        "dec" | "des" => 12,
        _ => return None,
    };
    Some((None, month))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Columns {
        Columns {
            month: "MONTH".into(),
            rain: "P_MM".into(),
            pet: "PET_MM".into(),
            days: "RAIN_DAYS".into(),
        }
    }

    #[test]
    fn csv_comma_and_semicolon_with_decimal_comma() {
        let comma = "MONTH,P_MM,PET_MM,RAIN_DAYS\nJan,300,120,18\n2020-02,40.5,150,4\n";
        let rows = parse_monthly_csv(comma, &cols()).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].days, Some(31.0));
        assert_eq!(rows[1].days, Some(29.0), "2020 is a leap year");
        assert_eq!(rows[1].p_mm, 40.5);
        assert_eq!(rows[1].rain_days, Some(4.0));

        // Excel (Indonesian locale): ';' separator and ',' decimals, lower-case headers.
        let semi = "month;p_mm;pet_mm;rain_days\nFebruari;300,5;120;18\n";
        let rows = parse_monthly_csv(semi, &cols()).unwrap();
        assert_eq!(rows[0].p_mm, 300.5);
        assert_eq!(rows[0].days, Some(28.0));

        // DATE column instead of MONTH, DAYS_IN_MONTH overrides the calendar, RAIN_DAYS optional.
        let date = "DATE,P_MM,PET_MM,DAYS_IN_MONTH\n2021-03-01,10,20,15\n";
        let rows = parse_monthly_csv(date, &cols()).unwrap();
        assert_eq!(rows[0].label, "2021-03-01");
        assert_eq!(rows[0].days, Some(15.0));
        assert_eq!(rows[0].rain_days, None);
    }

    #[test]
    fn csv_errors_name_the_problem() {
        let missing = "MONTH,P_MM\nJan,300\n";
        let err = parse_monthly_csv(missing, &cols()).unwrap_err().to_string();
        assert!(err.contains("PET_MM"), "{err}");
        let bad_num = "MONTH,P_MM,PET_MM\nJan,abc,120\n";
        let err = parse_monthly_csv(bad_num, &cols()).unwrap_err().to_string();
        assert!(err.contains("abc") && err.contains("line 2"), "{err}");
        let empty = "MONTH,P_MM,PET_MM\n";
        assert!(parse_monthly_csv(empty, &cols()).is_err());
    }

    #[test]
    fn days_from_label_cases() {
        assert_eq!(days_from_label("2020-02"), Some(29.0));
        assert_eq!(days_from_label("2021-02-10"), Some(28.0));
        assert_eq!(days_from_label("1900-02"), Some(28.0));
        assert_eq!(days_from_label("2000-02"), Some(29.0));
        assert_eq!(days_from_label("4"), Some(30.0));
        assert_eq!(days_from_label("Mei"), Some(31.0));
        assert_eq!(days_from_label("agustus"), Some(31.0));
        assert_eq!(days_from_label("Okt (isi ulang)"), Some(31.0));
        assert_eq!(days_from_label("Dec"), Some(31.0));
        assert_eq!(days_from_label("13"), None);
        assert_eq!(days_from_label("Bulan X"), None);
        assert_eq!(month_from_label("1998-11"), Some(11));
        assert_eq!(month_from_label("Agustus"), Some(8));
        assert_eq!(month_from_label("12"), Some(12));
        assert_eq!(month_from_label("Bulan X"), None);
    }
}
