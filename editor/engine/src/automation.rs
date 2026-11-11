//! Automation curves: points at timeline frames, joined by a shape, read one value a frame.
//! Before the first point the curve holds the first value, after the last the last value.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Straight line to the next point.
    Linear,
    /// Hold this value until the next point, then jump.
    Hold,
    /// A bent line: tension -1..1 (0 is straight, above 0 starts slow, below 0 starts fast).
    Curve(f32),
    /// Smooth start and end (half a cosine).
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub frame: i64,
    pub value: f32,
    /// Shape of the segment from this point to the next.
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    points: Vec<Point>,
}

impl Curve {
    /// Points in order of frame (two at one frame make a jump).
    pub fn new(points: Vec<Point>) -> Result<Curve, String> {
        if points.is_empty() {
            return Err("an automation curve needs at least one point".into());
        }
        for w in points.windows(2) {
            if w[1].frame < w[0].frame {
                return Err("automation points must be in order of frame".into());
            }
        }
        for p in &points {
            if !p.value.is_finite() {
                return Err("automation value is not a number".into());
            }
            if let Shape::Curve(t) = p.shape {
                if !(-1.0..=1.0).contains(&t) {
                    return Err(format!("curve tension {t} is outside -1..1"));
                }
            }
        }
        Ok(Curve { points })
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// Clamp every value to lo..hi.
    pub fn clamped(mut self, lo: f32, hi: f32) -> Curve {
        for p in &mut self.points {
            p.value = p.value.clamp(lo, hi);
        }
        self
    }

    fn seg_value(a: &Point, b: &Point, frame: i64) -> f32 {
        let len = (b.frame - a.frame) as f64;
        if len <= 0.0 {
            return b.value;
        }
        let x = ((frame - a.frame) as f64 / len).clamp(0.0, 1.0);
        let k = match a.shape {
            Shape::Linear => x,
            Shape::Hold => 0.0,
            Shape::Smooth => 0.5 - 0.5 * (std::f64::consts::PI * x).cos(),
            Shape::Curve(t) => {
                // power curve: exponent 1 at t=0, up to 8 (slow start) or 1/8 (fast start)
                let e = 8f64.powf(t as f64);
                x.powf(e)
            }
        };
        (a.value as f64 + (b.value as f64 - a.value as f64) * k) as f32
    }

    /// Value at one frame.
    pub fn value_at(&self, frame: i64) -> f32 {
        let p = &self.points;
        // the last point at or before frame
        let i = p.partition_point(|q| q.frame <= frame);
        if i == 0 {
            return p[0].value;
        }
        if i == p.len() {
            return p[p.len() - 1].value;
        }
        Curve::seg_value(&p[i - 1], &p[i], frame)
    }

    /// Fill `out` with the values at frames start, start+1, ... No allocation.
    pub fn fill(&self, start: i64, out: &mut [f32]) {
        let p = &self.points;
        let n = out.len() as i64;
        let mut i = p.partition_point(|q| q.frame <= start);
        let mut k = 0i64;
        while k < n {
            let f = start + k;
            while i < p.len() && p[i].frame <= f {
                i += 1;
            }
            if i == 0 {
                // before the first point: hold until it
                let until = (p[0].frame - start).min(n);
                for v in &mut out[k as usize..until as usize] {
                    *v = p[0].value;
                }
                k = until;
                continue;
            }
            if i == p.len() {
                let v = p[p.len() - 1].value;
                for o in &mut out[k as usize..] {
                    *o = v;
                }
                return;
            }
            let (a, b) = (&p[i - 1], &p[i]);
            let until = (b.frame - start).min(n);
            match a.shape {
                Shape::Hold => {
                    for o in &mut out[k as usize..until as usize] {
                        *o = a.value;
                    }
                }
                Shape::Linear => {
                    let len = (b.frame - a.frame) as f64;
                    let d = b.value as f64 - a.value as f64;
                    for j in k..until {
                        let x = (start + j - a.frame) as f64 / len;
                        out[j as usize] = (a.value as f64 + d * x) as f32;
                    }
                }
                _ => {
                    for j in k..until {
                        out[j as usize] = Curve::seg_value(a, b, start + j);
                    }
                }
            }
            k = until;
        }
    }

    /// `fill`, with every jump in the curve (the end of a `Hold` segment, two points at one
    /// frame) spread over the `slew` frames before it, along half a cosine: the value leaves the
    /// old one `slew` frames early and is the new one at the jump's frame, so a note that starts
    /// on the jump gets the new value from its first frame. A gain that follows the lane then
    /// makes no click. Frames further than `slew` from a jump are `fill`'s, bit for bit, and a
    /// frame's value doesn't depend on where the block starts. No allocation.
    pub fn fill_slewed(&self, start: i64, out: &mut [f32], slew: u32) {
        self.fill(start, out);
        let p = &self.points;
        if slew == 0 || p.len() < 2 {
            return;
        }
        let s = slew as i64;
        let end = start + out.len() as i64;
        // the jumps at frames in (start, end + s)
        let first = p.partition_point(|q| q.frame <= start).max(1);
        for i in first..p.len() {
            let f = p[i].frame;
            if f - s >= end {
                break;
            }
            if !(p[i - 1].shape == Shape::Hold || p[i - 1].frame == f) {
                continue;
            }
            let d = p[i].value - p[i - 1].value;
            if d == 0.0 {
                continue;
            }
            for j in (f - s).max(start)..f.min(end) {
                let x = (j - (f - s)) as f32 / s as f32;
                let gone = 0.5 - 0.5 * (std::f32::consts::PI * x).cos();
                out[(j - start) as usize] += d * gone;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(frame: i64, value: f32, shape: Shape) -> Point {
        Point { frame, value, shape }
    }

    #[test]
    fn fill_matches_value_at_for_every_shape() {
        let c = Curve::new(vec![
            pt(10, 0.0, Shape::Linear),
            pt(110, 1.0, Shape::Hold),
            pt(150, -1.0, Shape::Curve(0.5)),
            pt(250, 2.0, Shape::Smooth),
            pt(300, 0.5, Shape::Linear),
            pt(300, 3.0, Shape::Linear),
        ])
        .unwrap();
        let mut buf = vec![0f32; 400];
        c.fill(-20, &mut buf);
        for (j, v) in buf.iter().enumerate() {
            assert_eq!(*v, c.value_at(-20 + j as i64), "frame {}", j as i64 - 20);
        }
        // split fills give the same numbers
        let mut a = vec![0f32; 137];
        let mut b = vec![0f32; 263];
        c.fill(-20, &mut a);
        c.fill(117, &mut b);
        assert_eq!(&buf[..137], &a[..]);
        assert_eq!(&buf[137..], &b[..]);
    }

    #[test]
    fn a_slewed_fill_spreads_jumps_and_leaves_the_rest_alone() {
        let c = Curve::new(vec![
            pt(0, 0.0, Shape::Hold),
            pt(100, -12.0, Shape::Linear),
            pt(400, -6.0, Shape::Linear),
            pt(400, 3.0, Shape::Hold),
            pt(420, 1.0, Shape::Hold),
            pt(430, 2.0, Shape::Smooth),
            pt(700, 0.0, Shape::Linear),
        ])
        .unwrap();
        let mut plain = vec![0f32; 800];
        let mut slewed = vec![0f32; 800];
        c.fill(-50, &mut plain);
        c.fill_slewed(-50, &mut slewed, 72);
        let at = |f: i64| (f + 50) as usize;
        // the Hold jump at 100: the old value 72 frames before it, the new one at it, no step
        // between
        assert_eq!(slewed[at(28)], 0.0);
        assert!(slewed[at(29)] < 0.0);
        assert_eq!(slewed[at(100)], plain[at(100)]);
        let biggest = slewed.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        assert!(biggest < 0.3, "largest step {biggest}; the jumps are 12, 9, 2 and 1");
        // jumps closer than the slew add up: still no step (checked above), and it settles
        assert_eq!(slewed[at(430)], plain[at(430)]);
        // away from the jumps: the plain fill, bit for bit
        for f in (-50..29).chain(100..328).chain(430..750) {
            assert_eq!(slewed[at(f)].to_bits(), plain[at(f)].to_bits(), "frame {f}");
        }
        // any split of the block gives the same numbers
        for cut in [1usize, 149, 150, 151, 200, 455, 471, 799] {
            let mut a = vec![0f32; cut];
            let mut b = vec![0f32; 800 - cut];
            c.fill_slewed(-50, &mut a, 72);
            c.fill_slewed(-50 + cut as i64, &mut b, 72);
            a.extend(b);
            assert!(a.iter().zip(&slewed).all(|(x, y)| x.to_bits() == y.to_bits()), "cut at {cut}");
        }
        // a slew of 0 is the plain fill
        let mut z = vec![0f32; 800];
        c.fill_slewed(-50, &mut z, 0);
        assert_eq!(z, plain);
    }

    #[test]
    fn values_hold_outside_the_points() {
        let c = Curve::new(vec![pt(100, 2.0, Shape::Linear), pt(200, 4.0, Shape::Linear)]).unwrap();
        assert_eq!(c.value_at(0), 2.0);
        assert_eq!(c.value_at(150), 3.0);
        assert_eq!(c.value_at(1000), 4.0);
    }

    #[test]
    fn bad_curves_are_refused() {
        assert!(Curve::new(vec![]).is_err());
        assert!(Curve::new(vec![pt(5, 0.0, Shape::Linear), pt(1, 0.0, Shape::Linear)]).is_err());
        assert!(Curve::new(vec![pt(0, 0.0, Shape::Curve(2.0))]).is_err());
    }
}
