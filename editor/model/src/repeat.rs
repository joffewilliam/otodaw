//! Repeats in note text and step lines, written out when a command takes the text: `(#2 -)*8` is
//! `#2 -` eight times and `x*4` is `x x x x`. The song file holds the written-out text, so nothing
//! that reads a song knows about repeats. A group with no count plays once: `(1 - | 5 -)` only
//! groups. A repeat around the whole text repeats each voice: `(1 - ; 5 -)*4`.

use std::borrow::Cow;

const MAX_TIMES: usize = 512;
const MAX_LEN: usize = 100_000;
const HOW: &str = "a repeat is (1 - 5 -)*4 or x*4";

fn times(digits: &str) -> Result<usize, String> {
    match digits.parse::<usize>() {
        Ok(n) if (1..=MAX_TIMES).contains(&n) => Ok(n),
        _ => Err(format!("a repeat runs 1 to {MAX_TIMES} times, not {digits}")),
    }
}

/// The digits of `*<n>` at the start of `s` (spaces may stand around the `*` when `spaces`), and
/// how many bytes they take. The repeat ends at a space, `|`, `;`, `)` or the end.
fn count(s: &str, spaces: bool) -> Option<(&str, usize)> {
    let skip = |t: &str| if spaces { t.len() - t.trim_start().len() } else { 0 };
    let mut at = skip(s);
    if !s[at..].starts_with('*') {
        return None;
    }
    at += 1;
    at += skip(&s[at..]);
    let n = s[at..].bytes().take_while(u8::is_ascii_digit).count();
    let end = at + n;
    let closed = s[end..].chars().next().map(|c| c.is_whitespace() || "|;)".contains(c)).unwrap_or(true);
    (n > 0 && closed).then(|| (&s[at..end], end))
}

/// `text` with its repeats written out. A group of whole bars (`(1 - | 5 -)*2`, or one that ends
/// in `|`) repeats as bars; any other group repeats inside its bar. Groups may hold groups. A
/// group with no `*<times>` after it is there once. A group that holds voices (`;`) has to be the
/// whole text: each of its voices then repeats as bars.
pub fn expand(text: &str) -> Result<Cow<'_, str>, String> {
    if !text.contains(['(', ')', '*']) {
        return Ok(Cow::Borrowed(text));
    }
    let mut t = text.to_string();
    // groups, innermost first
    while let Some(close) = t.find(')') {
        let Some(open) = t[..close].rfind('(') else { return Err(format!("')' with no '(' before it; {HOW}")) };
        let (n, used) = match count(&t[close + 1..], true) {
            Some((digits, used)) => (times(digits)?, used),
            // a '*' with no count is a mistake; no '*' at all is a group that plays once
            None if t[close + 1..].trim_start().starts_with('*') => {
                return Err(format!("'({})' needs *<times> after it; {HOW}", t[open + 1..close].trim()));
            }
            None => (1, 0),
        };
        let inner = t[open + 1..close].trim();
        if inner.contains(';') {
            // voices repeat together only when the group is the whole text
            if !t[..open].trim().is_empty() || !t[close + 1 + used..].trim().is_empty() {
                return Err(format!(
                    "a repeat that holds ';' has to be the whole text; here, repeat inside each voice: (1 - | 5 -)*4 ; (3 - | 7 -)*4; {HOW}"
                ));
            }
            let mut voices = vec![];
            for v in inner.split(';') {
                let v = v.trim().trim_matches('|').trim();
                if v.is_empty() {
                    return Err(format!("a repeat with an empty voice in it; {HOW}"));
                }
                voices.push(vec![v; n].join(" | "));
            }
            let all = voices.join(" ; ");
            if all.len() > MAX_LEN {
                return Err("the repeats make the text too long".into());
            }
            t = all;
            continue;
        }
        let bars = inner.contains('|');
        let inner = inner.trim_matches('|').trim();
        if inner.is_empty() {
            return Err(format!("a repeat with nothing in it; {HOW}"));
        }
        let all = vec![inner; n].join(if bars { " | " } else { " " });
        if t.len() + all.len() > MAX_LEN {
            return Err("the repeats make the text too long".into());
        }
        t = format!("{} {all} {}", &t[..open], &t[close + 1 + used..]);
    }
    if t.contains('(') {
        return Err(format!("'(' is not closed; {HOW}"));
    }
    // single steps: x*4
    let mut out = String::with_capacity(t.len());
    let mut rest = t.as_str();
    while let Some(star) = rest.find('*') {
        let start = rest[..star].rfind(|c: char| c.is_whitespace() || "|;".contains(c)).map(|i| i + rest[i..].chars().next().map_or(1, char::len_utf8)).unwrap_or(0);
        let tok = &rest[start..star];
        let Some((digits, used)) = count(&rest[star..], false).filter(|_| !tok.is_empty()) else {
            return Err(format!("'*' needs a step before it and a count after it; {HOW}"));
        };
        let n = times(digits)?;
        out.push_str(&rest[..start]);
        out.push_str(&vec![tok; n].join(" "));
        if out.len() > MAX_LEN {
            return Err("the repeats make the text too long".into());
        }
        rest = &rest[star + used..];
    }
    out.push_str(rest);
    Ok(Cow::Owned(out.split_whitespace().collect::<Vec<_>>().join(" ")))
}

