//! Basic sample measurements. PCM is channel-interleaved; only the first 30 seconds are analysed.
//! Loudness uses the same BS.1770 filters and 3-second / 0.5-second windows as sample_analysis.py.
#[derive(Clone, Debug)]
pub struct Levels {
    pub frames: usize, pub channels: usize, pub sample_rate: u32, pub analysed_frames: usize,
    pub peak_db: f64, pub rms_db: f64, pub loudness: Option<f64>, pub stereo: Option<&'static str>, pub width: Option<f64>,
}
#[derive(Clone,Copy)]
struct Biquad { b:[f64;3], a:[f64;2], x:[f64;2], y:[f64;2] }
impl Biquad {
    fn new(b:[f64;3],a:[f64;2])->Self { Self{b,a,x:[0.0;2],y:[0.0;2]} }
    fn process(&mut self,x:f64)->f64 {
        let y=self.b[0]*x+self.b[1]*self.x[0]+self.b[2]*self.x[1]-self.a[0]*self.y[0]-self.a[1]*self.y[1];
        self.x=[x,self.x[0]]; self.y=[y,self.y[0]]; y
    }
}
fn filters(sr:f64)->[Biquad;2] {
    let (g,q,fc)=(3.99984385397_f64,0.7071752369554193_f64,1681.9744509555319_f64);
    let k=(std::f64::consts::PI*fc/sr).tan(); let vh=10_f64.powf(g/20.0); let vb=vh.powf(0.4996667741545416); let a=1.0+k/q+k*k;
    let shelf=Biquad::new([(vh+vb*k/q+k*k)/a,2.0*(k*k-vh)/a,(vh-vb*k/q+k*k)/a],[2.0*(k*k-1.0)/a,(1.0-k/q+k*k)/a]);
    let (q,fc)=(0.5003270373253953_f64,38.13547087613982_f64); let k=(std::f64::consts::PI*fc/sr).tan(); let a=1.0+k/q+k*k;
    [shelf,Biquad::new([1.0,-2.0,1.0],[2.0*(k*k-1.0)/a,(1.0-k/q+k*k)/a])]
}
fn round(v:f64,n:i32)->f64 { crate::dsp::round_py(v,n as usize) }
fn db(v:f64)->f64 { 20.0*v.max(1e-10).log10() }
/// Returns level measurements, leaving pitch, tempo and spectrum to the other analysis stages.
pub fn measure_levels(samples:&[f32], channels:usize, sr:u32)->Result<Levels,String> {
    if channels==0 || sr==0 || samples.len()%channels!=0 { return Err("Invalid PCM format".into()); }
    let frames=samples.len()/channels; if frames==0 { return Err("empty file".into()); }
    let analysed=frames.min(sr as usize*30);
    let mut peak=0.0_f64; let mut mono_sum=0.0; let mut mid_sum=0.0; let mut side_sum=0.0;
    let mut banks=vec![filters(sr as f64);channels]; let mut energy=Vec::with_capacity(analysed);
    for frame in samples[..analysed*channels].chunks_exact(channels) {
        let val=|v:f32| if v.is_finite(){v as f64}else{0.0};
        let mono=(frame.iter().map(|&v|val(v) as f32).fold(0.0f32,|a,b|a+b)/channels as f32) as f64;
        mono_sum+=mono*mono;
        if channels>=2 { let l=val(frame[0]); let r=val(frame[1]); mid_sum+=((l+r)*0.5).powi(2); side_sum+=((l-r)*0.5).powi(2); }
        let mut sum=0.0;
        for (i,&v) in frame.iter().enumerate() { let x=val(v); peak=peak.max(x.abs()); let y=banks[i][0].process(x); let y=banks[i][1].process(y); sum+=y*y; }
        energy.push(sum);
    }
    let (loudness,stereo,width)=if peak<1e-5 {(None,None,None)} else {
        let w=(sr as usize)*3; let maximum=if analysed<=w {energy.iter().sum::<f64>()/analysed as f64} else {
            let mut sum=energy[..w].iter().sum::<f64>(); let mut max=sum/w as f64; let step=(sr as usize/2).max(1); let mut start=0;
            while start+step+w<=analysed { for i in start..start+step {sum+=energy[i+w]-energy[i];} start+=step; max=max.max(sum/w as f64); } max
        };
        let loud=if maximum<=1e-14 {-120.0}else{-0.691+10.0*maximum.log10()};
        let (st,wi)=if channels<2 {("mono",0.0)} else {let mid=(mid_sum/analysed as f64).sqrt(); let side=(side_sum/analysed as f64).sqrt(); (if side<mid*10_f64.powf(-50.0/20.0){"mono"}else{"stereo"},side/(mid+side+1e-12))};
        (Some(round(loud,2)),Some(st),Some(round(wi,3)))
    };
    Ok(Levels{frames,channels,sample_rate:sr,analysed_frames:analysed,peak_db:round(db(peak),2),rms_db:round(db((mono_sum/analysed as f64).sqrt()),2),loudness,stereo,width})
}

