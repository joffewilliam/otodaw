//! Python's text rules, so the Rust model prints and writes exactly what the Python tools do:
//! number formats (`{:g}`, `{:+g}`, `{:.1f}`, `repr`), `round`, `str.split`/`strip`/`splitlines`,
//! `json.dumps`, and a small dynamic value (`PyVal`) for the few places that hold any TOML value.

use indexmap::IndexMap;

// ---------------------------------------------------------------- whitespace and lines
/// Python's `str.isspace` for one character.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python's `str.split()` (no separator).
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|t| !t.is_empty()).collect()
}

/// Python's `str.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Python's `str.splitlines()`.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let b: Vec<(usize, char)> = s.char_indices().collect();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        let (pos, c) = b[i];
        let brk = matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if brk {
            out.push(&s[start..pos]);
            let mut next = pos + c.len_utf8();
            if c == '\r' && i + 1 < b.len() && b[i + 1].1 == '\n' {
                next += 1;
                i += 1;
            }
            start = next;
        }
        i += 1;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// `s.isdigit()` for ASCII digits (non-empty).
pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

// ---------------------------------------------------------------- numbers
/// Python's `float(text)` for a plain number string (`3`, `-2.5`, `1e3`, `inf`, `1_000`).
pub fn parse_float(text: &str) -> Option<f64> {
    let t = strip(text);
    if t.is_empty() {
        return None;
    }
    let t = if t.contains('_') {
        // underscores only between digits
        let cs: Vec<char> = t.chars().collect();
        for (i, c) in cs.iter().enumerate() {
            if *c == '_' && !(i > 0 && i + 1 < cs.len() && cs[i - 1].is_ascii_digit() && cs[i + 1].is_ascii_digit()) {
                return None;
            }
        }
        t.replace('_', "")
    } else {
        t.to_string()
    };
    let low = t.to_ascii_lowercase();
    let body = low.trim_start_matches(['+', '-']);
    if low.len() - body.len() > 1 {
        return None;
    }
    if matches!(body, "inf" | "infinity" | "nan") {
        let neg = low.starts_with('-');
        return Some(match (body, neg) {
            ("nan", _) => f64::NAN,
            (_, true) => f64::NEG_INFINITY,
            _ => f64::INFINITY,
        });
    }
    if !body.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | '+' | '-')) {
        return None;
    }
    t.parse::<f64>().ok()
}

/// Split Rust's shortest `{:e}` text into (digits, decimal exponent): 1.5e-5 -> ("15", -5).
fn shortest_digits(v: f64) -> (String, i32) {
    let s = format!("{:e}", v.abs());
    let (m, e) = s.split_once('e').unwrap();
    (m.replace('.', ""), e.parse().unwrap())
}

/// Python's `repr(float)` (also `str(float)`).
pub fn repr_f(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    if v == 0.0 {
        return format!("{sign}0.0");
    }
    let (digits, exp) = shortest_digits(v);
    let n = digits.len() as i32;
    if (-4..16).contains(&exp) {
        if exp >= 0 {
            let int_len = exp + 1;
            if n <= int_len {
                format!("{sign}{}{}.0", digits, "0".repeat((int_len - n) as usize))
            } else {
                format!("{sign}{}.{}", &digits[..int_len as usize], &digits[int_len as usize..])
            }
        } else {
            format!("{sign}0.{}{}", "0".repeat((-exp - 1) as usize), digits)
        }
    } else {
        let mant = if n > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.clone() };
        format!("{sign}{mant}e{}{:02}", if exp < 0 { "-" } else { "+" }, exp.abs())
    }
}

