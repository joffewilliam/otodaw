//! The sound device: the chosen output (the Windows default unless `[audio] output` names one),
//! fed by the mixer in its callback. The player runs at 48 kHz; a device Windows runs at another
//! rate gets converted audio.
//!
//! The stream lives on its own thread, which also restarts it (`restart`, called by the settings
//! window when the output or the buffer changes). The mixer and the preview player stay in one
//! shared place, so a new stream picks them up where the old one left them: the song keeps its
//! position and a restart is a short gap, not a lost session.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use editor_core::browser::preview::PreviewMixer;
use editor_core::engine::{MixerPort, SR};
use editor_core::resample::Resampler;
use serde::Serialize;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// What the callback plays: the song's mixer, then the browser's preview on top.
struct Side {
    port: MixerPort,
    preview: PreviewMixer,
}

/// Which device and buffer to open. `None` is the Windows default device, and the device's own
/// buffer size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub device: Option<String>,
    pub buffer: Option<u32>,
}

impl Options {
    /// From the settings file (`[audio]`).
    pub fn from_settings() -> Options {
        match editor_core::settings::Settings::load() {
            Ok(s) => Options { device: s.audio.output, buffer: s.audio.buffer },
            Err(_) => Options::default(),
        }
    }
}

/// The stream that is open now.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Info {
    pub device: String,
    /// The device's rate. The player's own rate is 48000; another device rate is converted.
    pub rate: u32,
    pub channels: u16,
    /// Frames per buffer when one was asked for and the device took it; None: the device's own.
    pub buffer: Option<u32>,
}

/// One output device the settings window offers.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Device {
    pub name: String,
    pub default: bool,
    /// The buffer sizes the device takes, when it says.
    pub buffer_min: Option<u32>,
    pub buffer_max: Option<u32>,
}

enum Req {
    Restart(Options, Sender<Result<Info, String>>),
}

static CONTROL: OnceLock<Mutex<Sender<Req>>> = OnceLock::new();
static INFO: Mutex<Option<Info>> = Mutex::new(None);

/// The open stream, for the settings window. None while there is no sound.
pub fn info() -> Option<Info> {
    INFO.lock().unwrap().clone()
}

