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
fn round(v:f64,n:i32)->f64 { let p=10_f64.powi(n); (v*p).round_ties_even()/p }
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
        let mono=frame.iter().map(|&v|val(v)).sum::<f64>()/channels as f64;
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

/// Measures one file and returns the `m` object of an index entry, or `{"error": "..."}`.
/// (Interim version: levels only; the other measurements are added by the analysis port.)
pub fn measure_file(path: &std::path::Path) -> serde_json::Value {
    use serde_json::json;
    let d = match crate::decode::read_audio(path, 30 * 192_000) { Ok(d) => d, Err(e) => return json!({"error": e}) };
    let cap = d.sample_rate as u64 * 30;
    let keep = (cap.min(d.total_frames) as usize) * d.channels;
    let l = match measure_levels(&d.samples[..keep.min(d.samples.len())], d.channels, d.sample_rate) { Ok(l) => l, Err(e) => return json!({"error": e}) };
    json!({"sr": d.sample_rate, "ch": d.channels, "frames": d.total_frames, "peak_db": l.peak_db, "rms_db": l.rms_db})
}