use crate::dsp::{decimate_to, frames_of, rfftfreq, round_py, RealFft};
use serde_json::{json, Map, Value};

/// Longest part of a file that is analysed, in seconds.
pub const MAX_S: f64 = 30.0;
const BAR_SUPPORT_MIN: f64 = 0.35;
const KS_MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const KS_MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
const BAR_PRIOR: [(u32, f64); 12] = [(1, 0.7), (2, 0.85), (3, 0.5), (4, 1.0), (6, 0.5), (8, 1.0), (12, 0.5), (16, 0.9), (24, 0.4), (32, 0.7), (48, 0.3), (64, 0.4)];

fn argmax(v: &[f64]) -> usize {
    let mut b = 0;
    for i in 1..v.len() {
        if v[i] > v[b] {
            b = i;
        }
    }
    b
}

/// Direct-form YIN on one frame, as `_yin_frame`. Returns (frequency, confidence).
fn yin_frame(x: &[f64], sr: f64, fmin: f64, fmax: f64, w: usize) -> (Option<f64>, f64) {
    let tau_max = (sr / fmin) as usize;
    let tau_min = ((sr / fmax) as usize).max(2);
    let b = &x[..w + tau_max + 1];
    let mut cs = vec![0.0; b.len() + 1];
    for i in 0..b.len() {
        cs[i + 1] = cs[i] + b[i] * b[i];
    }
    let e0 = cs[w];
    let mut d = vec![0.0; tau_max + 1];
    for tau in 1..=tau_max {
        let r: f64 = (0..w).map(|i| x[i] * b[i + tau]).sum();
        let e_tau = cs[(tau + w).min(b.len())] - cs[tau.min(b.len())];
        d[tau] = e0 + e_tau - 2.0 * r;
    }
    let mut cm = vec![1.0; tau_max + 1];
    let mut run = 0.0;
    for tau in 1..=tau_max {
        run += d[tau];
        cm[tau] = d[tau] * tau as f64 / run.max(1e-12);
    }
    let mut t = None;
    for mut i in tau_min..tau_max {
        if cm[i] < 0.15 {
            while i + 1 < tau_max && cm[i + 1] < cm[i] {
                i += 1;
            }
            t = Some(i);
            break;
        }
    }
    let t = match t {
        Some(t) => t,
        None => {
            let mut best = tau_min;
            for i in tau_min + 1..tau_max {
                if cm[i] < cm[best] {
                    best = i;
                }
            }
            if cm[best] > 0.35 {
                return (None, 0.0);
            }
            best
        }
    };
    let tf = if t >= 1 && t < tau_max {
        let (y0, y1, y2) = (cm[t - 1], cm[t], cm[t + 1]);
        let den = y0 - 2.0 * y1 + y2;
        let off = if den.abs() > 1e-12 { 0.5 * (y0 - y2) / den } else { 0.0 };
        t as f64 + off.clamp(-1.0, 1.0)
    } else {
        t as f64
    };
    (Some(sr / tf), (1.0 - cm[t]).max(0.0))
}

