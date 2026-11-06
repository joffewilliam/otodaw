//! A plain radix-2 complex FFT, for building wavetables off the audio thread.

/// In-place forward FFT (sign -1); `re.len()` must be a power of two.
pub fn fft(re: &mut [f64], im: &mut [f64]) {
    transform(re, im, -1.0);
}

/// In-place inverse FFT, scaled by 1/n.
pub fn ifft(re: &mut [f64], im: &mut [f64]) {
    transform(re, im, 1.0);
    let n = re.len() as f64;
    for (a, b) in re.iter_mut().zip(im.iter_mut()) {
        *a /= n;
        *b /= n;
    }
}

fn transform(re: &mut [f64], im: &mut [f64], sign: f64) {
    let n = re.len();
    assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = sign * 2.0 * std::f64::consts::PI / len as f64;
        let (wr, wi) = (ang.cos(), ang.sin());
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f64, 0.0f64);
            for k in 0..len / 2 {
                let a = s + k;
                let b = a + len / 2;
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let t = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = t;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_a_known_bin() {
        let n = 64;
        let mut re: Vec<f64> = (0..n).map(|i| (2.0 * std::f64::consts::PI * 3.0 * i as f64 / n as f64).cos()).collect();
        let orig = re.clone();
        let mut im = vec![0.0; n];
        fft(&mut re, &mut im);
        assert!((re[3] - 32.0).abs() < 1e-9 && (re[61] - 32.0).abs() < 1e-9);
        ifft(&mut re, &mut im);
        for (a, b) in re.iter().zip(&orig) {
            assert!((a - b).abs() < 1e-12);
        }
    }
}
