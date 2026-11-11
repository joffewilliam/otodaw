//! Export options on the Rust renderer: WAV bit depth, sample rate, dither and MP3 bit rate.
//! Every figure is read back from the written file.

use music_model::export::{Dither, ExportError, ExportOptions, ExportReport, ExportSpec, Format, NoCtl, Stems};
use music_model::seams::Renderer;
use sha2::{Digest, Sha256};
use std::path::Path;

mod common;
use common::*;

fn with(dir: &Path, format: Format, stems: Stems, options: ExportOptions) -> ExportSpec {
    ExportSpec { options, ..spec(dir, format, 1, 4, stems) }
}

fn run_with(dir: &Path, format: Format, stems: Stems, options: ExportOptions) -> ExportReport {
    renderer().export(&song(), &with(dir, format, stems, options), &mut NoCtl).unwrap_or_else(|e| panic!("{e}"))
}

fn rate(hz: u32) -> ExportOptions {
    ExportOptions { rate: Some(hz), ..Default::default() }
}

/// The range is 4 bars at 120 bpm = 8 s, and the 4 s tail after it.
const SECONDS: usize = 12;

fn frames_at(hz: u32) -> usize {
    SECONDS * hz as usize
}

/// The interleaved integer samples of a PCM WAV file.
fn ints(f: &Path) -> Vec<i32> {
    hound::WavReader::open(f).unwrap().samples::<i32>().map(|v| v.unwrap()).collect()
}

/// The two channels of a float WAV file.
fn floats(f: &Path) -> [Vec<f32>; 2] {
    let v: Vec<f32> = hound::WavReader::open(f).unwrap().samples::<f32>().map(|v| v.unwrap()).collect();
    [v.iter().step_by(2).copied().collect(), v.iter().skip(1).step_by(2).copied().collect()]
}

/// MP3 frames of a file: (bit rates in kbps, sample rates in Hz, number of frames). Every frame
/// is walked by the length its own header gives, the Info tag frame first.
fn mp3_frames(f: &Path) -> (Vec<u32>, Vec<u32>, usize) {
    const BR: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const SR: [u32; 3] = [44100, 48000, 32000];
    let b = std::fs::read(f).unwrap();
    let (mut at, mut rates, mut srs, mut n) = (0usize, vec![], vec![], 0usize);
    while at + 4 <= b.len() {
        assert!(b[at] == 0xFF && b[at + 1] & 0xFE == 0xFA, "no MPEG-1 layer III frame at byte {at}");
        let (br, sr, pad) = (BR[(b[at + 2] >> 4) as usize], SR[((b[at + 2] >> 2) & 3) as usize], ((b[at + 2] >> 1) & 1) as usize);
        assert!(br > 0);
        if !rates.contains(&br) {
            rates.push(br);
        }
        if !srs.contains(&sr) {
            srs.push(sr);
        }
        at += 144 * br as usize * 1000 / sr as usize + pad;
        n += 1;
    }
    assert_eq!(at, b.len(), "the frames end with the file");
    (rates, srs, n)
}

/// The sample rate and the frame count of an Ogg Vorbis file: the rate is in the identification
/// header, the count is the granule position of the last page.
fn ogg_info(f: &Path) -> (u32, u64) {
    let b = std::fs::read(f).unwrap();
    let id = b.windows(7).position(|w| w == b"\x01vorbis").unwrap();
    let rate = u32::from_le_bytes(b[id + 12..id + 16].try_into().unwrap());
    let last = b.windows(4).rposition(|w| w == b"OggS").unwrap();
    (rate, u64::from_le_bytes(b[last + 6..last + 14].try_into().unwrap()))
}