/// Pitch of the steady part of a one-shot: (MIDI number, confidence) or (None, 0).
fn yin_pitch(x: &[f32], rate: f64) -> (Option<f64>, f64) {
    let (fmin, fmax) = (30.0, 2000.0);
    let w = if rate < 16000.0 { 1024 } else { 2048 };
    let need = w + (rate / fmin) as usize + 2;
    let blk = ((rate * 0.01) as usize).max(1);
    let nb = x.len() / blk;
    if nb < 2 {
        return (None, 0.0);
    }
    let env: Vec<f64> = (0..nb)
        .map(|k| ((x[k * blk..(k + 1) * blk].iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>()) / blk as f64).sqrt() + 1e-9)
        .collect();
    let pk = argmax(&env);
    if env[pk] < 1e-4 {
        return (None, 0.0);
    }
    let mut start = pk * blk + (0.02 * rate) as usize;
    let mut stop = nb;
    for i in pk + 1..nb {
        if env[i] < env[pk] * 10f64.powf(-30.0 / 20.0) {
            stop = i;
            break;
        }
    }
    let mut end = (stop * blk).min(start + (1.5 * rate) as usize).min(x.len());
    if (end as i64 - start as i64) < (w / 2) as i64 {
        start = (pk * blk).min(x.len().saturating_sub(w / 2));
        end = x.len();
    }
    let start = start.min(end);
    let mut seg: Vec<f64> = x[start..end].iter().map(|&v| v as f64).collect();
    if seg.len() < need {
        seg.resize(need, 0.0);
    }
    let hop = ((rate * 0.09) as usize).max(1);
    let mut res: Vec<(Option<f64>, f64)> = vec![];
    let last = (seg.len() - need + 1).max(1);
    let mut s = 0;
    while s < last {
        let (f, c) = yin_frame(&seg[s..s + need], rate, fmin, fmax, w);
        res.push(match f {
            Some(f) if c >= 0.7 => (Some(69.0 + 12.0 * (f / 440.0).log2()), c),
            Some(_) => (None, c),
            None => (None, 0.0),
        });
        if res.len() >= 14 {
            break;
        }
        s += hop;
    }
    if res.is_empty() {
        return (None, 0.0);
    }
    let voiced: Vec<(f64, f64)> = res.iter().filter_map(|&(m, c)| m.map(|m| (m, c))).collect();
    if voiced.is_empty() {
        return (None, 0.0);
    }
    let mut best: Vec<(f64, f64)> = vec![];
    let mut best_w = 0.0;
    for &(m0, _) in &voiced {
        let grp: Vec<(f64, f64)> = voiced.iter().copied().filter(|(m, _)| (m - m0).abs() < 0.5).collect();
        let wsum: f64 = grp.iter().map(|g| g.1).sum();
        if wsum > best_w {
            best_w = wsum;
            best = grp;
        }
    }
    let mut ms: Vec<f64> = best.iter().map(|g| g.0).collect();
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = ms.len();
    let midi = if n % 2 == 1 { ms[n / 2] } else { (ms[n / 2 - 1] + ms[n / 2]) / 2.0 };
    let conf = (best.len() as f64 / res.len() as f64) * (best.iter().map(|g| g.1).sum::<f64>() / best.len() as f64);
    (Some(midi), conf.min(1.0))
}

fn corr(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for i in 0..a.len() {
        let (x, y) = (a[i] - ma, b[i] - mb);
        sab += x * y;
        saa += x * x;
        sbb += y * y;
    }
    sab / (saa * sbb).sqrt()
}

/// Krumhansl-Schmuckler key: (root pitch class, mode, correlation).
fn chroma_key(x: &[f32], rate: f64) -> (Option<usize>, Option<&'static str>, f64) {
    let n = 8192;
    let frames = frames_of(x, n, n / 2);
    let mut fft = RealFft::new(n);
    let mut mag = vec![0.0f64; n / 2 + 1];
    for fr in &frames {
        for (m, v) in mag.iter_mut().zip(fft.magnitudes(fr)) {
            *m += (v as f32).sqrt() as f64;
        }
    }
    let f = rfftfreq(n, rate);
    let mut ch = [0.0f64; 12];
    for (k, &fk) in f.iter().enumerate() {
        if (65.0..=1000.0).contains(&fk) {
            let pc = ((12.0 * (fk / 440.0).log2()).round_ties_even() as i64 + 9).rem_euclid(12) as usize;
            ch[pc] += mag[k];
        }
    }
    let mean = ch.iter().sum::<f64>() / 12.0;
    let std = (ch.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / 12.0).sqrt();
    if ch.iter().sum::<f64>() <= 0.0 || std == 0.0 {
        return (None, None, 0.0);
    }
    let mut best = (-2.0, 0usize, "major");
    for (mode, prof) in [("major", &KS_MAJOR), ("minor", &KS_MINOR)] {
        for r in 0..12 {
            let rolled: Vec<f64> = (0..12).map(|i| prof[(i + 12 - r) % 12]).collect();
            let c = corr(&ch, &rolled);
            if c > best.0 {
                best = (c, r, mode);
            }
        }
    }
    (Some(best.1), Some(best.2), best.0.max(0.0))
}

