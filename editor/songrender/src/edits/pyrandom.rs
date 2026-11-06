//! Python's `random.Random` (Mersenne Twister MT19937, CPython 3.11), so a Surge recipe drawn with
//! a seed gets the numbers Python's `framework/sound.py` draws: `random`, `uniform`, `randint`,
//! `choice`, `choices` with weights.

const N: usize = 624;
const M: usize = 397;

pub struct PyRandom {
    mt: [u32; N],
    i: usize,
}

impl PyRandom {
    /// `random.Random(seed)` for an int seed: the absolute value as 32-bit words, low word first.
    pub fn new(seed: i64) -> PyRandom {
        let mut v = seed.unsigned_abs();
        let mut key = vec![];
        while v > 0 {
            key.push((v & 0xffff_ffff) as u32);
            v >>= 32;
        }
        if key.is_empty() {
            key.push(0);
        }
        let mut r = PyRandom { mt: [0; N], i: N + 1 };
        r.init_by_array(&key);
        r
    }

    fn init_genrand(&mut self, s: u32) {
        self.mt[0] = s;
        for i in 1..N {
            let p = self.mt[i - 1];
            self.mt[i] = 1812433253u32.wrapping_mul(p ^ (p >> 30)).wrapping_add(i as u32);
        }
        self.i = N;
    }

    fn init_by_array(&mut self, key: &[u32]) {
        self.init_genrand(19650218);
        let (mut i, mut j) = (1usize, 0usize);
        let mut k = N.max(key.len());
        while k > 0 {
            let p = self.mt[i - 1];
            self.mt[i] = (self.mt[i] ^ (p ^ (p >> 30)).wrapping_mul(1664525)).wrapping_add(key[j]).wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                self.mt[0] = self.mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
            k -= 1;
        }
        k = N - 1;
        while k > 0 {
            let p = self.mt[i - 1];
            self.mt[i] = (self.mt[i] ^ (p ^ (p >> 30)).wrapping_mul(1566083941)).wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                self.mt[0] = self.mt[N - 1];
                i = 1;
            }
            k -= 1;
        }
        self.mt[0] = 0x8000_0000;
    }

    pub fn genrand_u32(&mut self) -> u32 {
        const MAG: [u32; 2] = [0, 0x9908_b0df];
        if self.i >= N {
            for kk in 0..N {
                let y = (self.mt[kk] & 0x8000_0000) | (self.mt[(kk + 1) % N] & 0x7fff_ffff);
                self.mt[kk] = self.mt[(kk + M) % N] ^ (y >> 1) ^ MAG[(y & 1) as usize];
            }
            self.i = 0;
        }
        let mut y = self.mt[self.i];
        self.i += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// `random()`: 53 bits in [0, 1).
    pub fn random(&mut self) -> f64 {
        let a = (self.genrand_u32() >> 5) as f64;
        let b = (self.genrand_u32() >> 6) as f64;
        (a * 67108864.0 + b) * (1.0 / 9007199254740992.0)
    }

    /// `getrandbits(k)`.
    pub fn getrandbits(&mut self, k: u32) -> u64 {
        if k == 0 {
            return 0;
        }
        if k <= 32 {
            return (self.genrand_u32() >> (32 - k)) as u64;
        }
        // whole words, low word first, the top word cut to the bits left
        let mut out = 0u64;
        let mut left = k;
        let mut shift = 0;
        while left > 0 {
            let mut w = self.genrand_u32() as u64;
            if left < 32 {
                w >>= 32 - left;
            }
            out |= w << shift;
            shift += 32;
            left = left.saturating_sub(32);
        }
        out
    }

    /// `_randbelow(n)` with getrandbits, n >= 1.
    pub fn randbelow(&mut self, n: u64) -> u64 {
        let k = 64 - n.leading_zeros();
        let mut r = self.getrandbits(k);
        while r >= n {
            r = self.getrandbits(k);
        }
        r
    }

    /// `uniform(a, b)`.
    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.random()
    }

    /// `randint(a, b)`, both ends included.
    pub fn randint(&mut self, a: i64, b: i64) -> Result<i64, String> {
        if b < a {
            return Err(format!("empty range in randint({a}, {b})"));
        }
        Ok(a + self.randbelow((b - a + 1) as u64) as i64)
    }

    /// `choice(seq)`: an index.
    pub fn choice(&mut self, len: usize) -> Result<usize, String> {
        if len == 0 {
            return Err("Cannot choose from an empty sequence".into());
        }
        Ok(self.randbelow(len as u64) as usize)
    }

    /// `choices(population, weights=w, k=1)[0]`: an index.
    pub fn choices_weighted(&mut self, weights: &[f64]) -> Result<usize, String> {
        if weights.is_empty() {
            return Err("Cannot choose from an empty population".into());
        }
        let mut cum = Vec::with_capacity(weights.len());
        let mut s = 0.0;
        for w in weights {
            s += w;
            cum.push(s);
        }
        let total = s + 0.0;
        if total <= 0.0 {
            return Err("Total of weights must be greater than zero".into());
        }
        if !total.is_finite() {
            return Err("Total of weights must be finite".into());
        }
        let x = self.random() * total;
        // bisect_right(cum, x, 0, n - 1)
        let hi = weights.len() - 1;
        let (mut lo, mut h) = (0usize, hi);
        while lo < h {
            let mid = (lo + h) / 2;
            if x < cum[mid] {
                h = mid;
            } else {
                lo = mid + 1;
            }
        }
        Ok(lo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values printed by CPython 3.11.9.
    #[test]
    fn matches_cpython() {
        let mut r = PyRandom::new(1);
        assert_eq!(r.random(), 0.13436424411240122);
        assert_eq!(r.random(), 0.8474337369372327);
        assert_eq!(r.random(), 0.763774618976614);
        assert_eq!(PyRandom::new(4).randint(1, 10).unwrap(), 4);
        assert_eq!(PyRandom::new(1).choice(7).unwrap(), 1);
        assert_eq!(PyRandom::new(0).random(), 0.8444218515250481);
        assert_eq!(PyRandom::new(2).uniform(0.2, 0.9), 0.8692239903224745);
        // random.Random(3).choices("abc", weights=[1, 4, 2]) -> "b"; getrandbits(40); a two-word seed
        assert_eq!(PyRandom::new(3).choices_weighted(&[1.0, 4.0, 2.0]).unwrap(), 1);
        assert_eq!(PyRandom::new(5).getrandbits(40), 281848216645);
        assert_eq!(PyRandom::new(123456789012).random(), 0.37701448538609916);
    }
}