#[test]
fn wav_16_24_and_32_float_at_every_rate_read_back_with_the_bits_rate_and_length() {
    for (format, tag, bits) in [(Format::Wav16, 1u16, 16u16), (Format::Wav24, 1, 24), (Format::Wav32f, 3, 32)] {
        for hz in [44100u32, 48000, 88200, 96000] {
            let d = scratch("wavs");
            run_with(&d, format, Stems::None, rate(hz));
            let n = frames_at(hz);
            let (t, ch, sr, b, data) = header(&d.join("t.wav"));
            assert_eq!((t, ch, sr, b), (tag, 2, hz, bits), "{format:?} {hz}");
            assert_eq!(data as usize, n * 2 * (bits as usize / 8), "{format:?} {hz}");
            let r = hound::WavReader::open(d.join("t.wav")).unwrap();
            assert_eq!((r.spec().sample_rate, r.spec().bits_per_sample, r.spec().channels, r.duration() as usize), (hz, bits, 2, n), "{format:?} {hz}");
        }
    }
}

#[test]
fn a_resampled_mix_keeps_its_tempo_and_length() {
    let want = direct(1, 4);
    for hz in [44100u32, 88200, 96000] {
        let d = scratch("tempo");
        run_with(&d, Format::Wav32f, Stems::None, rate(hz));
        let got = floats(&d.join("t.wav"));
        assert_eq!(got[0].len(), frames_at(hz), "{hz}");
        // output frame k is at time k / hz: the error against the 48 kHz render read at that time
        // (linear interpolation) is smallest with no shift, and clearly larger one frame either way
        let err = |shift: i64| {
            let (mut sum, mut loud, mut n) = (0f64, 0f32, 0usize);
            for k in 2000..got[0].len() - 2000 {
                let t = (k as i64 + shift) as f64 * 48000.0 / hz as f64;
                let (i, f) = (t.floor() as usize, (t - t.floor()) as f32);
                let w = want.audio[0][i] * (1.0 - f) + want.audio[0][i + 1] * f;
                sum += ((got[0][k] - w) as f64).powi(2);
                loud = loud.max(w.abs());
                n += 1;
            }
            assert!(loud > 0.05, "the mix has sound ({loud})");
            (sum / n as f64).sqrt()
        };
        let (e0, em, ep) = (err(0), err(-1), err(1));
        assert!(e0 < 0.25 * em && e0 < 0.25 * ep, "{hz}: error {e0} unshifted, {em} and {ep} a frame either way");
        assert!(e0 < 2e-4, "{hz}: rms error {e0}");
    }
}

#[test]
fn flac_and_ogg_take_every_rate() {
    for hz in [44100u32, 48000, 88200, 96000] {
        let d = scratch("flac_ogg_rates");
        run_with(&d, Format::Flac, Stems::None, rate(hz));
        let info = claxon::FlacReader::open(d.join("t.flac")).unwrap().streaminfo();
        assert_eq!((info.channels, info.sample_rate, info.bits_per_sample, info.samples), (2, hz, 24, Some(frames_at(hz) as u64)), "{hz}");
        run_with(&d, Format::Ogg, Stems::None, rate(hz));
        assert_eq!(ogg_info(&d.join("t.ogg")), (hz, frames_at(hz) as u64), "{hz}");
        let mut r = lewton::inside_ogg::OggStreamReader::new(std::fs::File::open(d.join("t.ogg")).unwrap()).unwrap();
        assert_eq!(r.ident_hdr.audio_sample_rate, hz);
        let mut n = 0usize;
        while let Some(p) = r.read_dec_packet_itl().unwrap() {
            n += p.len() / 2;
        }
        assert!(n.abs_diff(frames_at(hz)) < 4096, "{hz}: {n} frames decoded");
    }
}

