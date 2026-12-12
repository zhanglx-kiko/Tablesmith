use chrono::{Datelike, NaiveDate, Weekday};

use crate::ops::numeric_date::{EXCEL_MAX, excel_serial_to_text};

pub const OVERFLOW: &str = "############";

/// Built-in number format IDs as zh-CN desktop Excel resolves them (SRS §5.1.3 #2).
pub fn builtin_format_zh_cn(id: u32) -> &'static str {
    match id {
        0 => "General",
        1 | 59 => "0",
        2 | 60 => "0.00",
        3 | 61 => "#,##0",
        4 | 62 => "#,##0.00",
        5 | 63 => "¥#,##0;¥-#,##0",
        6 | 64 => "¥#,##0;[Red]¥-#,##0",
        7 | 65 => "¥#,##0.00;¥-#,##0.00",
        8 | 66 => "¥#,##0.00;[Red]¥-#,##0.00",
        9 | 67 => "0%",
        10 | 68 => "0.00%",
        11 => "0.00E+00",
        12 | 69 => "# ?/?",
        13 | 70 => "# ??/??",
        14 | 71 | 72 => "yyyy/m/d",
        15 | 73 => "d-mmm-yy",
        16 | 74 => "d-mmm",
        17 | 75 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 | 76 => "h:mm",
        21 | 77 => "h:mm:ss",
        22 | 78 => "yyyy/m/d h:mm",
        23 => "$#,##0_);($#,##0)",
        24 => "$#,##0_);[Red]($#,##0)",
        25 => "$#,##0.00_);($#,##0.00)",
        26 => "$#,##0.00_);[Red]($#,##0.00)",
        27 | 36 | 50 | 52 | 57 => "yyyy\"年\"m\"月\"",
        28 | 29 | 51 | 53 | 54 | 58 => "m\"月\"d\"日\"",
        30 => "m/d/yy",
        31 => "yyyy\"年\"m\"月\"d\"日\"",
        32 => "h\"时\"mm\"分\"",
        33 => "h\"时\"mm\"分\"ss\"秒\"",
        34 | 55 => "上午/下午h\"时\"mm\"分\"",
        35 | 56 => "上午/下午h\"时\"mm\"分\"ss\"秒\"",
        37 => "#,##0;-#,##0",
        38 => "#,##0;[Red]-#,##0",
        39 => "#,##0.00;-#,##0.00",
        40 => "#,##0.00;[Red]-#,##0.00",
        41 => "_ * #,##0_ ;_ * -#,##0_ ;_ * \"-\"_ ;_ @_ ",
        42 => "_ ¥* #,##0_ ;_ ¥* -#,##0_ ;_ ¥* \"-\"_ ;_ @_ ",
        43 => "_ * #,##0.00_ ;_ * -#,##0.00_ ;_ * \"-\"??_ ;_ @_ ",
        44 => "_ ¥* #,##0.00_ ;_ ¥* -#,##0.00_ ;_ ¥* \"-\"??_ ;_ @_ ",
        45 | 79 => "mm:ss",
        46 | 80 => "[h]:mm:ss",
        47 | 81 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => "General",
    }
}

/// Resolve `#<id>` built-in tokens into their zh-CN format codes; custom codes pass through.
pub fn resolve_format_code(code: &str) -> String {
    if let Some(rest) = code.strip_prefix('#')
        && let Ok(id) = rest.parse::<u32>()
    {
        return builtin_format_zh_cn(id).to_string();
    }
    code.to_string()
}

/// Split an ECMA-376 format string on unquoted, unbracketed, unescaped `;`.
fn split_sections(code: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut bracket = false;
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if (ch == '\\' || ch == '!') && !quoted {
            cur.push(ch);
            if i + 1 < chars.len() {
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            }
        } else if ch == '"' {
            quoted = !quoted;
            cur.push(ch);
        } else if !quoted && ch == '[' {
            bracket = true;
            cur.push(ch);
        } else if !quoted && ch == ']' {
            bracket = false;
            cur.push(ch);
        } else if ch == ';' && !quoted && !bracket {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
        i += 1;
    }
    out.push(cur);
    out
}

#[derive(Debug, Clone, Copy)]
enum CondOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Debug, Clone, Copy)]
struct Condition {
    op: CondOp,
    val: f64,
}

impl Condition {
    fn matches(self, v: f64) -> bool {
        match self.op {
            CondOp::Lt => v < self.val,
            CondOp::Le => v <= self.val,
            CondOp::Gt => v > self.val,
            CondOp::Ge => v >= self.val,
            CondOp::Eq => (v - self.val).abs() == 0.0,
            CondOp::Ne => (v - self.val).abs() > 0.0,
        }
    }
}

#[derive(Debug, Clone)]
struct ParsedSection {
    code: String,
    condition: Option<Condition>,
    ampm_zh: bool,
    has_own_sign: bool,
    is_date: bool,
}

fn is_color_tag(inner: &str) -> bool {
    let lower = inner.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "red" | "black" | "blue" | "green" | "white" | "yellow" | "magenta" | "cyan"
    ) {
        return true;
    }
    if matches!(
        inner,
        "红色" | "黑色" | "蓝色" | "绿色" | "白色" | "黄色" | "洋红" | "青色"
    ) {
        return true;
    }
    if let Some(rest) = lower.strip_prefix("color")
        && rest.trim().chars().all(|c| c.is_ascii_digit())
        && !rest.trim().is_empty()
    {
        return true;
    }
    false
}

