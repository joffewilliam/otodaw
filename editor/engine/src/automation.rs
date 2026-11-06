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
