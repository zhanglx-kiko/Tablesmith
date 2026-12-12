use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

pub const EXCEL_MAX: f64 = 9.99999999999999e307;

pub const EXCEL_ERROR_CODES: &[&str] = &[
    "#NULL!",
    "#DIV/0!",
    "#VALUE!",
    "#REF!",
    "#NAME?",
    "#NUM!",
    "#N/A",
    "#GETTING_DATA",
    "#SPILL!",
    "#CALC!",
    "#FIELD!",
    "#BLOCKED!",
    "#CONNECT!",
    "#BUSY!",
    "#UNKNOWN!",
    "#DATA!",
];

pub fn is_excel_error(s: &str) -> bool {
    let t = s.trim();
    EXCEL_ERROR_CODES
        .iter()
        .any(|code| code.eq_ignore_ascii_case(t))
}

/// Exact lossless shortest decimal formatting of IEEE-754 `f64` matching RL-01 & JS `formatNumber`:
/// - `-0.0` normalizes to `"0"`
/// - Integer floats like `100.0` strip `.0` -> `"100"`
/// - Values with `|v| < 1e21` expand scientific notation to plain decimal (e.g. `1e-7` -> `"0.0000001"`,
///   `1e6` -> `"1000000"`), preserving bit-exact round-trip to `f64`.
/// - Values with `|v| >= 1e21` use compact `e+` notation.
pub fn format_f64_raw(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let mut buf = ryu::Buffer::new();
    let s = buf.format_finite(value);

    // Handle plain form without exponent: strip trailing ".0"
    if let Some(exp_pos) = s.find(['e', 'E']) {
        let abs = value.abs();
        let mantissa = &s[..exp_pos];
        let exp: i32 = s[exp_pos + 1..].parse().unwrap_or(0);
        if abs >= 1e21 {
            let clean_mantissa = mantissa.strip_suffix(".0").unwrap_or(mantissa);
            return if exp >= 0 {
                format!("{clean_mantissa}e+{exp}")
            } else {
                format!("{clean_mantissa}e{exp}")
            };
        }
        // Expand into exact plain decimal string
        let negative = mantissa.starts_with('-');
        let unsigned = mantissa.strip_prefix('-').unwrap_or(mantissa);
        let (digits, point) = if let Some(dot) = unsigned.find('.') {
            let mut d = String::with_capacity(unsigned.len() - 1);
            d.push_str(&unsigned[..dot]);
            d.push_str(&unsigned[dot + 1..]);
            (d, dot as i32)
        } else {
            (unsigned.to_string(), unsigned.len() as i32)
        };
        // Trim trailing zeros in mantissa fractional digits from ryu (e.g., "1.0" -> "1")
        let trimmed_digits = digits.trim_end_matches('0');
        let effective_digits = if trimmed_digits.is_empty() {
            "0"
        } else {
            trimmed_digits
        };
        let int_len = point + exp;
        let body = if int_len <= 0 {
            let zeros = "0".repeat((-int_len) as usize);
            format!("0.{zeros}{effective_digits}")
        } else if (int_len as usize) >= effective_digits.len() {
            let zeros = "0".repeat((int_len as usize) - effective_digits.len());
            format!("{effective_digits}{zeros}")
        } else {
            let split = int_len as usize;
            format!(
                "{}.{}",
                &effective_digits[..split],
                &effective_digits[split..]
            )
        };
        if negative { format!("-{body}") } else { body }
    } else if let Some(stripped) = s.strip_suffix(".0") {
        stripped.to_string()
    } else {
        s.to_string()
    }
}

/// Trim ASCII whitespace, full-width ideographic space `\u{3000}`, and NBSP `\u{00A0}`.
pub fn trim_cell_ws(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{3000}' || c == '\u{00A0}')
}

fn is_currency_char(c: char) -> bool {
    matches!(c, '$' | '¥' | '￥' | '€' | '£' | '₩' | '฿')
}