#[test]
fn mp3_bit_rates_and_rates_read_back_from_the_frames() {
    for kbps in [128u32, 192, 256, 320] {
        let d = scratch("mp3_kbps");
        run_with(&d, Format::Mp3, Stems::None, ExportOptions { kbps: Some(kbps), ..Default::default() });
        let (rates, srs, n) = mp3_frames(&d.join("t.mp3"));
        assert_eq!((rates, srs), (vec![kbps], vec![48000]), "{kbps}");
        // 12 s at 48 kHz, plus the Info frame and the encoder's delay
        assert!(n * 1152 >= frames_at(48000) && n * 1152 <= frames_at(48000) + 4 * 1152, "{kbps}: {n} frames");
        let size = std::fs::metadata(d.join("t.mp3")).unwrap().len() as f64;
        assert!((size - kbps as f64 * 125.0 * 12.0).abs() < kbps as f64 * 125.0 * 0.2, "{kbps}: {size} bytes");
    }
    for (hz, kbps) in [(44100u32, 192u32), (44100, 320), (48000, 128)] {
        let d = scratch("mp3_rate");
        run_with(&d, Format::Mp3, Stems::None, ExportOptions { rate: Some(hz), kbps: Some(kbps), ..Default::default() });
        let (rates, srs, n) = mp3_frames(&d.join("t.mp3"));
        assert_eq!((rates, srs), (vec![kbps], vec![hz]));
        assert!(n * 1152 >= frames_at(hz) && n * 1152 <= frames_at(hz) + 4 * 1152, "{hz}: {n} frames");
    }
}

#[test]
fn dither_gives_the_16_bit_wav_a_noise_floor_and_off_does_not() {
    // the last second of the render is digital silence, so what is there is the dither alone
    let tail = 11 * 48000 * 2..12 * 48000 * 2;
    let want = direct(1, 4);
    assert!(want.audio[0][11 * 48000..].iter().chain(&want.audio[1][11 * 48000..]).all(|v| *v == 0.0), "the test tail is silent");

    let off = scratch("dither_off");
    run_with(&off, Format::Wav16, Stems::None, ExportOptions { dither: Some(Dither::Off), ..Default::default() });
    let x = ints(&off.join("t.wav"));
    assert!(x[tail.clone()].iter().all(|v| *v == 0), "no dither: silence stays silence");
    // off is the plain cut, the rule the 24-bit WAV and FLAC use, at 16 bits
    for i in (0..want.audio[0].len()).step_by(7) {
        assert_eq!(x[2 * i], songrender::samples::quantize(want.audio[0][i], 16), "frame {i}");
        assert_eq!(x[2 * i + 1], songrender::samples::quantize(want.audio[1][i], 16), "frame {i}");
    }

    // on by default for 16 bits, and the same as asking for it
    let def = scratch("dither_default");
    run_with(&def, Format::Wav16, Stems::None, ExportOptions::default());
    let on = scratch("dither_on");
    run_with(&on, Format::Wav16, Stems::None, ExportOptions { dither: Some(Dither::Tpdf), ..Default::default() });
    assert_eq!(std::fs::read(def.join("t.wav")).unwrap(), std::fs::read(on.join("t.wav")).unwrap());
    let y = ints(&on.join("t.wav"));
    let floor = &y[tail];
    let rms = (floor.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / floor.len() as f64).sqrt();
    let mean = floor.iter().map(|v| *v as f64).sum::<f64>() / floor.len() as f64;
    // triangular noise of one least significant bit either way, then cut: about 0.4 bit rms
    assert!((0.3..0.7).contains(&rms), "noise floor {rms} bits rms");
    assert!(mean.abs() < 0.02, "no offset: {mean}");
    assert!(floor.iter().all(|v| v.abs() <= 1), "no more than one bit");
    let dbfs = 20.0 * (rms / 32768.0).log10();
    assert!((-100.0..-90.0).contains(&dbfs), "{dbfs} dBFS");
    // the channels get different noise, and the signal is still the signal
    assert!((0..floor.len() / 2).any(|i| floor[2 * i] != floor[2 * i + 1]));
    let worst = (0..want.audio[0].len()).step_by(5).map(|i| ((y[2 * i] as f64 / 32768.0) - want.audio[0][i] as f64).abs()).fold(0f64, f64::max);
    assert!(worst <= 1.5 / 32768.0, "within 1.5 bits of the render: {worst}");
}