fn parse_condition_tag(inner: &str) -> Option<Condition> {
    let (op, rest) = if let Some(r) = inner.strip_prefix("<=") {
        (CondOp::Le, r)
    } else if let Some(r) = inner.strip_prefix(">=") {
        (CondOp::Ge, r)
    } else if let Some(r) = inner.strip_prefix("<>") {
        (CondOp::Ne, r)
    } else if let Some(r) = inner.strip_prefix('<') {
        (CondOp::Lt, r)
    } else if let Some(r) = inner.strip_prefix('>') {
        (CondOp::Gt, r)
    } else {
        let r = inner.strip_prefix('=')?;
        (CondOp::Eq, r)
    };
    let val: f64 = rest.trim().parse().ok()?;
    Some(Condition { op, val })
}

fn is_duration_bracket(inner: &str) -> bool {
    let lower = inner.to_ascii_lowercase();
    !lower.is_empty()
        && (lower.chars().all(|c| c == 'h')
            || lower.chars().all(|c| c == 'm')
            || lower.chars().all(|c| c == 's'))
}

fn normalize_section(raw: &str) -> ParsedSection {
    let mut condition: Option<Condition> = None;
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut quoted = false;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            quoted = !quoted;
            out.push(ch);
            i += 1;
            continue;
        }
        if quoted {
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '\\' || ch == '!' {
            out.push('\\');
            if i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if ch == '_' {
            out.push_str("\" \"");
            i += 2.min(chars.len() - i);
            continue;
        }
        if ch == '*' {
            let fill = chars.get(i + 1).copied().unwrap_or(' ');
            if fill == ' ' || fill == '"' {
                out.push_str("\" \"");
            } else {
                out.push('"');
                out.push(fill);
                out.push('"');
            }
            i += 2.min(chars.len() - i);
            continue;
        }
        if ch == '['
            && let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let inner: String = chars[i + 1..i + 1 + end_rel].iter().collect();
            i = i + 2 + end_rel;
            if is_color_tag(&inner) {
                continue;
            }
            if let Some(cond) = parse_condition_tag(&inner) {
                condition = Some(cond);
                continue;
            }
            if is_duration_bracket(&inner) {
                out.push('[');
                out.push_str(&inner);
                out.push(']');
                continue;
            }
            // Currency / locale tag `[$¥-804]` or `[$-409]`
            if let Some(rest) = inner.strip_prefix('$') {
                let sym = rest.split('-').next().unwrap_or("");
                if !sym.is_empty() {
                    out.push('"');
                    out.push_str(sym);
                    out.push('"');
                }
                continue;
            }
            // DBNum or locale tags `[DBNum1]`, `[$-F800]`
            continue;
        }
        out.push(ch);
        i += 1;
    }

    if out == "G/通用格式" {
        out = "General".to_string();
    }

    let ampm_zh = out.contains("上午/下午");
    if ampm_zh {
        out = out.replace("上午/下午", "AM/PM");
    }

    let is_date = section_is_date(&out);
    let has_own_sign = section_has_own_sign(&out);

    ParsedSection {
        code: out,
        condition,
        ampm_zh,
        has_own_sign,
        is_date,
    }
}

fn section_has_own_sign(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    let mut quoted = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            quoted = !quoted;
            i += 1;
            continue;
        }
        if !quoted && ch == '\\' {
            if let Some(&nc) = chars.get(i + 1)
                && (nc == '-' || nc == '(')
            {
                return true;
            }
            i += 2;
            continue;
        }
        if !quoted && matches!(ch, '0' | '#' | '?') {
            return false;
        }
        if ch == '-' || ch == '(' {
            return true;
        }
        i += 1;
    }
    false
}

/// Detect whether a format section represents a date, time, or elapsed duration format.
pub fn is_date_format(code: &str) -> bool {
    let resolved = resolve_format_code(code);
    let sections = split_sections(&resolved);
    sections
        .first()
        .map(|s| normalize_section(s).is_date)
        .unwrap_or(false)
}

fn section_is_date(code: &str) -> bool {
    if code.eq_ignore_ascii_case("General") || code == "@" || code.is_empty() {
        return false;
    }
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    let mut quoted = false;
    let mut has_date_tok = false;
    let mut has_num_tok = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            quoted = !quoted;
            i += 1;
            continue;
        }
        if quoted {
            i += 1;
            continue;
        }
        if ch == '\\' {
            i += 2.min(chars.len() - i);
            continue;
        }
        if ch == '['
            && let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let inner: String = chars[i + 1..i + 1 + end_rel].iter().collect();
            if is_duration_bracket(&inner) {
                has_date_tok = true;
            }
            i = i + 2 + end_rel;
            continue;
        }
        match ch.to_ascii_lowercase() {
            'y' | 'm' | 'd' | 'h' | 's' | 'e' => {
                // Distinguish scientific E+/E- from Japanese/Chinese era `e`
                if ch.eq_ignore_ascii_case(&'e') {
                    let next = chars.get(i + 1).copied();
                    if matches!(next, Some('+' | '-')) {
                        has_num_tok = true;
                        i += 2;
                        continue;
                    }
                    // `e` alone only counts as era if there are other date tokens or `ee`
                    i += 1;
                    continue;
                }
                has_date_tok = true;
            }
            '0' | '#' | '?' | '%' if !has_date_tok => {
                // `.0` after `ss` is fractional seconds, not numeric format
                has_num_tok = true;
            }
            _ => {}
        }
        i += 1;
    }
    has_date_tok && !has_num_tok
}