/// Check if an unsigned digit core (without sign, currency, parens, percent) represents a
/// valid grouped thousands or ungrouped number, and return `(clean_str, has_dot, has_exp, has_comma, int_digits_len)`.
fn parse_unsigned_number_core(core: &str) -> Option<(String, bool, bool, bool, usize)> {
    if core.is_empty() {
        return None;
    }
    let (mantissa, exp_part) = if let Some(pos) = core.find(['e', 'E']) {
        (&core[..pos], Some(&core[pos + 1..]))
    } else {
        (core, None)
    };

    if mantissa.is_empty() {
        return None;
    }

    let has_comma = mantissa.contains(',');
    let has_exp = exp_part.is_some();
    // SRS §5.5.1: scientific notation cannot mix with thousands commas.
    if has_comma && has_exp {
        return None;
    }

    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => {
            if f.contains('.') {
                return None;
            }
            (i, Some(f))
        }
        None => (mantissa, None),
    };

    if int_part.is_empty() && frac_part.is_none_or(str::is_empty) {
        return None;
    }

    let mut clean = String::with_capacity(core.len());
    if has_comma {
        // Strict 3-digit grouping: `^\d{1,3}(,\d{3})+$`
        let groups: Vec<&str> = int_part.split(',').collect();
        if groups.len() < 2 {
            return None;
        }
        if groups[0].is_empty()
            || groups[0].len() > 3
            || !groups[0].bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        clean.push_str(groups[0]);
        for g in &groups[1..] {
            if g.len() != 3 || !g.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            clean.push_str(g);
        }
    } else {
        if !int_part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        clean.push_str(int_part);
    }

    let int_digits_len = clean.trim_start_matches('0').len();

    if let Some(f) = frac_part {
        if !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if !f.is_empty() {
            clean.push('.');
            clean.push_str(f);
        }
    }

    if let Some(exp) = exp_part {
        if exp.is_empty() {
            return None;
        }
        let exp_digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        clean.push('e');
        clean.push_str(exp);
    }

    Some((
        clean,
        frac_part.is_some(),
        has_exp,
        has_comma,
        int_digits_len,
    ))
}

/// Unified financial numeric parser (`parseNumericCell` per SRS §5.5.1):
/// - Supports optional accounting parentheses `(1,234.50)`, single sign, single currency symbol
///   (`$` `¥` `￥` `€` `£` `₩` `฿`), strict 3-digit thousands commas, scientific notation (not mixed
///   with commas or `%`), and trailing `%` (divides by 100).
/// - RL-01 Guardrails:
///   1. Rejects multi-digit leading-zero integer codes like `"00892"` or `"+01234"` (allows `"0"` and `"0.25"`).
///   2. Rejects non-scientific integers > 15 digits (e.g. 16-digit card numbers, 18-digit IDs, 19-digit snowflake IDs).
///   3. Rejects NaN, Inf, or `|v| > 9.99999999999999e307`.
pub fn parse_numeric_cell(val: &str) -> Option<f64> {
    let mut s = trim_cell_ws(val);
    if s.is_empty() {
        return None;
    }

    let mut negative = false;
    let mut has_paren = false;
    if s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        has_paren = true;
        negative = true;
        s = trim_cell_ws(&s[1..s.len() - 1]);
        if s.is_empty() {
            return None;
        }
    }

    // Parse optional sign & optional single currency symbol in either order, with optional single space.
    let mut sign1: Option<char> = None;
    let mut sign2: Option<char> = None;
    let mut has_currency = false;

    if let Some(rest) = s.strip_prefix(['+', '-']) {
        sign1 = s.chars().next();
        s = rest.trim_start_matches(' ');
    }
    if let Some(first) = s.chars().next()
        && is_currency_char(first)
    {
        has_currency = true;
        s = s[first.len_utf8()..].trim_start_matches(' ');
    }
    if let Some(rest) = s.strip_prefix(['+', '-']) {
        sign2 = s.chars().next();
        s = rest;
    }

    if sign1.is_some() && sign2.is_some() {
        return None;
    }
    let sign = sign1.or(sign2);
    if has_paren && sign.is_some() {
        return None;
    }
    if sign == Some('-') {
        negative = !negative;
    }

    let mut is_percent = false;
    if let Some(before_pct) = s.strip_suffix('%') {
        is_percent = true;
        s = before_pct.trim_end_matches(' ');
    }

    let (clean, has_dot, has_exp, has_comma, int_sig_digits) = parse_unsigned_number_core(s)?;
    if is_percent && has_exp {
        return None;
    }

    // RL-01 exclusion 1: multi-digit leading-zero integer code (e.g. "00892", "01234").
    // Only applies when plain integer (no dot, no comma, no currency, no percent, no exp).
    if !has_dot
        && !has_comma
        && !has_currency
        && !is_percent
        && !has_exp
        && s.len() >= 2
        && s.starts_with('0')
    {
        return None;
    }

    // RL-01 exclusion 2: non-scientific integer > 15 digits (or integer part > 15 significant digits)
    // is an identifier (snowflake ID, card number), not an IEEE-754 quantity.
    if !has_exp && !has_dot && int_sig_digits > 15 {
        return None;
    }
    if !has_exp && int_sig_digits > 15 {
        return None;
    }

    let mut num: f64 = clean.parse().ok()?;
    if !num.is_finite() || num.abs() > EXCEL_MAX {
        return None;
    }
    if is_percent {
        num /= 100.0;
    }
    if negative {
        num = -num;
    }
    if num == 0.0 {
        num = 0.0; // normalize -0.0
    }
    Some(num)
}