fn dominant_pitch_class(x: &[f32], rate: f64) -> Option<usize> {
    let n = 8192;
    let frames = frames_of(x, n, n / 2);
    let mut fft = RealFft::new(n);
    let mut mag = vec![0.0f64; n / 2 + 1];
    for fr in &frames {
        for (m, v) in mag.iter_mut().zip(fft.magnitudes(fr)) {
            *m += v as f32 as f64;
        }
    }
    let f = rfftfreq(n, rate);
    let idx: Vec<usize> = (0..f.len()).filter(|&k| (40.0..=400.0).contains(&f[k])).collect();
    if idx.is_empty() {
        return None;
    }
    let mut b = idx[0];
    for &k in &idx {
        if mag[k] > mag[b] {
            b = k;
        }
    }
    if mag[b] <= 0.0 {
        return None;
    }
    Some(((12.0 * (f[b] / 440.0).log2()).round_ties_even() as i64 + 9).rem_euclid(12) as usize)
}

fn tempo_prior(bpm: f64) -> f64 {
    (-0.5 * ((bpm / 125.0).log2() / 0.7).powi(2)).exp()
}

/// Tempo from onset autocorrelation: (bpm, bars, strength, how).
fn estimate_tempo(x: &[f32], rate: f64, length_s: f64) -> (Option<f64>, Option<u32>, f64, Option<&'static str>) {
    let (n, hop) = (1024usize, 128usize);
    if x.len() < n * 2 {
        return (None, None, 0.0, None);
    }
    let frames = frames_of(x, n, hop);
    let mut fft = RealFft::new(n);
    let lm: Vec<Vec<f32>> = frames
        .iter()
        .map(|f| fft.magnitudes(f).into_iter().map(|m| (30.0 * (m as f32) as f64).ln_1p() as f32).collect())
        .collect();
    let mut flux: Vec<f32> = (1..lm.len()).map(|t| lm[t].iter().zip(&lm[t - 1]).map(|(a, b)| (a - b).max(0.0)).sum::<f32>()).collect();
    let mean = flux.iter().sum::<f32>() / flux.len() as f32;
    for v in &mut flux {
        *v -= mean;
    }
    if flux.iter().all(|v| (*v as f64).abs() <= 1e-8) {
        return (None, None, 0.0, None);
    }
    let t = flux.len();
    let fx: Vec<f64> = flux.iter().map(|&v| v as f64).collect();
    let mut ac: Vec<f64> = (0..t).map(|lag| (0..t - lag).map(|i| fx[i] * fx[i + lag]).sum()).collect();
    let a0 = ac[0];
    for v in &mut ac {
        *v /= a0;
    }
    let hop_s = hop as f64 / rate;
    let ac_at = |bpm: f64| -> f64 {
        let lag = 60.0 / bpm / hop_s;
        if lag >= (t - 1) as f64 {
            return 0.0;
        }
        let i = lag.floor() as usize;
        let fr = lag - i as f64;
        if i + 1 >= t {
            ac[t - 1]
        } else {
            ac[i] * (1.0 - fr) + ac[i + 1] * fr
        }
    };
    let score = |bpm: f64| -> f64 {
        let (mut s, mut ws) = (ac_at(bpm), 1.0);
        for (m, wt) in [(2.0, 0.5), (4.0, 0.25)] {
            if 60.0 / bpm * m / hop_s < (t - 1) as f64 {
                s += wt * ac_at(bpm / m);
                ws += wt;
            }
        }
        s / ws
    };
    let count = ((210.01f64 - 55.0) / 0.25).ceil() as usize;
    let grid: Vec<f64> = (0..count).map(|k| 55.0 + 0.25 * k as f64).collect();
    let sc: Vec<f64> = grid.iter().map(|&b| score(b)).collect();
    let wsc: Vec<f64> = grid.iter().zip(&sc).map(|(&b, &s)| s * tempo_prior(b)).collect();
    let onset_bpm = grid[argmax(&wsc)];
    let strength = ac_at(onset_bpm).clamp(0.0, 1.0);
    if length_s > 0.5 {
        let top = sc.iter().cloned().fold(f64::MIN, f64::max).max(1e-9);
        let mut cands: Vec<(f64, f64, u32, f64)> = vec![];
        for (bars, prior) in BAR_PRIOR {
            let b = 240.0 * bars as f64 / length_s;
            if !(60.0..=200.0).contains(&b) {
                continue;
            }
            let sup = [-0.01, 0.0, 0.01].iter().map(|e| score(b * (1.0 + e))).fold(f64::MIN, f64::max) / top;
            cands.push((prior * tempo_prior(b) * (0.4 + sup), b, bars, sup));
        }
        if !cands.is_empty() {
            let mut best = cands[0];
            for c in &cands[1..] {
                if (c.0, c.1, c.2 as f64) > (best.0, best.1, best.2 as f64) {
                    best = *c;
                }
            }
            if top < 0.05 || best.3 >= BAR_SUPPORT_MIN {
                return (Some(best.1), Some(best.2), strength, Some("bars+onset"));
            }
        }
    }
    (Some(onset_bpm), None, strength, Some("onset"))
}