#[test]
fn dither_is_the_same_every_time_and_comes_after_resampling() {
    let (a, b) = (scratch("dither_a"), scratch("dither_b"));
    run_with(&a, Format::Wav16, Stems::None, rate(44100));
    run_with(&b, Format::Wav16, Stems::None, rate(44100));
    assert_eq!(std::fs::read(a.join("t.wav")).unwrap(), std::fs::read(b.join("t.wav")).unwrap());
    // silence resampled is still silence, so what the tail holds at 44.1 kHz is the dither alone
    let x = ints(&a.join("t.wav"));
    assert_eq!(x.len(), frames_at(44100) * 2);
    let tail = &x[11 * 44100 * 2..];
    assert!(tail.iter().any(|v| *v != 0) && tail.iter().all(|v| v.abs() <= 1));
}

#[test]
fn the_mix_and_each_stem_have_their_own_dither() {
    // every file had the same noise, so the stems' noise added up in step when they were summed
    let (a, b) = (scratch("dither_files_a"), scratch("dither_files_b"));
    let rep = run_with(&a, Format::Wav16, Stems::Tracks, ExportOptions::default());
    run_with(&b, Format::Wav16, Stems::Tracks, ExportOptions::default());
    let wavs: Vec<_> = rep.files.iter().filter(|f| f.extension().is_some_and(|e| e == "wav")).collect();
    assert!(wavs.len() >= 3, "the mix and the stems");
    let mut tails: Vec<(String, Vec<i32>)> = vec![];
    for f in &wavs {
        // the same bytes again
        let again = b.join(f.strip_prefix(&*a).unwrap());
        assert_eq!(std::fs::read(f).unwrap(), std::fs::read(&again).unwrap(), "{}", f.display());
        // the last second is the dither alone
        let x = ints(f);
        let tail = x[11 * 48000 * 2..].to_vec();
        assert!(tail.iter().any(|v| *v != 0) && tail.iter().all(|v| v.abs() <= 1), "{}", f.display());
        tails.push((f.display().to_string(), tail));
    }
    for i in 0..tails.len() {
        for j in i + 1..tails.len() {
            let (x, y) = (&tails[i].1, &tails[j].1);
            let (mut dot, mut xx, mut yy) = (0f64, 0f64, 0f64);
            for (p, q) in x.iter().zip(y) {
                dot += (*p * *q) as f64;
                xx += (*p * *p) as f64;
                yy += (*q * *q) as f64;
            }
            let corr = dot / (xx * yy).sqrt();
            assert!(corr.abs() < 0.03, "{} and {}: the noise is related ({corr})", tails[i].0, tails[j].0);
        }
    }
}

/// The test tone 26 dB louder: its tracks' stems go over full scale.
fn hot_renderer() -> songrender::seam::RustRenderer {
    let n = 48000;
    let l: Vec<f32> = (0..n).map(|i| (2.0 * (-(i as f64) / 9000.0).exp() * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / 48000.0).sin()) as f32).collect();
    let tone = Tone(std::sync::Arc::new(songrender::samples::Built { data: std::sync::Arc::new(engine::clip::AudioData::stereo(l.clone(), l)), slices: vec![] }));
    songrender::seam::RustRenderer::new(&repo(), Box::new(tone))
}