/// Strict bare comparable number predicate (`isExactComparableNumber` per SDD §2.3):
/// `^[+-]?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$` with non-scientific integer <= 15 digits
/// and finite `|v| <= EXCEL_MAX`.
/// Distinguishes bare `1000` from formatted `1,000` or `10%`, equates `199` == `199.00`,
/// and protects leading-zero codes (`00892`) and >15-digit IDs as exact strings.
pub fn parse_exact_comparable_number(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if unsigned.is_empty() {
        return None;
    }
    let (mantissa, exp_part) = match unsigned.find(['e', 'E']) {
        Some(pos) => (&unsigned[..pos], Some(&unsigned[pos + 1..])),
        None => (unsigned, None),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => {
            if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (i, Some(f))
        }
        None => (mantissa, None),
    };
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Reject leading zero multi-digit integers (`00`, `012`)
    if int_part.len() > 1 && int_part.starts_with('0') {
        return None;
    }
    if let Some(exp) = exp_part {
        let ed = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if ed.is_empty() || !ed.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    } else {
        // Non-scientific integer > 15 significant digits -> identifier
        let sig_int = int_part.trim_start_matches('0').len();
        if sig_int > 15 || (frac_part.is_none() && int_part.len() > 15) {
            return None;
        }
    }

    let n: f64 = s.parse().ok()?;
    if !n.is_finite() || n.abs() > EXCEL_MAX {
        return None;
    }
    Some(if n == 0.0 { 0.0 } else { n })
}

/// Lossless numeric literal predicate (`isLosslessNumericLiteral` per SDD §4.5 & SRS §5.9.2):
/// True ONLY if `parse_exact_comparable_number(s)` succeeds AND `format_f64_raw(n) == s`.
/// Automatically excludes `"19.50"` (trailing zero), `"+123"`, `"-0"`, `"1.5E+02"`, `"00892"`,
/// and >15-digit integers, guaranteeing character-exact round-trips in `.xlsx` and `.json`.
pub fn parse_lossless_numeric_literal(s: &str) -> Option<f64> {
    let n = parse_exact_comparable_number(s)?;
    if format_f64_raw(n) == s {
        Some(n)
    } else {
        None
    }
}

/// Parse time suffix `HH:MM` or `HH:MM:SS` (optional fractional seconds).
fn parse_time_part(s: &str) -> Option<NaiveTime> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let h: u32 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let (sec, milli) = if parts.len() == 3 {
        let sp = parts[2].trim_end_matches('Z');
        if let Some((s_str, f_str)) = sp.split_once('.') {
            let s_val: u32 = s_str.parse().ok()?;
            let ms = if f_str.is_empty() {
                0
            } else {
                let padded: String = f_str.chars().take(3).collect();
                let mut v: u32 = padded.parse().ok()?;
                for _ in padded.len()..3 {
                    v *= 10;
                }
                v
            };
            (s_val, ms)
        } else {
            (sp.parse().ok()?, 0)
        }
    } else {
        (0, 0)
    };
    NaiveTime::from_hms_milli_opt(h, m, sec, milli)
}

