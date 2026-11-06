//! Encode a WAV with the renderer's MP3 encoder: `encode_mp3 <in.wav> <out.mp3>`.
//! Used by `tools/mp3_check.py` to compare it with LAME.

use songrender::samples::{load_audio, SR};
use songrender::seam::mp3;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 3 {
        eprintln!("usage: encode_mp3 <in.wav> <out.mp3>");
        std::process::exit(2);
    }
    let x = load_audio(std::path::Path::new(&a[1])).unwrap_or_else(|e| {
        eprintln!("{}: {e}", a[1]);
        std::process::exit(1)
    });
    let t = std::time::Instant::now();
    if let Err(e) = mp3::write(std::path::Path::new(&a[2]), x.left(), x.right(), SR) {
        eprintln!("{}: {e}", a[2]);
        std::process::exit(1);
    }
    println!("encoded {:.1} s of audio in {:.2} s", x.frames() as f64 / SR as f64, t.elapsed().as_secs_f64());
}