/// Normalize to Excel's 15 significant digits and nudge slightly away from zero so exact
/// binary-float halves (like `1.005` or `2035548.4999999998`) round half-away-from-zero like Excel.
fn excel_value(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let rounded15 = round_sig_digits(v, 15);
    rounded15 * (1.0 + f64::EPSILON * 4.0)
}

fn round_sig_digits(v: f64, sig: usize) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let formatted = format!("{v:.prec$e}", prec = sig.saturating_sub(1));
    formatted.parse::<f64>().unwrap_or(v)
}

/// Round half away from zero to `decimals` decimal places.
pub fn round_half_away(v: f64, decimals: i32) -> f64 {
    if !v.is_finite() || v == 0.0 {
        return 0.0;
    }
    let factor = 10_f64.powi(decimals);
    if !factor.is_finite() || factor == 0.0 {
        return v;
    }
    let scaled = v * factor;
    if !scaled.is_finite() {
        return v;
    }
    let rounded = if scaled >= 0.0 {
        (scaled + 0.5).floor()
    } else {
        (scaled - 0.5).ceil()
    };
    rounded / factor
}

/// Excel's `General` format at wide column width (up to 11 characters, switching to scientific
/// notation for very large or very small magnitudes).
pub fn format_general(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    let v = excel_value(value);
    if v == 0.0 {
        return "0".to_string();
    }
    let abs = v.abs();
    let sign = if v < 0.0 { "-" } else { "" };

    // Very large (>= 1e11) or very small (< 1e-4) switches to scientific notation in Excel General.
    if abs >= 1e11 || (abs < 1e-4 && abs > 0.0) {
        let exp = abs.log10().floor() as i32;
        let mant = abs / 10_f64.powi(exp);
        let (mant, exp) = {
            let r = round_half_away(mant, 5);
            if r >= 10.0 {
                (r / 10.0, exp + 1)
            } else {
                (r, exp)
            }
        };
        let mut m_str = format!("{mant:.5}");
        if m_str.contains('.') {
            while m_str.ends_with('0') {
                m_str.pop();
            }
            if m_str.ends_with('.') {
                m_str.pop();
            }
        }
        let exp_sign = if exp >= 0 { "+" } else { "-" };
        return format!("{sign}{m_str}E{exp_sign}{:02}", exp.unsigned_abs());
    }

    // Fit within 11 characters (or 10 digits + decimal point)
    let int_part = abs.trunc();
    let int_digits = if int_part == 0.0 {
        1usize
    } else {
        (int_part.log10().floor() as usize) + 1
    };
    let max_dec = if int_part == 0.0 {
        9usize
    } else {
        10usize.saturating_sub(int_digits)
    };
    let rounded = round_half_away(abs, max_dec as i32);
    let mut s = format!("{rounded:.max_dec$}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "0" {
        "0".to_string()
    } else {
        format!("{sign}{s}")
    }
}

/// Convert Excel date serial to `(year, month, day, hour, minute, second, millis, weekday)`.
struct ExcelDateParts {
    y: i32,
    m: u32,
    d: u32,
    h: u32,
    min: u32,
    sec: u32,
    subsec_units: u64,
    total_days: i64,
    weekday: Weekday,
}

fn parse_excel_serial(serial: f64, date1904: bool, subsec_digits: usize) -> Option<ExcelDateParts> {
    if !serial.is_finite() || serial < 0.0 {
        return None;
    }
    let mult = 10_i64.pow(subsec_digits.min(6) as u32);
    let total_units = (serial * 86_400.0 * mult as f64).round() as i64;
    let subsec_units = (total_units.rem_euclid(mult)) as u64;
    let total_secs = total_units.div_euclid(mult);
    let days = total_secs / 86_400;
    let rem = (total_secs % 86_400) as u32;
    let (h, min, sec) = (rem / 3600, (rem % 3600) / 60, rem % 60);

    let (y, m, d_day, weekday) = if date1904 {
        let base = NaiveDate::from_ymd_opt(1904, 1, 1)?;
        let nd = base.checked_add_signed(chrono::Duration::days(days))?;
        (nd.year(), nd.month(), nd.day(), nd.weekday())
    } else if days == 60 {
        (1900, 2, 29, Weekday::Wed)
    } else if days == 0 {
        (1900, 1, 0, Weekday::Sat)
    } else {
        let adj = if days > 60 { days - 1 } else { days };
        let base = NaiveDate::from_ymd_opt(1899, 12, 31)?;
        let nd = base.checked_add_signed(chrono::Duration::days(adj))?;
        (nd.year(), nd.month(), nd.day(), nd.weekday())
    };

    Some(ExcelDateParts {
        y,
        m,
        d: d_day,
        h,
        min,
        sec,
        subsec_units,
        total_days: days,
        weekday,
    })
}

const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTHS_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAYS_LONG: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const DAYS_ZH_SHORT: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
const DAYS_ZH_LONG: [&str; 7] = [
    "星期一",
    "星期二",
    "星期三",
    "星期四",
    "星期五",
    "星期六",
    "星期日",
];

#[derive(Debug, Clone)]
enum DateToken {
    Lit(String),
    Year(usize),
    MonthOrMin(usize),
    Day(usize),
    Hour(usize),
    Sec(usize),
    SubSec(usize),
    ElapsedH(usize),
    ElapsedM(usize),
    ElapsedS(usize),
    AmPm(bool),  // true = AM/PM, false = A/P
    ZhDay(bool), // true = aaaa, false = aaa
}

