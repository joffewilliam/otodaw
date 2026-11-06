//! Python's difflib.get_close_matches (SequenceMatcher ratio), for "did you mean" hints.

use std::collections::{HashMap, HashSet};

struct Matcher {
    a: Vec<char>,
    b: Vec<char>,
    b2j: HashMap<char, Vec<usize>>,
}

impl Matcher {
    fn new(a: &str, b: &str) -> Matcher {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
        for (i, c) in b.iter().enumerate() {
            b2j.entry(*c).or_default().push(i);
        }
        // autojunk: popular elements of a long b are junk
        let n = b.len();
        if n >= 200 {
            let ntest = n / 100 + 1;
            let popular: HashSet<char> = b2j.iter().filter(|(_, v)| v.len() > ntest).map(|(k, _)| *k).collect();
            for c in popular {
                b2j.remove(&c);
            }
        }
        Matcher { a, b, b2j }
    }

    fn longest(&self, alo: usize, ahi: usize, blo: usize, bhi: usize) -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for i in alo..ahi {
            let mut newj2len: HashMap<usize, usize> = HashMap::new();
            if let Some(js) = self.b2j.get(&self.a[i]) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j2len.get(&(j.wrapping_sub(1))).copied().unwrap_or(0) + 1;
                    let k = if j == 0 { 1 } else { k };
                    newj2len.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = newj2len;
        }
        // No isjunk function, so the junk set is empty: Python's first pair of loops extends over
        // any equal elements (popular ones included) and the second pair never runs.
        while besti > alo && bestj > blo && self.a[besti - 1] == self.b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi && bestj + bestsize < bhi && self.a[besti + bestsize] == self.b[bestj + bestsize] {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    }

    fn matches(&self) -> usize {
        let mut queue = vec![(0, self.a.len(), 0, self.b.len())];
        let mut total = 0;
        while let Some((alo, ahi, blo, bhi)) = queue.pop() {
            let (i, j, k) = self.longest(alo, ahi, blo, bhi);
            if k > 0 {
                total += k;
                if alo < i && blo < j {
                    queue.push((alo, i, blo, j));
                }
                if i + k < ahi && j + k < bhi {
                    queue.push((i + k, ahi, j + k, bhi));
                }
            }
        }
        total
    }

    fn ratio(&self) -> f64 {
        let t = self.a.len() + self.b.len();
        if t == 0 {
            1.0
        } else {
            2.0 * self.matches() as f64 / t as f64
        }
    }

    fn quick_ratio(&self) -> f64 {
        let mut avail: HashMap<char, i64> = HashMap::new();
        for c in &self.b {
            *avail.entry(*c).or_default() += 1;
        }
        let mut m = 0;
        for c in &self.a {
            let n = avail.entry(*c).or_default();
            if *n > 0 {
                m += 1;
            }
            *n -= 1;
        }
        let t = self.a.len() + self.b.len();
        if t == 0 {
            1.0
        } else {
            2.0 * m as f64 / t as f64
        }
    }

    fn real_quick_ratio(&self) -> f64 {
        let t = self.a.len() + self.b.len();
        if t == 0 {
            1.0
        } else {
            2.0 * self.a.len().min(self.b.len()) as f64 / t as f64
        }
    }
}

/// difflib.get_close_matches(word, possibilities, n, cutoff).
pub fn get_close_matches(word: &str, possibilities: &[&str], n: usize, cutoff: f64) -> Vec<String> {
    let mut result: Vec<(f64, String)> = vec![];
    for x in possibilities {
        let s = Matcher::new(x, word);
        if s.real_quick_ratio() >= cutoff && s.quick_ratio() >= cutoff {
            let r = s.ratio();
            if r >= cutoff {
                result.push((r, x.to_string()));
            }
        }
    }
    result.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then_with(|| b.1.cmp(&a.1)));
    result.into_iter().take(n).map(|(_, x)| x).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close() {
        assert_eq!(get_close_matches("trak", &["track", "clip", "tracks"], 3, 0.6), vec!["track", "tracks"]);
        assert_eq!(get_close_matches("appel", &["ape", "apple", "peach", "puppy"], 3, 0.6), vec!["apple", "ape"]);
    }
}