/// Start the device on its own thread (the stream lives there). Returns the device name and rate,
/// or why there is no sound.
///
/// `preview` (the browser's sample preview) is added to the output after the song's mixer, so a
/// preview is not limited or changed by the song's master.
pub fn start(port: MixerPort, preview: PreviewMixer) -> Result<(String, u32), String> {
    let side = Arc::new(Mutex::new(Side { port, preview }));
    let (tx, rx) = channel();
    let (req_tx, req_rx) = channel::<Req>();
    let first = Options::from_settings();
    std::thread::Builder::new()
        .name("audio-device".into())
        .spawn(move || {
            let mut cur = first.clone();
            let mut stream = match open(&side, &cur) {
                Ok((s, info)) => {
                    *INFO.lock().unwrap() = Some(info.clone());
                    let _ = tx.send(Ok((info.device.clone(), info.rate)));
                    Some(s)
                }
                // a named device that is gone: the default one plays instead, as the settings say
                Err(e) if cur.device.is_some() => {
                    eprintln!("sound: {e}; using the default output");
                    cur.device = None;
                    match open(&side, &cur) {
                        Ok((s, info)) => {
                            *INFO.lock().unwrap() = Some(info.clone());
                            let _ = tx.send(Ok((info.device.clone(), info.rate)));
                            Some(s)
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            None
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    None
                }
            };
            while let Ok(Req::Restart(opts, reply)) = req_rx.recv() {
                // the old stream stops first: two streams would fight over the mixer
                drop(stream.take());
                *INFO.lock().unwrap() = None;
                let r = match open(&side, &opts) {
                    Ok((s, info)) => {
                        stream = Some(s);
                        cur = opts;
                        *INFO.lock().unwrap() = Some(info.clone());
                        Ok(info)
                    }
                    Err(e) => {
                        // the sound the app had keeps playing
                        if let Ok((s, info)) = open(&side, &cur) {
                            stream = Some(s);
                            *INFO.lock().unwrap() = Some(info);
                        }
                        Err(e)
                    }
                };
                let _ = reply.send(r);
            }
        })
        .map_err(|e| e.to_string())?;
    let _ = CONTROL.set(Mutex::new(req_tx));
    rx.recv().map_err(|e| e.to_string())?
}

/// Open the stream again on `opts`. On failure the old output is opened again and the error says
/// why the new one did not.
pub fn restart(opts: Options) -> Result<Info, String> {
    let tx = CONTROL.get().ok_or("There is no sound output to restart.")?.lock().unwrap().clone();
    let (reply, rx) = channel();
    tx.send(Req::Restart(opts, reply)).map_err(|_| "The sound thread stopped.".to_string())?;
    rx.recv_timeout(Duration::from_secs(15)).map_err(|_| "The sound device did not answer.".to_string())?
}

fn usable(c: &cpal::SupportedStreamConfigRange) -> bool {
    c.sample_format() == cpal::SampleFormat::F32 && c.channels() >= 2
}

/// The output devices that take stereo float, the default one marked.
pub fn devices() -> Vec<Device> {
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| d.name().ok());
    let mut out: Vec<Device> = vec![];
    for d in host.output_devices().into_iter().flatten() {
        let Ok(name) = d.name() else { continue };
        let Ok(cfgs) = d.supported_output_configs() else { continue };
        let cfgs: Vec<_> = cfgs.filter(usable).collect();
        if cfgs.is_empty() || out.iter().any(|x| x.name == name) {
            continue;
        }
        let (mut lo, mut hi) = (None, None);
        for c in &cfgs {
            if let cpal::SupportedBufferSize::Range { min, max } = c.buffer_size() {
                lo = Some(lo.map_or(*min, |l: u32| l.min(*min)));
                hi = Some(hi.map_or(*max, |h: u32| h.max(*max)));
            }
        }
        out.push(Device { default: default.as_deref() == Some(name.as_str()), name, buffer_min: lo, buffer_max: hi });
    }
    out.sort_by(|a, b| b.default.cmp(&a.default).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

fn open(side: &Arc<Mutex<Side>>, opts: &Options) -> Result<(cpal::Stream, Info), String> {
    let host = cpal::default_host();
    let dev = match &opts.device {
        None => host.default_output_device().ok_or("No sound output")?,
        Some(want) => host
            .output_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.name().is_ok_and(|n| &n == want))
            .ok_or_else(|| format!("{want} is not available."))?,
    };
    let name = dev.name().unwrap_or_else(|_| "sound output".into());
    let configs: Vec<_> = dev.supported_output_configs().map_err(|e| format!("{name}: {e}"))?.collect();
    // 48 kHz when the device takes it, else the device's own rate with conversion
    let (mut cfg, range) = match configs.iter().filter(|c| usable(c)).filter(|c| c.min_sample_rate().0 <= SR && SR <= c.max_sample_rate().0).min_by_key(|c| c.channels()) {
        Some(c) => (c.with_sample_rate(cpal::SampleRate(SR)).config(), c.buffer_size().clone()),
        None => {
            let c = configs.iter().filter(|c| usable(c)).min_by_key(|c| c.channels()).ok_or_else(|| format!("{name} has no stereo float output"))?;
            (c.with_max_sample_rate().config(), c.buffer_size().clone())
        }
    };
    // the buffer: the size asked for, kept inside what the device takes
    let mut buffer = None;
    if let (Some(n), cpal::SupportedBufferSize::Range { min, max }) = (opts.buffer, &range) {
        let n = n.clamp(*min, *max);
        cfg.buffer_size = cpal::BufferSize::Fixed(n);
        buffer = Some(n);
    }
    let ch = cfg.channels as usize;
    let rate = cfg.sample_rate.0;
    let mut tmp = vec![0f32; 2 * 4096];
    let mut rs = (rate != SR).then(|| Resampler::new(SR, rate));
    let shared = side.clone();
    let stream = dev
        .build_output_stream(
            &cfg,
            move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                // The only other owner of the mixer is a restart, which drops the old stream first,
                // so this lock is free; if it is ever not, this buffer is silence.
                let Ok(mut guard) = shared.try_lock() else {
                    data.fill(0.0);
                    return;
                };
                let Side { port, preview } = &mut *guard;
                // the delay between this callback and the sound, for the preview timing
                let ts = info.timestamp();
                if let Some(d) = ts.playback.duration_since(&ts.callback) {
                    preview.set_latency(d);
                }
                if let Some(rs) = rs.as_mut() {
                    rs.process(data, ch, |buf| {
                        port.process(buf);
                        preview.mix(buf);
                    });
                    return;
                }
                if ch == 2 {
                    port.process(data);
                    preview.mix(data);
                    return;
                }
                let frames = data.len() / ch;
                let mut done = 0;
                while done < frames {
                    let n = (frames - done).min(4096);
                    port.process(&mut tmp[..2 * n]);
                    preview.mix(&mut tmp[..2 * n]);
                    for i in 0..n {
                        let f = &mut data[(done + i) * ch..(done + i + 1) * ch];
                        f.fill(0.0);
                        f[0] = tmp[2 * i];
                        f[1] = tmp[2 * i + 1];
                    }
                    done += n;
                }
            },
            |e| eprintln!("sound output: {e}"),
            None,
        )
        .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    Ok((stream, Info { device: name, rate, channels: cfg.channels, buffer }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_list_names_each_device_once_and_marks_the_default() {
        let d = devices();
        let mut names: Vec<&str> = d.iter().map(|x| x.name.as_str()).collect();
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), n, "{d:?}");
        assert!(d.iter().filter(|x| x.default).count() <= 1);
        if let Some(first) = d.first() {
            assert!(first.default || d.iter().all(|x| !x.default), "the default device comes first: {d:?}");
        }
    }

    #[test]
    fn restart_before_start_says_why() {
        // no stream was started in this test process
        if CONTROL.get().is_none() {
            assert_eq!(restart(Options::default()).unwrap_err(), "There is no sound output to restart.");
        }
    }
}