/// How far `n` steps are from the nearest count in `allowed`, for an error: `, 2 more than 16`.
pub fn off_by(n: usize, allowed: &[usize]) -> String {
    let Some(&near) = allowed.iter().min_by_key(|&&a| (a.abs_diff(n), std::cmp::Reverse(a))) else { return String::new() };
    if near == n {
        return String::new();
    }
    format!(", {} {} than {near}", near.abs_diff(n), if n > near { "more" } else { "fewer" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(t: &str) -> String {
        expand(t).unwrap().into_owned()
    }

    #[test]
    fn text_with_no_repeat_is_untouched() {
        let t = "1 .  - 5,v90 |  b3' - ; 1 - - -";
        assert!(matches!(expand(t).unwrap(), Cow::Borrowed(s) if s == t));
    }

    #[test]
    fn groups_and_single_steps_are_written_out() {
        assert_eq!(ex("(#2 -)*8"), "#2 - #2 - #2 - #2 - #2 - #2 - #2 - #2 -");
        assert_eq!(ex("(#2 -)*8").split(' ').count(), 16);
        assert_eq!(ex("1 . (5 -) * 2 | -*4"), "1 . 5 - 5 - | - - - -");
        assert_eq!(ex("x@80p-40*2 - x*1"), "x@80p-40 x@80p-40 - x");
        assert_eq!(ex("(x -*3)*2"), "x - - - x - - -");
        assert_eq!(ex("((1 5)*2 -)*2"), "1 5 1 5 - 1 5 1 5 -");
        assert_eq!(ex("1 -; (5 -)*1"), "1 -; 5 -");
    }

    #[test]
    fn a_group_of_bars_repeats_as_bars() {
        assert_eq!(ex("(1 - | 5 -)*2"), "1 - | 5 - | 1 - | 5 -");
        assert_eq!(ex("(x - - - |)*3"), "x - - - | x - - - | x - - -");
        assert_eq!(ex("1 - | ((#2 -)*2 |)*2 | 5"), "1 - | #2 - #2 - | #2 - #2 - | 5");
    }

    #[test]
    fn a_group_with_no_count_plays_once() {
        assert_eq!(ex("(1 -)"), "1 -");
        assert_eq!(ex("(1 - | 5 -) | 3 -"), "1 - | 5 - | 3 -");
        // groups that only group, inside a repeat of bars
        assert_eq!(ex("((1 1') | (6 6'))*2"), "1 1' | 6 6' | 1 1' | 6 6'");
    }

    #[test]
    fn a_repeat_around_the_whole_text_repeats_each_voice() {
        assert_eq!(ex("(1 - | 5 - ; 3 - | 7 -)*2"), "1 - | 5 - | 1 - | 5 - ; 3 - | 7 - | 3 - | 7 -");
        assert_eq!(ex(" ( 1 - ; (3 5)*2 ) * 2 "), "1 - | 1 - ; 3 5 3 5 | 3 5 3 5");
        // not the whole text: the error shows the form that works
        for t in ["1 - | (1 - ; 5 -)*2", "(1 - ; 5 -)*2 | 1 -", "((1 ; 5)*2 | 3)*2"] {
            let e = expand(t).unwrap_err();
            assert!(e.contains("has to be the whole text") && e.contains("(1 - | 5 -)*4 ; (3 - | 7 -)*4"), "{t}: {e}");
        }
        assert!(expand("(1 - ; )*2").unwrap_err().contains("empty voice"));
    }

    #[test]
    fn a_bad_repeat_says_how_one_is_written() {
        for (t, want) in [
            ("(1 -)*", "needs *<times>"),
            ("(1 -)*2x", "needs *<times>"),
            ("(1 -", "is not closed"),
            ("1 -)*2", "no '('"),
            ("()*2", "nothing in it"),
            ("(1 -)*0", "1 to 512 times"),
            ("x*999", "1 to 512 times"),
            ("* 4", "needs a step before it"),
            ("x*", "needs a step before it"),
            ("x*4p", "needs a step before it"),
            ("(x*512)*512", "too long"),
        ] {
            let e = expand(t).unwrap_err();
            assert!(e.contains(want), "{t}: {e}");
        }
    }

    #[test]
    fn off_by_names_the_nearest_count() {
        let a = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32];
        assert_eq!(off_by(18, &a), ", 2 more than 16");
        assert_eq!(off_by(17, &a), ", 1 more than 16");
        assert_eq!(off_by(15, &a), ", 1 fewer than 16");
        assert_eq!(off_by(14, &a), ", 2 fewer than 16");
        assert_eq!(off_by(40, &a), ", 8 more than 32");
        assert_eq!(off_by(16, &a), "");
    }
}
