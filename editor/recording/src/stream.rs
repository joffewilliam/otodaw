//! The sound device side of audio input: list the input devices, open one at the engine's rate
//! (or its own rate with conversion), and run `InputProcessor` in its callback.
//!
//! cpal's stream can't move between threads on some systems, so `InputStream` keeps it on its
//! own thread, as the app's output does (`src-tauri/src/audio.rs`), and stops it on drop.

use crate::clock::{sync_channel, OutputSync, SyncReader};
use crate::input::{ChannelMap, InputProcessor, InputStats};
use crate::latency::LatencyState;
use crate::ring::{frame_ring, FrameConsumer, RingStats};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

/// An input device, for the settings list.
#[derive(Clone, Debug, PartialEq)]
pub struct InputDeviceInfo {
    pub name: String,
    pub is_default: bool,
    /// Most channels any of its input configs has.
    pub max_channels: u16,
    /// The rate Windows runs it at (its default config).
    pub default_rate: u32,
    /// Lowest and highest rate over its configs.
    pub rate_range: (u32, u32),
}

/// The input devices of the default host.
pub fn list_input_devices() -> Result<Vec<InputDeviceInfo>, String> {
    let host = cpal::default_host();
    let default = host.default_input_device().and_then(|d| d.name().ok());
    let mut out = vec![];
    for d in host.input_devices().map_err(|e| e.to_string())? {
        let Ok(name) = d.name() else { continue };
        let (mut max_ch, mut lo, mut hi) = (0u16, u32::MAX, 0u32);
        if let Ok(cfgs) = d.supported_input_configs() {
            for c in cfgs {
                max_ch = max_ch.max(c.channels());
                lo = lo.min(c.min_sample_rate().0);
                hi = hi.max(c.max_sample_rate().0);
            }
        }
        let default_rate = d.default_input_config().map(|c| c.sample_rate().0).unwrap_or(0);
        out.push(InputDeviceInfo { is_default: default.as_deref() == Some(&name), name, max_channels: max_ch, default_rate, rate_range: (if lo == u32::MAX { 0 } else { lo }, hi) });
    }
    Ok(out)
}

#[derive(Clone, Debug)]
pub struct InputOptions {
    /// The device's name (`list_input_devices`); `None`: the default input.
    pub device: Option<String>,
    pub engine_rate: u32,
    pub channels: ChannelMap,
    /// Ask for this callback size; `None`: the device's default.
    pub buffer_frames: Option<u32>,
    /// Seconds of audio each ring holds.
    pub ring_seconds: f64,
}

impl InputOptions {
    pub fn new(engine_rate: u32) -> InputOptions {
        InputOptions { device: None, engine_rate, channels: ChannelMap::Stereo { left: 0, right: 1 }, buffer_frames: None, ring_seconds: 10.0 }
    }
}

/// What the device opened as.
#[derive(Clone, Debug, PartialEq)]
pub struct InputInfo {
    pub device: String,
    pub device_rate: u32,
    pub engine_rate: u32,
    pub device_channels: u16,
    pub format: String,
    /// Extra frames the monitor path waits while converting the rate (0 at the same rate).
    pub resampler_latency: usize,
}

/// A running input stream and the ends of its rings.
pub struct InputStream {
    pub info: InputInfo,
    /// For `Recorder::new`.
    pub capture: Option<FrameConsumer>,
    /// For `InputMonitor::new`.
    pub monitor: Option<FrameConsumer>,
    /// For `sync_channel`.
    pub received: Arc<AtomicU64>,
    pub stats: Arc<InputStats>,
    pub capture_ring: Arc<RingStats>,
    pub monitor_ring: Arc<RingStats>,
    latency: Arc<LatencyState>,
    stop: Option<Sender<()>>,
    join: Option<JoinHandle<()>>,
}