#[test]
fn a_stem_that_clips_in_its_file_is_named_with_how_far_it_is_over() {
    let export = |format: Format| {
        let d = scratch("hot_stems");
        let rep = hot_renderer().export(&song(), &with(&d, format, Stems::Tracks, ExportOptions::default()), &mut NoCtl).unwrap_or_else(|e| panic!("{e}"));
        (d, rep)
    };
    // the float stems hold the peaks as they are
    let (d, rep) = export(Format::Wav32f);
    let peak_db = |name: &str| {
        let x = floats(&d.join(format!("t_stems/{name}.wav")));
        20.0 * (x[0].iter().chain(&x[1]).fold(0f32, |m, v| m.max(v.abs())) as f64).log10()
    };
    let (lead, late) = (peak_db("lead"), peak_db("late"));
    assert!(lead > 1.0 && late > 1.0, "the test stems are over full scale: {lead} and {late} dB");
    assert!(songrender::seam::export::clip_warnings(&rep.lines).is_empty(), "a float file does not clip: {:?}", rep.lines);
    let peaks = rep.lines.iter().find(|l| l.starts_with("stem peaks (dBFS): ")).unwrap_or_else(|| panic!("{:?}", rep.lines));
    assert!(peaks.contains(&format!("lead {lead:+.1}")) && peaks.contains(&format!("late {late:+.1}")), "{peaks}");

    for format in [Format::Wav16, Format::Wav24, Format::Flac] {
        let (w, rep) = export(format);
        for (name, over) in [("lead", lead), ("late", late)] {
            let want = format!("Stem \"{name}\" clips by {over:.1} dB.");
            assert!(rep.lines.contains(&want), "{format:?}: no line '{want}' in {:?}", rep.lines);
        }
        let warnings = songrender::seam::export::clip_warnings(&rep.lines);
        assert!(warnings.len() >= 2 && warnings.iter().all(|l| l.starts_with("Stem \"")), "{format:?}: {warnings:?}");
        // the stem's level is not changed: it is in the file at full scale where it was over
        if format != Format::Flac {
            let x = ints(&w.join("t_stems/lead.wav"));
            let full = if format == Format::Wav16 { 32767 } else { 8388607 };
            assert_eq!(x.iter().copied().max(), Some(full), "{format:?}");
            assert_eq!(x.iter().copied().min(), Some(-full - 1), "{format:?}");
        }
    }
    // a song whose stems stay under full scale has no such line
    let q = scratch("quiet_stems");
    let rep = run_with(&q, Format::Wav24, Stems::Tracks, ExportOptions::default());
    assert!(songrender::seam::export::clip_warnings(&rep.lines).is_empty(), "{:?}", rep.lines);
    assert!(rep.lines.iter().any(|l| l.starts_with("stem peaks (dBFS): ")));
}

#[test]
fn the_report_gives_the_true_peak_of_the_file_at_its_rate() {
    for hz in [44100u32, 48000, 96000] {
        let d = scratch("file_peak");
        let rep = run_with(&d, Format::Wav32f, Stems::None, rate(hz));
        let x = floats(&d.join("t.wav"));
        let tp = songrender::resample::true_peak_db([&x[0], &x[1]]);
        assert!(tp <= -1.0, "{hz}: the file is at {tp} dBTP");
        assert!((rep.true_peak - tp).abs() < 1e-9, "{hz}: reported {} dBTP, the file has {tp}", rep.true_peak);
        // a file at another rate than the render's has its own line; at 48 kHz it is the render
        let line = rep.lines.iter().find(|l| l.starts_with("file: "));
        if hz == 48000 {
            assert_eq!(line, None);
        } else {
            let line = line.unwrap_or_else(|| panic!("{:?}", rep.lines));
            assert!(line.starts_with(&format!("file: {hz} Hz, true peak {tp:.2} dBTP")), "{line}");
        }
    }
}

#[test]
fn a_cut_to_whole_numbers_goes_to_the_nearest_step() {
    // it went down, which put half a step of offset on every sample
    use songrender::samples::quantize;
    for bits in [16u16, 24] {
        let full = (1i64 << (bits - 1)) as f64;
        let (mut sum, mut worst, n) = (0f64, 0f64, 20001);
        for i in 0..n {
            let v = (0.37 * (i as f64 * 0.7311).sin()) as f32;
            let e = quantize(v, bits) as f64 - v as f64 * full;
            sum += e;
            worst = worst.max(e.abs());
        }
        assert!(worst <= 0.5, "{bits} bits: {worst} steps away");
        assert!((sum / n as f64).abs() < 0.01, "{bits} bits: an offset of {} steps", sum / n as f64);
        assert_eq!((quantize(0.4 / full as f32, bits), quantize(0.6 / full as f32, bits), quantize(-0.4 / full as f32, bits), quantize(-0.6 / full as f32, bits)), (0, 1, 0, -1));
        assert_eq!((quantize(2.0, bits), quantize(-2.0, bits), quantize(f32::NAN, bits)), (full as i32 - 1, -(full as i32), 0));
    }
}