/// Python's `format(v, '.{prec}g')`, with `plus` for the `+` flag.
pub fn fmt_g_prec(v: f64, prec: usize, plus: bool) -> String {
    let sign = if v.is_sign_negative() && !v.is_nan() { "-" } else if plus { "+" } else { "" };
    if v.is_nan() {
        return format!("{}nan", if plus { "+" } else { "" });
    }
    if v.is_infinite() {
        return format!("{sign}inf");
    }
    let p = prec.max(1);
    let a = v.abs();
    if a == 0.0 {
        return format!("{sign}0");
    }
    let e_txt = format!("{:.*e}", p - 1, a);
    let (mant, e) = e_txt.split_once('e').unwrap();
    let exp: i32 = e.parse().unwrap();
    if exp >= -4 && exp < p as i32 {
        let decimals = (p as i32 - 1 - exp).max(0) as usize;
        let s = format!("{:.*}", decimals, a);
        format!("{sign}{}", strip_zeros(&s))
    } else {
        format!("{sign}{}e{}{:02}", strip_zeros(mant), if exp < 0 { "-" } else { "+" }, exp.abs())
    }
}

fn strip_zeros(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// `f"{v:g}"`.
pub fn g(v: f64) -> String {
    fmt_g_prec(v, 6, false)
}

/// `f"{v:+g}"`.
pub fn pg(v: f64) -> String {
    fmt_g_prec(v, 6, true)
}

/// `f"{v:.{n}f}"`.
pub fn f(v: f64, n: usize) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{:.*}", n, v)
}

/// `f"{v:+.{n}f}"`.
pub fn pf(v: f64, n: usize) -> String {
    let s = f(v, n);
    if s.starts_with('-') || v.is_nan() {
        s
    } else {
        format!("+{s}")
    }
}

/// Python's `round(v, n)` for a float.
pub fn round(v: f64, n: i32) -> f64 {
    if !v.is_finite() {
        return v;
    }
    if n >= 0 {
        format!("{:.*}", n as usize, v).parse().unwrap_or(v)
    } else {
        let m = 10f64.powi(-n);
        (v / m).round_ties_even() * m
    }
}

/// Python's `round(v)` (to an integer, ties to even).
pub fn round0(v: f64) -> i64 {
    v.round_ties_even() as i64
}

/// Python's floor division for integers.
pub fn floordiv(a: i64, b: i64) -> i64 {
    a.div_euclid(b) - if b < 0 && a.rem_euclid(b) != 0 { 1 } else { 0 }
}

/// Python's `a // b` for floats (floatobject.c `_float_div_mod`), which can differ from
/// `(a / b).floor()` by one when the division rounds up to a whole number.
pub fn float_floordiv(vx: f64, wx: f64) -> f64 {
    let mut m = vx % wx;
    let mut div = (vx - m) / wx;
    if m != 0.0 {
        if (wx < 0.0) != (m < 0.0) {
            m += wx;
            div -= 1.0;
        }
    }
    let _ = m;
    if div != 0.0 {
        let mut fd = div.floor();
        if div - fd > 0.5 {
            fd += 1.0;
        }
        fd
    } else {
        0.0f64.copysign(vx / wx)
    }
}

/// `f"{s:<{w}}"`: pad on the right to w characters.
pub fn ljust(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - n))
    }
}

/// `f"{s:>{w}}"`: pad on the left to w characters.
pub fn rjust(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w {
        s.to_string()
    } else {
        format!("{}{s}", " ".repeat(w - n))
    }
}

/// `s[a:b]` by characters (a and b clamp to the length).
pub fn slice(s: &str, a: usize, b: usize) -> String {
    s.chars().skip(a).take(b.saturating_sub(a)).collect()
}

/// Python's `str.lower()`.
pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// `Path.read_text(encoding="utf-8")`: universal newlines (`\r\n` and `\r` read as `\n`).
pub fn read_text(p: &std::path::Path) -> std::io::Result<String> {
    let t = std::fs::read_to_string(p)?;
    Ok(if t.contains('\r') { t.replace("\r\n", "\n").replace('\r', "\n") } else { t })
}