fn format_date_section(section: &ParsedSection, serial: f64, date1904: bool) -> Option<String> {
    if serial < 0.0 || serial > 2_958_465.999_99 {
        return Some(OVERFLOW.to_string());
    }
    let code = &section.code;
    let chars: Vec<char> = code.chars().collect();
    let mut tokens: Vec<DateToken> = Vec::new();
    let mut i = 0;
    let mut has_ampm = false;
    let mut subsec_digits = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            let mut lit = String::new();
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                lit.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push(DateToken::Lit(lit));
            continue;
        }
        if ch == '\\' {
            if let Some(&nc) = chars.get(i + 1) {
                tokens.push(DateToken::Lit(nc.to_string()));
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if ch == '['
            && let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let inner: String = chars[i + 1..i + 1 + end_rel].iter().collect();
            let lower = inner.to_ascii_lowercase();
            if lower.chars().all(|c| c == 'h') {
                tokens.push(DateToken::ElapsedH(lower.len()));
            } else if lower.chars().all(|c| c == 'm') {
                tokens.push(DateToken::ElapsedM(lower.len()));
            } else if lower.chars().all(|c| c == 's') {
                tokens.push(DateToken::ElapsedS(lower.len()));
            }
            i = i + 2 + end_rel;
            continue;
        }
        let rest: String = chars[i..].iter().collect();
        let rest_upper = rest.to_ascii_uppercase();
        if rest_upper.starts_with("AM/PM") {
            has_ampm = true;
            tokens.push(DateToken::AmPm(true));
            i += 5;
            continue;
        }
        if rest_upper.starts_with("A/P") {
            has_ampm = true;
            tokens.push(DateToken::AmPm(false));
            i += 3;
            continue;
        }
        if rest_upper.starts_with("AAAA") {
            tokens.push(DateToken::ZhDay(true));
            i += 4;
            continue;
        }
        if rest_upper.starts_with("AAA") {
            tokens.push(DateToken::ZhDay(false));
            i += 3;
            continue;
        }
        if ch == '.' {
            let mut zeros = 0usize;
            let mut j = i + 1;
            while j < chars.len() && chars[j] == '0' {
                zeros += 1;
                j += 1;
            }
            if zeros > 0 {
                subsec_digits = subsec_digits.max(zeros);
                tokens.push(DateToken::SubSec(zeros));
                i = j;
                continue;
            }
        }
        let lower = ch.to_ascii_lowercase();
        if matches!(lower, 'y' | 'm' | 'd' | 'h' | 's' | 'e') {
            let mut count = 1usize;
            while i + count < chars.len() && chars[i + count].to_ascii_lowercase() == lower {
                count += 1;
            }
            match lower {
                'y' | 'e' => tokens.push(DateToken::Year(count)),
                'm' => tokens.push(DateToken::MonthOrMin(count)),
                'd' => tokens.push(DateToken::Day(count)),
                'h' => tokens.push(DateToken::Hour(count)),
                's' => tokens.push(DateToken::Sec(count)),
                _ => {}
            }
            i += count;
            continue;
        }
        tokens.push(DateToken::Lit(ch.to_string()));
        i += 1;
    }

    let p = parse_excel_serial(serial, date1904, subsec_digits)?;
    let mut out = String::new();

    for idx in 0..tokens.len() {
        match &tokens[idx] {
            DateToken::Lit(s) => out.push_str(s),
            DateToken::Year(n) => {
                if *n <= 2 {
                    out.push_str(&format!("{:02}", p.y % 100));
                } else {
                    out.push_str(&format!("{:04}", p.y));
                }
            }
            DateToken::MonthOrMin(n) => {
                // Disambiguate minutes vs month: `m` right after Hour/ElapsedH OR right before Sec/ElapsedS -> minutes!
                let prev_is_hour = tokens[..idx]
                    .iter()
                    .rev()
                    .find_map(|t| match t {
                        DateToken::Lit(_) => None,
                        DateToken::Hour(_) | DateToken::ElapsedH(_) => Some(true),
                        _ => Some(false),
                    })
                    .unwrap_or(false);
                let next_is_sec = tokens[idx + 1..]
                    .iter()
                    .find_map(|t| match t {
                        DateToken::Lit(_) => None,
                        DateToken::Sec(_) | DateToken::ElapsedS(_) => Some(true),
                        _ => Some(false),
                    })
                    .unwrap_or(false);
                if prev_is_hour || next_is_sec {
                    if *n >= 2 {
                        out.push_str(&format!("{:02}", p.min));
                    } else {
                        out.push_str(&format!("{}", p.min));
                    }
                } else {
                    let mi = (p.m.saturating_sub(1) as usize).min(11);
                    match n {
                        1 => out.push_str(&format!("{}", p.m)),
                        2 => out.push_str(&format!("{:02}", p.m)),
                        3 => out.push_str(MONTHS_SHORT[mi]),
                        4 => out.push_str(MONTHS_LONG[mi]),
                        _ => out.push_str(&MONTHS_SHORT[mi][..1]),
                    }
                }
            }
            DateToken::Day(n) => {
                let wi = p.weekday.num_days_from_monday() as usize;
                match n {
                    1 => out.push_str(&format!("{}", p.d)),
                    2 => out.push_str(&format!("{:02}", p.d)),
                    3 => out.push_str(DAYS_SHORT[wi]),
                    _ => out.push_str(DAYS_LONG[wi]),
                }
            }
            DateToken::Hour(n) => {
                let h = if has_ampm {
                    match p.h % 12 {
                        0 => 12,
                        x => x,
                    }
                } else {
                    p.h
                };
                if *n >= 2 {
                    out.push_str(&format!("{h:02}"));
                } else {
                    out.push_str(&format!("{h}"));
                }
            }
            DateToken::Sec(n) => {
                if *n >= 2 {
                    out.push_str(&format!("{:02}", p.sec));
                } else {
                    out.push_str(&format!("{}", p.sec));
                }
            }
            DateToken::SubSec(n) => {
                let scale = subsec_digits.saturating_sub(*n);
                let frac = p.subsec_units / 10_u64.pow(scale as u32);
                out.push('.');
                out.push_str(&format!("{frac:0width$}", width = *n));
            }
            DateToken::ElapsedH(n) => {
                let total_h = p.total_days * 24 + p.h as i64;
                out.push_str(&format!("{total_h:0width$}", width = *n));
            }
            DateToken::ElapsedM(n) => {
                let total_m = (p.total_days * 24 + p.h as i64) * 60 + p.min as i64;
                out.push_str(&format!("{total_m:0width$}", width = *n));
            }
            DateToken::ElapsedS(n) => {
                let total_s =
                    ((p.total_days * 24 + p.h as i64) * 60 + p.min as i64) * 60 + p.sec as i64;
                out.push_str(&format!("{total_s:0width$}", width = *n));
            }
            DateToken::AmPm(long) => {
                let is_pm = p.h >= 12;
                if section.ampm_zh {
                    out.push_str(if is_pm { "下午" } else { "上午" });
                } else if *long {
                    out.push_str(if is_pm { "PM" } else { "AM" });
                } else {
                    out.push_str(if is_pm { "P" } else { "A" });
                }
            }
            DateToken::ZhDay(long) => {
                let wi = p.weekday.num_days_from_monday() as usize;
                out.push_str(if *long {
                    DAYS_ZH_LONG[wi]
                } else {
                    DAYS_ZH_SHORT[wi]
                });
            }
        }
    }
    Some(out)
}