#[test]
fn bits_that_the_render_has_are_not_dithered() {
    // the silent tail stays exactly silent, and the 24-bit numbers are the plain cut
    let d = scratch("nodither");
    run_with(&d, Format::Wav24, Stems::None, rate(44100));
    assert!(ints(&d.join("t.wav"))[11 * 44100 * 2..].iter().all(|v| *v == 0));
    let f = scratch("nodither_f");
    run_with(&f, Format::Wav32f, Stems::None, rate(96000));
    assert!(floats(&f.join("t.wav"))[0][11 * 96000..].iter().all(|v| *v == 0.0));
    let w = scratch("nodither_w");
    run_with(&w, Format::Wav24, Stems::None, ExportOptions::default());
    let want = direct(1, 4);
    let got = ints(&w.join("t.wav"));
    for i in (0..want.audio[0].len()).step_by(7) {
        assert_eq!(got[2 * i], songrender::samples::quantize(want.audio[0][i], 24));
    }
    // asking for dither on them is refused
    for format in [Format::Wav24, Format::Wav32f, Format::Flac, Format::Mp3, Format::Ogg] {
        let d = scratch("nd_refuse");
        let e = renderer().export(&song(), &with(&d, format, Stems::None, ExportOptions { dither: Some(Dither::Tpdf), ..Default::default() }), &mut NoCtl).unwrap_err();
        assert_eq!(e, ExportError::Failed("Only a 16-bit WAV has dither.".into()), "{format:?}");
    }
}

#[test]
fn stems_take_the_rate_the_bits_and_the_bit_rate() {
    let d = scratch("stems_opts");
    let rep = run_with(&d, Format::Wav16, Stems::Tracks, rate(96000));
    let wavs: Vec<_> = rep.files.iter().filter(|f| f.extension().is_some_and(|e| e == "wav")).collect();
    assert!(wavs.len() >= 4, "the mix and the stems");
    for f in wavs {
        assert_eq!((header(f).2, header(f).3), (96000, 16), "{}", f.display());
        assert_eq!(hound::WavReader::open(f).unwrap().duration() as usize, frames_at(96000));
    }
    let m = scratch("stems_mp3");
    let rep = run_with(&m, Format::Mp3, Stems::Outputs, ExportOptions { rate: Some(44100), kbps: Some(128), ..Default::default() });
    let mp3s: Vec<_> = rep.files.iter().filter(|f| f.extension().is_some_and(|e| e == "mp3")).collect();
    assert!(mp3s.len() >= 3);
    for f in mp3s {
        assert_eq!(mp3_frames(f).0, vec![128], "{}", f.display());
    }
}