impl InputStream {
    /// Open and start the input. Reports the device's latency to `latency` from the callbacks'
    /// time stamps.
    pub fn open(opts: &InputOptions, latency: Arc<LatencyState>) -> Result<InputStream, String> {
        let (cap_p, cap_c, cap_stats) = frame_ring((opts.ring_seconds * opts.engine_rate as f64) as usize);
        let (mon_p, mon_c, mon_stats) = frame_ring(opts.engine_rate as usize);
        let (tx, rx) = channel::<Result<(InputInfo, Arc<AtomicU64>, Arc<InputStats>), String>>();
        let (stop_tx, stop_rx) = channel::<()>();
        let o = opts.clone();
        let lat = latency.clone();
        let join = std::thread::Builder::new()
            .name("audio-input".into())
            .spawn(move || match open(&o, cap_p, mon_p, lat) {
                Ok((stream, info, received, stats)) => {
                    let _ = tx.send(Ok((info, received, stats)));
                    // keep the stream alive until the owner drops
                    let _ = stop_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        let (info, received, stats) = rx.recv().map_err(|e| e.to_string())??;
        Ok(InputStream { info, capture: Some(cap_c), monitor: Some(mon_c), received, stats, capture_ring: cap_stats, monitor_ring: mon_stats, latency, stop: Some(stop_tx), join: Some(join) })
    }

    /// The tick pair for this stream: give the `OutputSync` to the output callback and the
    /// `SyncReader` to the recorder. `engine_block` is `EngineConfig::block`.
    pub fn sync(&self, engine_block: usize) -> (OutputSync, SyncReader) {
        sync_channel(self.received.clone(), 4096, engine_block)
    }

    pub fn latency(&self) -> &Arc<LatencyState> {
        &self.latency
    }
}

impl Drop for InputStream {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn pick_device(host: &cpal::Host, name: &Option<String>) -> Result<cpal::Device, String> {
    match name {
        None => host.default_input_device().ok_or_else(|| "No sound input".to_string()),
        Some(n) => host
            .input_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.name().map(|x| &x == n).unwrap_or(false))
            .ok_or_else(|| format!("No input device named \"{n}\"")),
    }
}

/// The format to open: one that has the channels, preferring the engine's rate, then float.
fn pick_config(dev: &cpal::Device, name: &str, opts: &InputOptions) -> Result<(cpal::StreamConfig, SampleFormat), String> {
    let need = opts.channels.min_channels() as u16;
    let ranges: Vec<_> = dev.supported_input_configs().map_err(|e| format!("{name}: {e}"))?.filter(|c| c.channels() >= need).collect();
    if ranges.is_empty() {
        return Err(format!("{name} has no input with {need} channels"));
    }
    let fmt_rank = |f: SampleFormat| match f {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I16 => 2,
        _ => 9,
    };
    let want = cpal::SampleRate(opts.engine_rate);
    let default_rate = dev.default_input_config().map(|c| c.sample_rate()).ok();
    let mut best: Option<(u8, u8, u16, cpal::SupportedStreamConfig)> = None;
    for r in &ranges {
        if fmt_rank(r.sample_format()) == 9 {
            continue;
        }
        let rate = if r.min_sample_rate() <= want && want <= r.max_sample_rate() {
            want
        } else if let Some(d) = default_rate.filter(|d| r.min_sample_rate() <= *d && *d <= r.max_sample_rate()) {
            d
        } else {
            r.max_sample_rate()
        };
        let key = (u8::from(rate != want), fmt_rank(r.sample_format()), r.channels());
        if best.as_ref().map(|b| key < (b.0, b.1, b.2)).unwrap_or(true) {
            best = Some((key.0, key.1, key.2, r.clone().with_sample_rate(rate)));
        }
    }
    let sc = best.ok_or_else(|| format!("{name} has no usable input format"))?.3;
    let format = sc.sample_format();
    let mut cfg = sc.config();
    if let Some(b) = opts.buffer_frames {
        cfg.buffer_size = cpal::BufferSize::Fixed(b);
    }
    Ok((cfg, format))
}

type Opened = (cpal::Stream, InputInfo, Arc<AtomicU64>, Arc<InputStats>);

fn open(opts: &InputOptions, cap: crate::ring::FrameProducer, mon: crate::ring::FrameProducer, latency: Arc<LatencyState>) -> Result<Opened, String> {
    let host = cpal::default_host();
    let dev = pick_device(&host, &opts.device)?;
    let name = dev.name().unwrap_or_else(|_| "sound input".into());
    let (cfg, format) = pick_config(&dev, &name, opts)?;
    let ch = cfg.channels as usize;
    let device_rate = cfg.sample_rate.0;
    let proc = InputProcessor::new(device_rate, opts.engine_rate, ch, opts.channels, cap, mon)?;
    let info = InputInfo { device: name.clone(), device_rate, engine_rate: opts.engine_rate, device_channels: cfg.channels, format: format!("{format:?}"), resampler_latency: proc.resampler_latency() };
    let received = proc.received();
    let stats = proc.stats();
    let ratio = opts.engine_rate as f64 / device_rate as f64;
    let err = |e: cpal::StreamError| eprintln!("sound input: {e}");
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&dev, &cfg, proc, latency, ratio, err),
        SampleFormat::I32 => build::<i32>(&dev, &cfg, proc, latency, ratio, err),
        SampleFormat::I16 => build::<i16>(&dev, &cfg, proc, latency, ratio, err),
        f => return Err(format!("{name}: input format {f:?} is not supported")),
    }
    .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    Ok((stream, info, received, stats))
}

fn build<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, mut proc: InputProcessor, latency: Arc<LatencyState>, ratio: f64, err: impl FnMut(cpal::StreamError) + Send + 'static) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    // converted samples for non-float formats; sized for callbacks up to 16384 frames, longer
    // ones are handled in pieces
    const MAX_FRAMES: usize = 16384;
    let mut scratch = vec![0f32; MAX_FRAMES * ch];
    dev.build_input_stream(
        cfg,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let ts = info.timestamp();
            let frames = data.len() / ch;
            latency.note_input_callback(ts.callback.duration_since(&ts.capture), (frames as f64 * ratio).round() as usize);
            let mut done = 0;
            while done < frames {
                let n = (frames - done).min(MAX_FRAMES);
                let src = &data[done * ch..(done + n) * ch];
                for (d, s) in scratch[..n * ch].iter_mut().zip(src) {
                    *d = f32::from_sample(*s);
                }
                proc.process(&scratch[..n * ch]);
                done += n;
            }
        },
        err,
        None,
    )
}