/// Continued-fraction convergent with denominator <= max_d (Excel fraction rule).
fn convergent(x: f64, max_d: i64) -> (i64, i64) {
    let (mut p0, mut q0, mut p1, mut q1) = (0_i64, 1_i64, 1_i64, 0_i64);
    let mut best = (0_i64, 1_i64);
    let mut n = x;
    for _ in 0..64 {
        let a = n.floor() as i64;
        let p2 = p0 + a * p1;
        let q2 = q0 + a * q1;
        if q2 > max_d {
            break;
        }
        p0 = p1;
        q0 = q1;
        p1 = p2;
        q1 = q2;
        best = (p2, q2);
        let f = n - a as f64;
        if f < 1e-12 {
            break;
        }
        n = 1.0 / f;
    }
    best
}

fn try_format_fraction(code: &str, v: f64) -> Option<Result<String, ()>> {
    let trimmed = code.trim();
    let (mixed, frac_part) = if let Some(rest) = trimmed.strip_prefix('#') {
        let rest_trim = rest.trim_start_matches('#').trim_start();
        if rest_trim.contains('/') {
            (true, rest_trim)
        } else {
            return None;
        }
    } else if trimmed.contains('/') {
        (false, trimmed)
    } else {
        return None;
    };

    let (num_pat, den_pat) = frac_part.split_once('/')?;
    if num_pat.is_empty() || !num_pat.chars().all(|c| c == '?') {
        return None;
    }
    let fixed_den: Option<i64> =
        if den_pat.chars().all(|c| c.is_ascii_digit()) && !den_pat.is_empty() {
            den_pat.parse().ok()
        } else if !den_pat.is_empty() && den_pat.chars().all(|c| c == '?') {
            None
        } else {
            return None;
        };

    let x = round_sig_digits(v / (1.0 + f64::EPSILON * 4.0), 15);
    let whole = if mixed { x.floor() as i64 } else { 0 };
    let int_digits = if whole > 0 {
        whole.to_string().len()
    } else {
        0
    };
    let frac = round_sig_digits(x - whole as f64, 15usize.saturating_sub(int_digits).max(1));

    let (mut num, den) = if let Some(fd) = fixed_den {
        let n = (frac * fd as f64).round() as i64;
        if !mixed && n >= 100_000 {
            return Some(Err(())); // overflow
        }
        (n, fd)
    } else {
        let max_d = 10_i64.pow(den_pat.len().min(9) as u32) - 1;
        convergent(frac, max_d)
    };

    let mut w = whole;
    if mixed && num == den {
        w += 1;
        num = 0;
    }
    if mixed && num == 0 {
        return Some(Ok(w.to_string()));
    }
    let f = format!("{num}/{den}");
    if mixed {
        if w > 0 {
            Some(Ok(format!("{w} {f}")))
        } else {
            Some(Ok(format!(" {f}")))
        }
    } else {
        Some(Ok(f))
    }
}