#[test]
fn bad_options_are_refused_and_nothing_is_written() {
    let cases: Vec<(Format, ExportOptions, &str)> = vec![
        (Format::Wav24, rate(22050), "Sample rate 22050 Hz is not offered. Use 44100, 48000, 88200, 96000 Hz."),
        (Format::Wav24, rate(0), "Sample rate 0 Hz is not offered. Use 44100, 48000, 88200, 96000 Hz."),
        (Format::Mp3, rate(96000), "MP3 can't be 96000 Hz. Use 44100, 48000 Hz."),
        (Format::Mp3, rate(88200), "MP3 can't be 88200 Hz. Use 44100, 48000 Hz."),
        (Format::Mp3, ExportOptions { kbps: Some(96), ..Default::default() }, "96 kbps is not offered. Use 128, 192, 256, 320 kbps."),
        (Format::Flac, ExportOptions { kbps: Some(192), ..Default::default() }, "Only an MP3 has a bit rate."),
        (Format::Wav16, ExportOptions { kbps: Some(192), ..Default::default() }, "Only an MP3 has a bit rate."),
        (Format::Wav24, ExportOptions { dither: Some(Dither::Off), ..Default::default() }, "Only a 16-bit WAV has dither."),
        (Format::Midi, rate(44100), "A MIDI file has no sample rate, dither or bit rate."),
    ];
    for (format, options, why) in cases {
        let d = scratch("bad_opts");
        let e = renderer().export(&song(), &with(&d, format, Stems::Tracks, options), &mut NoCtl).unwrap_err();
        assert_eq!(e, ExportError::Failed(why.into()), "{format:?} {options:?}");
        assert_eq!(names(&d), Vec::<String>::new(), "{format:?} {options:?}");
    }
}

/// SHA-256 of the mix and of the `lead` stem of the default export of each format, taken from
/// the code as it was before the options were added. Since then, on purpose: every mix changed
/// with the master (the limiter holds its gain for 20 ms, the bus clipper runs at 8x), and the
/// 24-bit WAV and FLAC stems changed with the rounding (to the nearest step, not down). The
/// float, MP3 and Ogg stems are the files they were.
const BEFORE: &[(Format, &str, &str, &str)] = &[
    (Format::Wav24, "t.wav", "e3e7922ae2276da73dab0dc060421312f9a18b3fdea85da7cecfeb72ecc47d90", "407552eaac3bc187bd560f9391421ff1ef967926e007325651261f3e77b437df"),
    (Format::Wav32f, "t.wav", "ae5fbf2479c6c9486db6bf1509179f4f4283e005263fadc1f295cba33f811cef", "f7a010a7b2b4292d9a994681693096e4a3fb6535802ad31f5143e59b57160570"),
    (Format::Mp3, "t.mp3", "32bfd443f82b42107addf1314632c0b8752b04c7fa82370e7a88668ae7ebfe61", "9aa82ad05efb0f5c1d683a8cdfcc4c189b092883b107d7331bc5086a5c6168a2"),
    (Format::Flac, "t.flac", "4a4a7c152ee1b62474b32120d7e5b7466731049ca05a08ea898e17f0488831dd", "470eae41cc85b68f36f10600e229c74113180d13a5b27900fde623c7a6d51699"),
    (Format::Ogg, "t.ogg", "3556b3b333a473c223ccabea6ad9251b6d332af106987d9e93f13cd172417920", "fdaf14565312ac3b35409f23de1c96c884a899dc13dd3a7604a8f2dbfc3adc9f"),
];

fn hash(f: &Path) -> String {
    format!("{:x}", Sha256::digest(std::fs::read(f).unwrap()))
}

#[test]
fn the_default_export_is_the_same_file_as_before() {
    for (format, name, mix, stem) in BEFORE {
        let ext = name.rsplit('.').next().unwrap();
        let d = scratch("golden");
        renderer().export(&song(), &spec(&d, *format, 1, 4, Stems::Tracks), &mut NoCtl).unwrap();
        assert_eq!(&hash(&d.join(name)), mix, "{format:?} mix");
        assert_eq!(&hash(&d.join(format!("t_stems/lead.{ext}"))), stem, "{format:?} stem");
        // asking for what the defaults are gives the same bytes
        let e = scratch("golden_explicit");
        let explicit = ExportOptions { rate: Some(48000), dither: None, kbps: (*format == Format::Mp3).then_some(320) };
        run_with(&e, *format, Stems::Tracks, explicit);
        assert_eq!(&hash(&e.join(name)), mix, "{format:?} explicit");
        assert_eq!(&hash(&e.join(format!("t_stems/lead.{ext}"))), stem, "{format:?} explicit stem");
    }
}