/// Measures decoded PCM (channel-interleaved, already limited to the analysed part) like `measure_file`.
pub fn measure_pcm(samples: &[f32], channels: usize, sr: u32, total_frames: u64) -> Value {
    let lv = match measure_levels(samples, channels, sr) {
        Ok(l) => l,
        Err(e) => return json!({"error": e}),
    };
    let srf = sr as f64;
    let mut m = Map::new();
    m.insert("sr".into(), json!(sr));
    m.insert("ch".into(), json!(channels));
    m.insert("frames".into(), json!(total_frames));
    m.insert("length_s".into(), json!(round_py(total_frames as f64 / srf, 4)));
    m.insert("analysed_s".into(), json!(round_py(lv.analysed_frames as f64 / srf, 3)));
    m.insert("peak_db".into(), json!(lv.peak_db));
    m.insert("rms_db".into(), json!(lv.rms_db));
    let Some(loudness) = lv.loudness else {
        m.insert("silent".into(), json!(true));
        return Value::Object(m);
    };
    m.insert("loudness".into(), json!(loudness));
    m.insert("width".into(), json!(lv.width.unwrap_or(0.0)));
    m.insert("stereo".into(), json!(lv.stereo.unwrap_or("mono")));
    let n = lv.analysed_frames;
    let fin = |v: f32| if v.is_nan() { 0.0 } else { v };
    let mono: Vec<f32> = samples[..n * channels]
        .chunks_exact(channels)
        .map(|f| f.iter().map(|&v| fin(v)).fold(0.0f32, |a, b| a + b) / channels as f32)
        .collect();
    // envelope
    let blk = ((srf * 0.005) as usize).max(1);
    let nb = mono.len() / blk;
    if nb >= 3 {
        let env: Vec<f64> = (0..nb)
            .map(|k| (mono[k * blk..(k + 1) * blk].iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / blk as f64).sqrt() + 1e-12)
            .collect();
        let edb: Vec<f64> = env.iter().map(|e| 20.0 * e.log10()).collect();
        let pk = argmax(&edb);
        m.insert("attack_s".into(), json!(round_py((pk * blk) as f64 / srf, 4)));
        match edb[pk..].iter().position(|&e| e < edb[pk] - 40.0) {
            Some(b) => {
                m.insert("tail_s".into(), json!(round_py((b * blk) as f64 / srf, 3)));
            }
            None => {
                m.insert("tail_s".into(), json!(round_py(((nb - pk) * blk) as f64 / srf, 3)));
                m.insert("tail_open".into(), json!(true));
            }
        }
        let e2: Vec<f64> = env.iter().map(|e| e * e).collect();
        let third = (nb / 3).max(1);
        m.insert("rise".into(), json!(round_py(e2[nb - third..].iter().sum::<f64>() / (e2[..third].iter().sum::<f64>() + 1e-18), 3)));
    } else {
        m.insert("tail_s".into(), json!(round_py(mono.len() as f64 / srf, 3)));
        m.insert("attack_s".into(), json!(0.0));
        m.insert("rise".into(), json!(1.0));
    }
    // spectrum
    let nfft = 2048;
    let frames = frames_of(&mono, nfft, nfft / 2);
    let mut fft = RealFft::new(nfft);
    let mut spec = vec![0.0f64; nfft / 2 + 1];
    let mut p = vec![0.0f64; nfft / 2 + 1];
    for fr in &frames {
        for (k, v) in fft.magnitudes(fr).into_iter().enumerate() {
            let v = v as f32;
            spec[k] += v as f64;
            p[k] += (v * v) as f64;
        }
    }
    let freqs = rfftfreq(nfft, srf);
    let ssum: f64 = spec.iter().sum();
    if ssum > 0.0 {
        m.insert("centroid_hz".into(), json!(round_py(freqs.iter().zip(&spec).map(|(f, s)| f * s).sum::<f64>() / ssum, 1)));
        let tot = p.iter().sum::<f64>() + 1e-30;
        m.insert("low_frac".into(), json!(round_py((0..p.len()).filter(|&k| freqs[k] < 150.0).map(|k| p[k]).sum::<f64>() / tot, 4)));
        m.insert("hi_frac".into(), json!(round_py((0..p.len()).filter(|&k| freqs[k] > 6000.0).map(|k| p[k]).sum::<f64>() / tot, 4)));
        let band: Vec<f64> = (0..p.len()).filter(|&k| freqs[k] >= 100.0 && freqs[k] <= 10000.0).map(|k| p[k] + 1e-30).collect();
        let gm = (band.iter().map(|v| v.ln()).sum::<f64>() / band.len() as f64).exp();
        m.insert("flatness".into(), json!(round_py(gm / (band.iter().sum::<f64>() / band.len() as f64), 4)));
    } else {
        for k in ["centroid_hz", "low_frac", "hi_frac"] {
            m.insert(k.into(), json!(0.0));
        }
        m.insert("flatness".into(), json!(1.0));
    }
    // pitch, key, tempo (the decimated copies are made once)
    let (x11, r11) = decimate_to(&mono, srf, 11025.0);
    let (x22, r22) = decimate_to(&mono, srf, 22050.0);
    let (midi, conf) = yin_pitch(&x11, r11);
    m.insert("f0_midi".into(), midi.map_or(Value::Null, |v| json!(round_py(v, 3))));
    m.insert("f0_conf".into(), json!(round_py(conf, 3)));
    if mono.len() >= 2048 {
        let (r, mode, c) = chroma_key(&x22, r22);
        m.insert("chroma_root".into(), r.map_or(Value::Null, |v| json!(v)));
        m.insert("chroma_mode".into(), mode.map_or(Value::Null, |v| json!(v)));
        m.insert("chroma_conf".into(), json!(round_py(c, 3)));
        m.insert("bass_pc".into(), dominant_pitch_class(&x11, r11).map_or(Value::Null, |v| json!(v)));
    } else {
        m.insert("chroma_root".into(), Value::Null);
        m.insert("chroma_mode".into(), Value::Null);
        m.insert("chroma_conf".into(), json!(0.0));
        m.insert("bass_pc".into(), Value::Null);
    }
    let (bpm, bars, st, how) = estimate_tempo(&x22, r22, total_frames as f64 / srf);
    m.insert("bpm".into(), bpm.map_or(Value::Null, |v| json!(round_py(v, 2))));
    m.insert("bpm_bars".into(), bars.map_or(Value::Null, |v| json!(v)));
    m.insert("bpm_conf".into(), json!(round_py(st, 3)));
    m.insert("bpm_how".into(), how.map_or(Value::Null, |v| json!(v)));
    Value::Object(m)
}

/// Measures one file and returns the `m` object of an index entry, or `{"error": "..."}`.
/// Only the first 30 seconds are analysed; the true length is always reported.
pub fn measure_file(path: &std::path::Path) -> Value {
    let probe = match crate::decode::read_audio(path, 0) {
        Ok(d) => d,
        Err(e) => return json!({"error": e}),
    };
    let wanted = ((probe.sample_rate as f64 * MAX_S) as u64).min(probe.total_frames);
    let d = match crate::decode::read_audio(path, wanted) {
        Ok(d) => d,
        Err(e) => return json!({"error": e}),
    };
    let keep_frames = ((d.sample_rate as f64 * MAX_S) as u64).min(d.total_frames) as usize;
    let keep = (keep_frames * d.channels).min(d.samples.len());
    measure_pcm(&d.samples[..keep], d.channels, d.sample_rate, d.total_frames)
}