/// Pure digit template such as `000-0000` or `(000) 000-0000`.
fn try_format_digit_template(code: &str, v: f64) -> Option<String> {
    if code.contains('.')
        || code.contains(',')
        || code.contains('%')
        || code.contains('/')
        || code.contains('E')
        || code.contains('e')
    {
        return None;
    }
    let chars: Vec<char> = code.chars().collect();
    let mut tokens: Vec<(Option<char>, String)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            let mut lit = String::new();
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                lit.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push((None, lit));
        } else if ch == '\\' {
            if let Some(&nc) = chars.get(i + 1) {
                tokens.push((None, nc.to_string()));
                i += 2;
            } else {
                i += 1;
            }
        } else if matches!(ch, '0' | '#' | '?') {
            tokens.push((Some(ch), String::new()));
            i += 1;
        } else if matches!(ch, '-' | ' ' | '(' | ')' | ':') {
            tokens.push((None, ch.to_string()));
            i += 1;
        } else {
            return None;
        }
    }
    let has_nonspace_lit = tokens
        .iter()
        .any(|(ph, lit)| ph.is_none() && !lit.trim().is_empty());
    let has_ph = tokens.iter().any(|(ph, _)| ph.is_some());
    if !has_nonspace_lit || !has_ph {
        return None;
    }

    let rounded = round_half_away(v, 0) as i64;
    let mut digits: Vec<char> = if rounded == 0 {
        Vec::new()
    } else {
        rounded.unsigned_abs().to_string().chars().collect()
    };

    let mut out: Vec<String> = tokens.iter().map(|(_, lit)| lit.clone()).collect();
    let mut first_ph: Option<usize> = None;
    for idx in (0..tokens.len()).rev() {
        let Some(ph) = tokens[idx].0 else { continue };
        first_ph = Some(idx);
        if let Some(d) = digits.pop() {
            out[idx] = d.to_string();
        } else {
            out[idx] = match ph {
                '0' => "0".to_string(),
                '?' => " ".to_string(),
                _ => String::new(),
            };
        }
    }
    if !digits.is_empty()
        && let Some(fi) = first_ph
    {
        let extra: String = digits.into_iter().collect();
        out[fi] = format!("{extra}{}", out[fi]);
    }
    Some(out.concat())
}

/// Core numeric format renderer covering prefix/suffix literals, `%`, thousands commas,
/// scaling trailing commas, decimal places, and scientific / engineering notation.
fn format_numeric_section(code: &str, v: f64) -> Result<String, ()> {
    if code.eq_ignore_ascii_case("General") || code == "@" {
        return Ok(format_general(v));
    }
    if let Some(frac) = try_format_fraction(code, v) {
        return frac;
    }
    if let Some(tpl) = try_format_digit_template(code, v) {
        return Ok(tpl);
    }

    // Parse section into prefix literals, numeric body, suffix literals
    let chars: Vec<char> = code.chars().collect();
    let mut first_num: Option<usize> = None;
    let mut last_num: Option<usize> = None;
    let mut quoted = false;
    let mut i = 0;
    let mut percent_count = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            quoted = !quoted;
            i += 1;
            continue;
        }
        if !quoted && ch == '\\' {
            i += 2.min(chars.len() - i);
            continue;
        }
        if !quoted {
            if ch == '%' {
                percent_count += 1;
            }
            if matches!(ch, '0' | '#' | '?' | '.') {
                if first_num.is_none() {
                    first_num = Some(i);
                }
                last_num = Some(i);
            } else if matches!(ch, 'E' | 'e') && matches!(chars.get(i + 1), Some('+' | '-')) {
                last_num = Some(i + 1);
                i += 2;
                continue;
            }
        }
        i += 1;
    }

    // Extract literal helper
    let extract_lit = |slice: &[char]| -> String {
        let mut s = String::new();
        let mut q = false;
        let mut k = 0;
        while k < slice.len() {
            let c = slice[k];
            if c == '"' {
                q = !q;
                k += 1;
            } else if !q && c == '\\' {
                if let Some(&nc) = slice.get(k + 1) {
                    s.push(nc);
                    k += 2;
                } else {
                    k += 1;
                }
            } else {
                s.push(c);
                k += 1;
            }
        }
        s
    };

    let (Some(start), Some(mut end)) = (first_num, last_num) else {
        // Pure literal section (e.g. `"-"`)
        return Ok(extract_lit(&chars));
    };

    // Absorb trailing scaling commas directly after the numeric body
    let mut scale_commas = 0usize;
    while end + 1 < chars.len() && chars[end + 1] == ',' {
        scale_commas += 1;
        end += 1;
    }

    let prefix = extract_lit(&chars[..start]);
    let body_slice = &chars[start..=end];
    let suffix = extract_lit(&chars[end + 1..]);

    // Clean numeric body (strip quotes/escapes while keeping pattern tokens)
    let mut body = String::new();
    let mut bq = false;
    let mut bi = 0;
    while bi < body_slice.len() {
        let c = body_slice[bi];
        if c == '"' {
            bq = !bq;
            bi += 1;
            continue;
        }
        if !bq && c == '\\' {
            bi += 2.min(body_slice.len() - bi);
            continue;
        }
        if !bq {
            body.push(c);
        }
        bi += 1;
    }

    // Apply `%` and scaling commas
    let mut val = v;
    for _ in 0..percent_count {
        val *= 100.0;
    }
    if scale_commas > 0 {
        val /= 1000_f64.powi(scale_commas as i32);
    }

    // Scientific / engineering format (`E+` / `E-`)
    if let Some(epos) = body
        .find("E+")
        .or_else(|| body.find("E-"))
        .or_else(|| body.find("e+"))
        .or_else(|| body.find("e-"))
    {
        let mant_pat = &body[..epos];
        let exp_sign_plus = &body[epos + 1..epos + 2] == "+";
        let exp_pat = &body[epos + 2..];
        let exp_digits = exp_pat.chars().filter(|c| *c == '0').count().max(1);

        let (int_pat, frac_pat) = mant_pat.split_once('.').unwrap_or((mant_pat, ""));
        let int_total = int_pat
            .chars()
            .filter(|c| matches!(c, '0' | '#' | '?'))
            .count()
            .max(1);
        let int_zeros = int_pat.chars().filter(|c| *c == '0').count();
        let frac_places = frac_pat
            .chars()
            .filter(|c| matches!(c, '0' | '#' | '?'))
            .count();

        if val == 0.0 {
            let iz = if int_total > 1 && int_pat.starts_with('#') {
                "0".repeat(int_total)
            } else {
                "0".repeat(int_zeros.max(1))
            };
            let fz = if frac_places > 0 {
                format!(".{}", "0".repeat(frac_places))
            } else {
                String::new()
            };
            let es = if exp_sign_plus { "+" } else { "" };
            return Ok(format!(
                "{prefix}{iz}{fz}E{es}{:0width$}{suffix}",
                0,
                width = exp_digits
            ));
        }

        let raw_exp = val.abs().log10().floor() as i32;
        let step = if int_total > 1 { int_total as i32 } else { 1 };
        let mut exp = raw_exp.div_euclid(step) * step;
        let mut mant = val / 10_f64.powi(exp);
        mant = round_half_away(mant, frac_places as i32);
        if mant.abs() >= 10_f64.powi(step) {
            mant /= 10_f64.powi(step);
            exp += step;
        }
        let formatted_mant = format_fixed_mantissa(mant, int_zeros, frac_pat, false);
        let es = if exp < 0 {
            "-"
        } else if exp_sign_plus {
            "+"
        } else {
            ""
        };
        return Ok(format!(
            "{prefix}{formatted_mant}E{es}{:0width$}{suffix}",
            exp.unsigned_abs(),
            width = exp_digits
        ));
    }

    // Standard decimal format
    let body_no_trailing_commas = body.trim_end_matches(',');
    let (int_pat, frac_pat) = body_no_trailing_commas
        .split_once('.')
        .unwrap_or((body_no_trailing_commas, ""));
    let use_thousands = int_pat.contains(',');
    let int_zeros = int_pat.chars().filter(|c| *c == '0').count();
    let frac_places = frac_pat
        .chars()
        .filter(|c| matches!(c, '0' | '#' | '?'))
        .count();

    let rounded = round_half_away(val, frac_places as i32);
    let formatted = format_fixed_mantissa(rounded, int_zeros, frac_pat, use_thousands);
    Ok(format!("{prefix}{formatted}{suffix}"))
}