/// Unified Gregorian date/datetime parser (`parseDateCell` per SRS §5.5.1):
/// Returns `(utc_millis, has_non_zero_time)`.
/// Supports:
/// - `YYYY-MM-DD`, `YYYY/M/D`, `YYYY.M.D`, `YYYY年M月D日` (+ optional `HH:MM` / `HH:MM:SS`)
/// - US slash `M/D/YYYY` (month 1..=12, day 1..=31, year 1900..=2150, + optional time)
/// - Compact 8-digit `YYYYMMDD` (year 1900..=2150, strict Gregorian validation)
///
/// Rejects invalid calendar dates like `2025-02-29` or `2024-13-01`.
pub fn parse_date_cell_with_time_flag(val: &str) -> Option<(i64, bool)> {
    let s = trim_cell_ws(val);
    if s.is_empty() {
        return None;
    }

    // Compact 8-digit YYYYMMDD
    if s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()) {
        let y: i32 = s[0..4].parse().ok()?;
        let mo: u32 = s[4..6].parse().ok()?;
        let d: u32 = s[6..8].parse().ok()?;
        if !(1900..=2150).contains(&y) {
            return None;
        }
        let date = NaiveDate::from_ymd_opt(y, mo, d)?;
        let dt = date.and_hms_opt(0, 0, 0)?;
        return Some((dt.and_utc().timestamp_millis(), false));
    }

    // Split date part and optional time part on space or 'T'
    let (date_str, time_str) = if let Some(idx) = s.find([' ', 'T']) {
        let dp = &s[..idx];
        let tp = s[idx + 1..].trim();
        (dp, if tp.is_empty() { None } else { Some(tp) })
    } else {
        (s, None)
    };

    let (y, mo, d) = if date_str.contains('年') {
        let (y_str, rest) = date_str.split_once('年')?;
        let (mo_str, rest) = rest.split_once('月')?;
        let d_str = rest.strip_suffix('日')?;
        let y: i32 = y_str.parse().ok()?;
        let mo: u32 = mo_str.parse().ok()?;
        let d: u32 = d_str.parse().ok()?;
        (y, mo, d)
    } else if date_str.contains('-') || date_str.contains('/') || date_str.contains('.') {
        let sep = if date_str.contains('-') {
            '-'
        } else if date_str.contains('/') {
            '/'
        } else {
            '.'
        };
        let parts: Vec<&str> = date_str.split(sep).collect();
        if parts.len() != 3 {
            return None;
        }
        if parts[0].len() == 4 && parts[0].bytes().all(|b| b.is_ascii_digit()) {
            let y: i32 = parts[0].parse().ok()?;
            let mo: u32 = parts[1].parse().ok()?;
            let d: u32 = parts[2].parse().ok()?;
            (y, mo, d)
        } else if sep == '/' && parts[2].len() == 4 && parts[2].bytes().all(|b| b.is_ascii_digit())
        {
            // US M/D/YYYY
            let mo: u32 = parts[0].parse().ok()?;
            let d: u32 = parts[1].parse().ok()?;
            let y: i32 = parts[2].parse().ok()?;
            if !(1900..=2150).contains(&y) {
                return None;
            }
            (y, mo, d)
        } else {
            return None;
        }
    } else {
        return None;
    };

    if !(1000..=9999).contains(&y) {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(y, mo, d)?;
    let (time, has_nonzero_time) = if let Some(tp) = time_str {
        // Strip optional timezone offset like +08:00 / Z
        let clean_tp = if let Some(pos) = tp.find(['+', '-']) {
            if pos >= 5 { &tp[..pos] } else { tp }
        } else {
            tp
        };
        let t = parse_time_part(clean_tp)?;
        let nz = t.hour() != 0 || t.minute() != 0 || t.second() != 0 || t.nanosecond() != 0;
        (t, nz)
    } else {
        (NaiveTime::from_hms_opt(0, 0, 0)?, false)
    };

    let dt = NaiveDateTime::new(date, time);
    Some((dt.and_utc().timestamp_millis(), has_nonzero_time))
}