// ---------------------------------------------------------------- strings
/// Python's `repr(str)`.
pub fn repr_s(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (0x80..0xa0).contains(&(c as u32)) => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// `json.dumps(s, ensure_ascii=...)` for a string.
pub fn json_str(s: &str, ascii: bool) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if ascii && (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Python's `', '.join(...)` of `repr`s inside brackets: `['a', 'b']`.
pub fn repr_list_s(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|s| repr_s(s)).collect::<Vec<_>>().join(", "))
}

// ---------------------------------------------------------------- dynamic values
/// A value as Python holds it after `tomllib.loads` or `json.loads`.
#[derive(Clone, Debug)]
pub enum PyVal {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<PyVal>),
    Dict(IndexMap<String, PyVal>),
}

impl PartialEq for PyVal {
    fn eq(&self, o: &PyVal) -> bool {
        use PyVal::*;
        match (self, o) {
            (None, None) => true,
            (Bool(a), Bool(b)) => a == b,
            (Str(a), Str(b)) => a == b,
            (List(a), List(b)) => a == b,
            (Dict(a), Dict(b)) => a.len() == b.len() && a.iter().all(|(k, v)| b.get(k) == Some(v)),
            _ => match (self.as_num(), o.as_num()) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            },
        }
    }
}

impl PyVal {
    /// The number (bools count, as in Python).
    pub fn as_num(&self) -> Option<f64> {
        match self {
            PyVal::Int(i) => Some(*i as f64),
            PyVal::Float(f) => Some(*f),
            PyVal::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let PyVal::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn get(&self, k: &str) -> Option<&PyVal> {
        if let PyVal::Dict(d) = self {
            d.get(k)
        } else {
            None
        }
    }
    pub fn truthy(&self) -> bool {
        match self {
            PyVal::None => false,
            PyVal::Bool(b) => *b,
            PyVal::Int(i) => *i != 0,
            PyVal::Float(f) => *f != 0.0,
            PyVal::Str(s) => !s.is_empty(),
            PyVal::List(l) => !l.is_empty(),
            PyVal::Dict(d) => !d.is_empty(),
        }
    }
    /// `repr(v)`.
    pub fn repr(&self) -> String {
        match self {
            PyVal::None => "None".into(),
            PyVal::Bool(b) => if *b { "True".into() } else { "False".into() },
            PyVal::Int(i) => i.to_string(),
            PyVal::Float(f) => repr_f(*f),
            PyVal::Str(s) => repr_s(s),
            PyVal::List(l) => format!("[{}]", l.iter().map(|x| x.repr()).collect::<Vec<_>>().join(", ")),
            PyVal::Dict(d) => format!(
                "{{{}}}",
                d.iter().map(|(k, v)| format!("{}: {}", repr_s(k), v.repr())).collect::<Vec<_>>().join(", ")
            ),
        }
    }
    /// `str(v)`.
    pub fn str(&self) -> String {
        match self {
            PyVal::Str(s) => s.clone(),
            _ => self.repr(),
        }
    }
    /// `json.dumps(v, ensure_ascii=ascii)`.
    pub fn json(&self, ascii: bool) -> String {
        match self {
            PyVal::None => "null".into(),
            PyVal::Bool(b) => if *b { "true".into() } else { "false".into() },
            PyVal::Int(i) => i.to_string(),
            PyVal::Float(f) => {
                if f.is_nan() {
                    "NaN".into()
                } else if f.is_infinite() {
                    if *f > 0.0 { "Infinity".into() } else { "-Infinity".into() }
                } else {
                    repr_f(*f)
                }
            }
            PyVal::Str(s) => json_str(s, ascii),
            PyVal::List(l) => format!("[{}]", l.iter().map(|x| x.json(ascii)).collect::<Vec<_>>().join(", ")),
            PyVal::Dict(d) => format!(
                "{{{}}}",
                d.iter().map(|(k, v)| format!("{}: {}", json_str(k, ascii), v.json(ascii))).collect::<Vec<_>>().join(", ")
            ),
        }
    }
    pub fn from_toml(v: &toml::Value) -> PyVal {
        match v {
            toml::Value::String(s) => PyVal::Str(s.clone()),
            toml::Value::Integer(i) => PyVal::Int(*i),
            toml::Value::Float(f) => PyVal::Float(*f),
            toml::Value::Boolean(b) => PyVal::Bool(*b),
            toml::Value::Datetime(d) => PyVal::Str(d.to_string()),
            toml::Value::Array(a) => PyVal::List(a.iter().map(PyVal::from_toml).collect()),
            toml::Value::Table(t) => PyVal::Dict(t.iter().map(|(k, v)| (k.clone(), PyVal::from_toml(v))).collect()),
        }
    }
    pub fn from_json(v: &serde_json::Value) -> PyVal {
        match v {
            serde_json::Value::Null => PyVal::None,
            serde_json::Value::Bool(b) => PyVal::Bool(*b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    PyVal::Int(i)
                } else {
                    PyVal::Float(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            serde_json::Value::String(s) => PyVal::Str(s.clone()),
            serde_json::Value::Array(a) => PyVal::List(a.iter().map(PyVal::from_json).collect()),
            serde_json::Value::Object(o) => PyVal::Dict(o.iter().map(|(k, v)| (k.clone(), PyVal::from_json(v))).collect()),
        }
    }
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            PyVal::None => serde_json::Value::Null,
            PyVal::Bool(b) => serde_json::Value::Bool(*b),
            PyVal::Int(i) => serde_json::Value::from(*i),
            PyVal::Float(f) => serde_json::Number::from_f64(*f).map(serde_json::Value::Number).unwrap_or(serde_json::Value::Null),
            PyVal::Str(s) => serde_json::Value::String(s.clone()),
            PyVal::List(l) => serde_json::Value::Array(l.iter().map(|x| x.to_json()).collect()),
            PyVal::Dict(d) => serde_json::Value::Object(d.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_python() {
        assert_eq!(g(140.0), "140");
        assert_eq!(g(0.5), "0.5");
        assert_eq!(g(1e-5), "1e-05");
        assert_eq!(g(1234567.0), "1.23457e+06");
        assert_eq!(g(-0.0), "-0");
        assert_eq!(pg(-3.0), "-3");
        assert_eq!(pg(0.0), "+0");
        assert_eq!(pg(2.5), "+2.5");
        assert_eq!(fmt_g_prec(35.00000000000001, 4, false), "35");
        assert_eq!(fmt_g_prec(0.0625, 4, false), "0.0625");
        assert_eq!(fmt_g_prec(1.23456, 4, false), "1.235");
        assert_eq!(repr_f(1.0), "1.0");
        assert_eq!(repr_f(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(repr_f(1e16), "1e+16");
        assert_eq!(repr_f(1e15), "1000000000000000.0");
        assert_eq!(repr_f(1e-5), "1e-05");
        assert_eq!(repr_f(0.0001), "0.0001");
        assert_eq!(repr_f(-2.5), "-2.5");
        assert_eq!(f(0.125, 2), "0.12");
        assert_eq!(f(2.5, 0), "2");
        assert_eq!(f(0.35, 1), "0.3");
        assert_eq!(f(-0.0, 1), "-0.0");
        assert_eq!(pf(0.5, 2), "+0.50");
        assert_eq!(round(2.675, 2), 2.67);
        assert_eq!(round(0.125, 2), 0.12);
        assert_eq!(round0(2.5), 2);
        assert_eq!(repr_s("a'b"), "\"a'b\"");
        assert_eq!(repr_s("ab"), "'ab'");
        assert_eq!(json_str("é\n", false), "\"é\\n\"");
        assert_eq!(json_str("é", true), "\"\\u00e9\"");
        assert_eq!(splitlines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
        assert_eq!(splitlines("a\n\nb"), vec!["a", "", "b"]);
        assert_eq!(parse_float("1_000"), Some(1000.0));
        assert_eq!(parse_float(" 2.5 "), Some(2.5));
        assert_eq!(parse_float("abc"), None);
        assert_eq!(floordiv(-1, 12), -1);
    }
}