fn format_fixed_mantissa(
    val: f64,
    int_zeros: usize,
    frac_pat: &str,
    use_thousands: bool,
) -> String {
    let frac_tokens: Vec<char> = frac_pat
        .chars()
        .filter(|c| matches!(c, '0' | '#' | '?'))
        .collect();
    let dec = frac_tokens.len();
    let s = format!("{:.dec$}", val.abs());
    let (int_raw, frac_raw) = s.split_once('.').unwrap_or((s.as_str(), ""));

    let mut int_str = if int_raw == "0" && int_zeros == 0 {
        String::new()
    } else if int_raw.len() < int_zeros {
        format!("{}{}", "0".repeat(int_zeros - int_raw.len()), int_raw)
    } else {
        int_raw.to_string()
    };

    if use_thousands && int_str.len() > 3 {
        let mut grouped = String::with_capacity(int_str.len() + int_str.len() / 3);
        let rem = int_str.len() % 3;
        if rem > 0 {
            grouped.push_str(&int_str[..rem]);
            if int_str.len() > rem {
                grouped.push(',');
            }
        }
        for (idx, chunk) in int_str.as_bytes()[rem..].chunks(3).enumerate() {
            if idx > 0 {
                grouped.push(',');
            }
            if let Ok(part) = std::str::from_utf8(chunk) {
                grouped.push_str(part);
            }
        }
        int_str = grouped;
    }

    if dec == 0 {
        return int_str;
    }

    let mut frac_chars: Vec<char> = frac_raw.chars().collect();
    // Trim trailing zeros for `#` placeholders; replace trailing zeros with space for `?`
    let mut keep_len = frac_chars.len();
    while keep_len > 0 {
        let tok = frac_tokens.get(keep_len - 1).copied().unwrap_or('0');
        if frac_chars[keep_len - 1] == '0' {
            if tok == '#' {
                keep_len -= 1;
                continue;
            } else if tok == '?' {
                frac_chars[keep_len - 1] = ' ';
                keep_len -= 1;
                continue;
            }
        }
        break;
    }
    let trimmed_frac: String = frac_chars
        .into_iter()
        .enumerate()
        .filter(|(idx, c)| *idx < keep_len || *c == ' ')
        .map(|(_, c)| c)
        .collect();

    if trimmed_frac.is_empty() {
        format!("{int_str}.")
    } else {
        format!("{int_str}.{trimmed_frac}")
    }
}