pub fn parse_date_cell(val: &str) -> Option<i64> {
    parse_date_cell_with_time_flag(val).map(|(ms, _)| ms)
}

/// Format UTC millis as normalized `YYYY-MM-DD` or `YYYY-MM-DD HH:MM:SS`.
pub fn format_date_normalized(ms: i64, has_nonzero_time: bool) -> Option<String> {
    let dt = chrono::DateTime::from_timestamp_millis(ms)?.naive_utc();
    if has_nonzero_time {
        Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        ))
    } else {
        Some(format!(
            "{:04}-{:02}-{:02}",
            dt.year(),
            dt.month(),
            dt.day()
        ))
    }
}

/// Convert Excel date serial number to canonical raw text (`YYYY-MM-DD`, `HH:MM:SS`, or `YYYY-MM-DD HH:MM:SS`),
/// strictly replicating Excel's 1900 leap-year bug (serial 60 = 1900-02-29) and 1904 Mac system.
pub fn excel_serial_to_text(serial: f64, date1904: bool) -> Option<String> {
    if !serial.is_finite() || serial < 0.0 {
        return None;
    }
    let total_secs_f = (serial * 86_400.0).round();
    if !total_secs_f.is_finite() || total_secs_f < 0.0 {
        return None;
    }
    let total_secs = total_secs_f as i64;
    let days = total_secs / 86_400;
    let rem_secs = (total_secs % 86_400) as u32;
    let h = rem_secs / 3600;
    let m = (rem_secs % 3600) / 60;
    let s = rem_secs % 60;

    if serial < 1.0 && !date1904 {
        return Some(format!("{h:02}:{m:02}:{s:02}"));
    }

    let date_str = if date1904 {
        let base = NaiveDate::from_ymd_opt(1904, 1, 1)?;
        let d = base.checked_add_signed(chrono::Duration::days(days))?;
        format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
    } else if days == 60 {
        "1900-02-29".to_string()
    } else if days == 0 {
        "1900-01-00".to_string()
    } else {
        let adj_days = if days > 60 { days - 1 } else { days };
        let base = NaiveDate::from_ymd_opt(1899, 12, 31)?;
        let d = base.checked_add_signed(chrono::Duration::days(adj_days))?;
        format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
    };

    if serial.fract() == 0.0 || (rem_secs == 0 && (serial - serial.floor()).abs() < 1e-9) {
        Some(date_str)
    } else {
        Some(format!("{date_str} {h:02}:{m:02}:{s:02}"))
    }
}

/// Format date using pattern tokens `YYYY`, `MM`, `DD`, `HH`, `mm`, `ss`.
pub fn format_date_pattern(date_text: &str, pattern: &str) -> Option<String> {
    let (ms, _) = parse_date_cell_with_time_flag(date_text)?;
    let dt = chrono::DateTime::from_timestamp_millis(ms)?.naive_utc();
    let out = pattern
        .replace("YYYY", &format!("{:04}", dt.year()))
        .replace("MM", &format!("{:02}", dt.month()))
        .replace("DD", &format!("{:02}", dt.day()))
        .replace("HH", &format!("{:02}", dt.hour()))
        .replace("mm", &format!("{:02}", dt.minute()))
        .replace("ss", &format!("{:02}", dt.second()));
    Some(out)
}

/// Compute `DATEDIFF(start_date, end_date, unit)` = `end - start` in whole `day`, `month`, or `year`.
pub fn date_diff(start_text: &str, end_text: &str, unit: &str) -> Option<i64> {
    let (s_ms, _) = parse_date_cell_with_time_flag(start_text)?;
    let (e_ms, _) = parse_date_cell_with_time_flag(end_text)?;
    let s_dt = chrono::DateTime::from_timestamp_millis(s_ms)?
        .naive_utc()
        .date();
    let e_dt = chrono::DateTime::from_timestamp_millis(e_ms)?
        .naive_utc()
        .date();
    match unit.trim().to_ascii_lowercase().as_str() {
        "day" => Some((e_dt - s_dt).num_days()),
        "month" => {
            let ym = (e_dt.year() - s_dt.year()) * 12 + (e_dt.month() as i32 - s_dt.month() as i32);
            Some(ym as i64)
        }
        "year" => Some((e_dt.year() - s_dt.year()) as i64),
        _ => None,
    }
}

