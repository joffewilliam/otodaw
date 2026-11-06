//! The sound device: the default output, fed by the mixer in its callback. The player runs at
//! 48 kHz; a device Windows runs at another rate gets converted audio.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use editor_core::engine::{MixerPort, SR};
use editor_core::resample::Resampler;

/// Start the device on its own thread (the stream lives there). Returns the device name and rate,
/// or why there is no sound.
pub fn start(port: MixerPort) -> Result<(String, u32), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("audio-device".into())
        .spawn(move || match open(port) {
            Ok((stream, name, rate)) => {
                let _ = tx.send(Ok((name, rate)));
                // keep the stream alive for the life of the app
                loop {
                    std::thread::park();
                    let _ = &stream;
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e));
            }
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())?
}

fn open(mut port: MixerPort) -> Result<(cpal::Stream, String, u32), String> {
    let host = cpal::default_host();
    let dev = host.default_output_device().ok_or("No sound output")?;
    let name = dev.name().unwrap_or_else(|_| "sound output".into());
    let configs: Vec<_> = dev.supported_output_configs().map_err(|e| format!("{name}: {e}"))?.collect();
    let usable = |c: &&cpal::SupportedStreamConfigRange| c.sample_format() == cpal::SampleFormat::F32 && c.channels() >= 2;
    // 48 kHz when the device takes it, else the device's own rate with conversion
    let cfg = match configs.iter().filter(usable).filter(|c| c.min_sample_rate().0 <= SR && SR <= c.max_sample_rate().0).min_by_key(|c| c.channels()) {
        Some(c) => c.with_sample_rate(cpal::SampleRate(SR)).config(),
        None => {
            let c = configs.iter().filter(usable).min_by_key(|c| c.channels()).ok_or_else(|| format!("{name} has no stereo float output"))?;
            c.with_max_sample_rate().config()
        }
    };
    let ch = cfg.channels as usize;
    let rate = cfg.sample_rate.0;
    let mut tmp = vec![0f32; 2 * 4096];
    let mut rs = (rate != SR).then(|| Resampler::new(SR, rate));
    let stream = dev
        .build_output_stream(
            &cfg,
            move |data: &mut [f32], _| {
                if let Some(rs) = rs.as_mut() {
                    rs.process(data, ch, |buf| port.process(buf));
                    return;
                }
                if ch == 2 {
                    port.process(data);
                    return;
                }
                let frames = data.len() / ch;
                let mut done = 0;
                while done < frames {
                    let n = (frames - done).min(4096);
                    port.process(&mut tmp[..2 * n]);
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
    Ok((stream, name, rate))
}