/// Format a numeric cell value under an ECMA-376 format code (returns `None` for General).
pub fn format_number(value: f64, code: &str, date1904: bool) -> Option<String> {
    if !value.is_finite() || value.abs() > EXCEL_MAX {
        return None;
    }
    let resolved = resolve_format_code(code);
    if resolved.is_empty() || resolved == "General" || resolved == "G/通用格式" {
        return None;
    }
    if resolved == "@" {
        let av = value.abs();
        if (1e-9..1e-4).contains(&av) {
            let s = format!("{:.12}", value);
            let trimmed = s.trim_end_matches('0').trim_end_matches('.');
            return Some(trimmed.to_string());
        }
        return Some(format_general(value));
    }

    // Fast path for the most frequent numeric formats in large workbooks (0 allocations for AST/sections)
    if resolved == "#,##0.00" || resolved == "#,##0" {
        let v = excel_value(value);
        let frac_pat = if resolved == "#,##0.00" { "00" } else { "" };
        let neg = v < 0.0;
        let formatted = format_fixed_mantissa(v.abs(), 1, frac_pat, true);
        let is_zero = formatted.bytes().all(|b| !matches!(b, b'1'..=b'9'));
        return Some(if neg && !is_zero {
            format!("-{formatted}")
        } else {
            formatted
        });
    }

    let sections: Vec<ParsedSection> = split_sections(&resolved)
        .into_iter()
        .map(|s| normalize_section(&s))
        .collect();
    let numeric = &sections[..sections.len().min(3)];
    if numeric.is_empty() {
        return None;
    }

    let v = excel_value(value);

    // Date / time section
    if numeric[0].is_date {
        if v < 0.0 && numeric.len() < 2 {
            return Some(OVERFLOW.to_string());
        }
        let text = format_date_section(&numeric[0], value, date1904)?;
        return Some(collapse_spaces(&text));
    }

    let has_cond = numeric.iter().any(|s| s.condition.is_some());
    let rendered = if has_cond {
        let chosen = numeric
            .iter()
            .find(|s| s.condition.is_some_and(|c| c.matches(v)))
            .or_else(|| numeric.iter().find(|s| s.condition.is_none()))
            .unwrap_or(&numeric[0]);
        let mut t = match format_numeric_section(&chosen.code, v.abs()) {
            Ok(s) => s,
            Err(()) => return Some(OVERFLOW.to_string()),
        };
        if v < 0.0 && !chosen.has_own_sign {
            t = format!("-{t}");
        }
        t
    } else if v < 0.0 && numeric.len() >= 2 {
        match format_numeric_section(&numeric[1].code, -v) {
            Ok(s) => s,
            Err(()) => return Some(OVERFLOW.to_string()),
        }
    } else if v == 0.0 && numeric.len() >= 3 {
        match format_numeric_section(&numeric[2].code, 0.0) {
            Ok(s) => s,
            Err(()) => return Some(OVERFLOW.to_string()),
        }
    } else if v < 0.0 {
        match format_numeric_section(&numeric[0].code, -v) {
            Ok(s) => format!("-{s}"),
            Err(()) => return Some(OVERFLOW.to_string()),
        }
    } else {
        match format_numeric_section(&numeric[0].code, v) {
            Ok(s) => s,
            Err(()) => return Some(OVERFLOW.to_string()),
        }
    };

    let mut text = collapse_spaces(&rendered);
    // Excel never prints `-0`
    if text.starts_with('-')
        && text.chars().any(|c| c.is_ascii_digit())
        && !text.chars().any(|c| matches!(c, '1'..='9'))
    {
        text = text[1..].trim().to_string();
    }
    Some(text)
}

/// Format a text cell if the format has a 4th section containing `@`.
pub fn format_text(value: &str, code: &str) -> Option<String> {
    let resolved = resolve_format_code(code);
    if resolved.is_empty() || resolved == "General" || resolved == "G/通用格式" || resolved == "@"
    {
        return None;
    }
    let sections = split_sections(&resolved);
    if sections.len() < 4 {
        return None;
    }
    let sec = normalize_section(&sections[3]);
    if !sec.code.contains('@') {
        return None;
    }
    // Render literals and replace unquoted `@` with value
    let chars: Vec<char> = sec.code.chars().collect();
    let mut out = String::new();
    let mut q = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            q = !q;
            i += 1;
        } else if !q && ch == '\\' {
            if let Some(&nc) = chars.get(i + 1) {
                out.push(nc);
                i += 2;
            } else {
                i += 1;
            }
        } else if !q && ch == '@' {
            out.push_str(value);
            i += 1;
        } else {
            out.push(ch);
            i += 1;
        }
    }
    Some(collapse_spaces(&out))
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

/// Render display text for a spreadsheet cell, returning `None` when equal to raw or unformatted.
pub fn display_text_for_cell(
    cell: &crate::types::GridCell,
    code: Option<&str>,
    spreadsheet: bool,
    date1904: bool,
) -> Option<String> {
    use crate::types::GridCell;
    match cell {
        GridCell::Null | GridCell::Bool(_) | GridCell::Error { .. } => None,
        GridCell::Number(n) => {
            if let Some(c) = code
                && let Some(formatted) = format_number(*n, c, date1904)
            {
                return Some(formatted);
            }
            if spreadsheet {
                Some(format_general(*n))
            } else {
                None
            }
        }
        GridCell::Date {
            serial: Some(s), ..
        } => {
            let c = code?;
            format_number(*s, c, date1904)
        }
        GridCell::Date { serial: None, .. } => None,
        GridCell::Text(t) => {
            let c = code?;
            format_text(t, c)
        }
    }
}

pub fn serial_to_canonical_text(serial: f64, date1904: bool) -> Option<String> {
    excel_serial_to_text(serial, date1904)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_zh_cn_builtins_and_custom_formats() {
        assert_eq!(
            format_number(45322.0, "#14", false).as_deref(),
            Some("2024/1/31")
        );
        assert_eq!(
            format_number(45322.0, "#31", false).as_deref(),
            Some("2024年1月31日")
        );
        assert_eq!(
            format_number(0.614, "0.0%", false).as_deref(),
            Some("61.4%")
        );
        assert_eq!(
            format_number(28975557.700000003, "$#,##0", false).as_deref(),
            Some("$28,975,558")
        );
        assert_eq!(
            format_number(-1234.5, "#,##0.00;(#,##0.00)", false).as_deref(),
            Some("(1,234.50)")
        );
        assert_eq!(format_number(-1.0, "#14", false).as_deref(), Some(OVERFLOW));
        assert_eq!(
            format_number(15000.0, "[>=10000]0.0,\"k\";0", false).as_deref(),
            Some("15.0k")
        );
        assert_eq!(format_general(std::f64::consts::PI), "3.141592654");
    }
}