/// Normalization key for dedupe / compare / join matching.
pub fn normalize_match_key(val: &str, ignore_trim: bool, ignore_case: bool) -> String {
    let base = if ignore_trim { trim_cell_ws(val) } else { val };
    if let Some(n) = parse_exact_comparable_number(base) {
        return format!("#{}", format_f64_raw(n));
    }
    if ignore_case {
        format!("\"{}", base.to_ascii_lowercase())
    } else {
        format!("\"{base}")
    }
}

/// Dedupe key strictly matching Excel Remove Duplicates (SRS §5.5.2 #1).
pub fn excel_dedupe_key(val: &str) -> String {
    if val.is_empty() {
        return String::new();
    }
    if let Some(n) = parse_exact_comparable_number(val) {
        return format!("#{}", format_f64_raw(n));
    }
    if let Some(ms) = parse_date_cell(val) {
        return format!("@{ms}");
    }
    format!("\"{}", val.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_f64_losslessly() {
        assert_eq!(format_f64_raw(100.0), "100");
        assert_eq!(format_f64_raw(-0.0), "0");
        assert_eq!(format_f64_raw(0.30000000000000004), "0.30000000000000004");
        assert_eq!(format_f64_raw(28975557.700000003), "28975557.700000003");
        assert_eq!(format_f64_raw(1e-7), "0.0000001");
        assert_eq!(format_f64_raw(1e6), "1000000");
    }

    #[test]
    fn enforces_rl01_numeric_exclusions() {
        // Valid financial numbers
        assert_eq!(parse_numeric_cell("1,234.50"), Some(1234.5));
        assert_eq!(parse_numeric_cell("(¥1,500.50)"), Some(-1500.5));
        assert_eq!(parse_numeric_cell("12.5%"), Some(0.125));
        assert_eq!(parse_numeric_cell("0"), Some(0.0));
        assert_eq!(parse_numeric_cell("0.25"), Some(0.25));
        assert_eq!(
            parse_numeric_cell("28975557.700000003"),
            Some(28975557.700000003)
        );
        // Exclusions
        assert_eq!(parse_numeric_cell("00892"), None);
        assert_eq!(parse_numeric_cell("7291837465918273641"), None);
        assert_eq!(parse_numeric_cell("1,23"), None);
        assert_eq!(parse_numeric_cell("100元"), None);
        assert_eq!(parse_numeric_cell("2024-01-31"), None);
    }

    #[test]
    fn lossless_literal_rejects_trailing_zero_and_long_id() {
        assert!(parse_lossless_numeric_literal("19.5").is_some());
        assert!(parse_lossless_numeric_literal("28975557.700000003").is_some());
        assert!(parse_lossless_numeric_literal("19.50").is_none());
        assert!(parse_lossless_numeric_literal("00892").is_none());
        assert!(parse_lossless_numeric_literal("7291837465918273641").is_none());
        assert!(parse_lossless_numeric_literal("+123").is_none());
        assert!(parse_lossless_numeric_literal("-0").is_none());
    }

    #[test]
    fn parses_dates_strictly() {
        assert!(parse_date_cell("2024-01-31").is_some());
        assert!(parse_date_cell("2024/1/5").is_some());
        assert!(parse_date_cell("1/31/2024").is_some());
        assert!(parse_date_cell("2024年1月31日").is_some());
        assert!(parse_date_cell("20240131").is_some());
        assert!(parse_date_cell("2025-02-29").is_none());
        assert!(parse_date_cell("2024-13-01").is_none());
        assert!(parse_date_cell("15/02/2024").is_none());
        assert_eq!(
            excel_serial_to_text(45322.0, false).as_deref(),
            Some("2024-01-31")
        );
        assert_eq!(
            excel_serial_to_text(60.0, false).as_deref(),
            Some("1900-02-29")
        );
        assert_eq!(
            excel_serial_to_text(61.0, false).as_deref(),
            Some("1900-03-01")
        );
    }
}
