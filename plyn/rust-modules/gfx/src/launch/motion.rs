//! Snow Loop in a 1600 × 900 viewport. The clock moves over *distance*, so
//! changing the spacing of the control points doesn't change the acceleration.
use super::{atlas::RECTS, Vertex};
use std::sync::OnceLock;

type Point = [f32; 2];
type Tint = [f32; 4];
const STEPS: usize = 2200;

fn smooth(u: f32) -> f32 {
    let v = u.clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}

fn track() -> Vec<Point> {
    let mut p = [-120.0_f32, 112.0];
    let mut length = 0.0;
    let mut samples = Vec::with_capacity(2049);
    samples.push((length, p));
    for [b, c, d] in [
        [[311., 82.], [245., 684.], [708., 684.]],
        [[1055., 684.], [1150., 194.], [803., 194.]],
        [[438., 194.], [528., 684.], [894., 684.]],
        [[1270., 684.], [1382., 455.], [1790., 491.]],
    ] {
        let a = p;
        for i in 1..=512 {
            let t = i as f32 / 512.;
            let s = 1. - t;
            let q: Point = std::array::from_fn(|j| {
                s * s * s * a[j] + 3. * t * s * (s * b[j] + t * c[j]) + t * t * t * d[j]
            });
            length += (q[0] - p[0]).hypot(q[1] - p[1]);
            samples.push((length, q));
            p = q;
        }
    }
    let mut i = 1;
    (0..=STEPS).map(|k| {
        let distance = length * (k as f32 / STEPS as f32);
        while samples[i].0 < distance { i += 1; }
        let (lo, a) = samples[i - 1];
        let (hi, b) = samples[i];
        let u = (distance - lo) / (hi - lo);
        std::array::from_fn(|j| a[j] + (b[j] - a[j]) * u)
    }).collect()
}

fn point(ms: f32) -> Point {
    // Milliseconds, fraction of the course, speed in fractions per millisecond.
    const KEYS: [(f32, f32, f32); 5] = [
        (0., 0., 0.00022), (575., 0.239, 0.00064), (1100., 0.488, 0.00031),
        (1640., 0.751, 0.00068), (2180., 1., 0.00049),
    ];
    static COURSE: OnceLock<Vec<Point>> = OnceLock::new();
    let pts = COURSE.get_or_init(track);
    for pair in KEYS.windows(2) {
        let (a, x, m) = pair[0];
        let (b, y, n) = pair[1];
        if ms <= b {
            let u = ((ms - a) / (b - a)).max(0.);
            let s = 1. - u;
            let d = x + (y - x) * smooth(u) + (b - a) * u * s * (m * s - n * u);
            return pts[(d.clamp(0., 1.) * STEPS as f32).round() as usize];
        }
    }
    pts[STEPS]
}

#[derive(Clone, Copy)]
struct Pose {
    at: Point,
    cos: f32,
    sin: f32,
}

impl Pose {
    fn at(ms: f32) -> Self {
        let [x, y] = point(ms - 12.);
        let [u, v] = point(ms + 12.);
        let (sin, cos) = (v - y).atan2(u - x).sin_cos();
        Self { at: point(ms), cos, sin }
    }

    fn offset(self, x: f32, y: f32) -> Point {
        [self.at[0] + x * self.cos - y * self.sin, self.at[1] + x * self.sin + y * self.cos]
    }

    fn edge(self) -> Point { self.offset(-67., 39.) }
}

fn quad(out: &mut Vec<Vertex>, id: usize, color: Tint, position: impl Fn(f32, f32) -> Point) {
    let [_, _, _, _, l, t, r, b] = RECTS[id];
    let vertex = |u, v| Vertex {
        xy: position(u, v), uv: [l + u * (r - l), t + v * (b - t)], color,
    };
    let (a, b, c, d) = (vertex(0., 0.), vertex(1., 0.), vertex(1., 1.), vertex(0., 1.));
    out.extend([a, b, c, a, c, d]);
}

fn sled(pose: Pose, out: &mut Vec<Vertex>) {
    let bank = 0.96 * pose.sin * pose.cos;
    let (tilt, height) = (bank * 0.77).sin_cos();
    for (id, x, y, degrees) in [
        (1, 60., 35. - 12. * bank, -14.),
        (0, -70., 48. + 19. * bank, -22.),
        (2, 19., -20., -5. - 6. * bank),
    ] {
        let [_, _, w, h, ..] = RECTS[id];
        let (s, c) = degrees.to_radians().sin_cos();
        quad(out, id, [1.; 4], |u, v| {
            let (dx, dy) = (w * (u - 0.5), h * (v - 0.5));
            let (a, b) = (x + dx * c - dy * s, y + dx * s + dy * c);
            pose.offset(0.72 * (a - 0.14 * tilt * b), 0.72 * (b * height + 0.065 * bank * a))
        });
    }
}

fn dot(out: &mut Vec<Vertex>, [x, y]: Point, radius: f32, color: Tint) {
    quad(out, 8, color, |u, v| [x + (2. * u - 1.) * radius, y + (2. * v - 1.) * radius]);
}

fn ice(ms: f32, out: &mut Vec<Vertex>) {
    let strength = 0.72 * (1. - smooth((ms - 1800.) / 520.));
    let mut a = Pose::at(ms).edge();
    if strength > 0. {
        for i in 0..130 {
            let t = ms - 10. * i as f32;
            if t < 0. { break; }
            let b = Pose::at(t - 10.).edge();
            let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
            let length = dx.hypot(dy);
            if length > 0. {
                let alpha = strength * (1. - i as f32 / 130.).powf(0.86);
                let color = if i < 10 { [1., 163. / 255., 97. / 255., alpha] }
                            else { [195. / 255., 230. / 255., 1., alpha] };
                let k = 1.7 / length;
                quad(out, 14, color, |u, v| {
                    let r = (2. * v - 1.) * k;
                    [a[0] + dx * u - dy * r, a[1] + dy * u + dx * r]
                });
                dot(out, a, 1.7, color);
            }
            a = b;
        }
    }
    for i in 0..76 {
        let life = (170 + i * 31 % 180) as f32;
        let q = (ms / life + i as f32 * 0.618).fract();
        let pose = Pose::at(ms - q * life);
        let [x, y] = pose.edge();
        let distance = (24 + i * 43 % 156) as f32 * q;
        let fall = q * q * 76. - 4. * q * (1. - q) * (i * 21 % 52) as f32;
        dot(out, [x - distance * pose.cos, y - distance * pose.sin + fall],
            (1 + i % 3) as f32, [213. / 255., 239. / 255., 1., 0.8 * (1. - q).powf(1.8)]);
    }
}

pub(super) fn scene(ms: f32, brand: f32, out: &mut Vec<Vertex>) {
    ice(ms, out);
    sled(Pose::at(ms), out);
    if brand > 0. {
        for id in 3..=6 {
            let [x, y, w, h, ..] = RECTS[id];
            quad(out, id, [1., 1., 1., brand], |u, v| {
                [800. + 0.44 * (x + w * u - 192.5), 789. + 0.44 * (y + h * v - 99.)]
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gravity_keyframes_follow_the_snow_loop_by_arc_length() {
        for (ms, x, y) in [(0., -120., 112.), (575., 516.75, 640.03), (1100., 902.55, 210.80),
                           (1640., 916.91, 683.71), (2180., 1790., 491.)] {
            let p = point(ms);
            assert!((p[0] - x).hypot(p[1] - y) < 0.3, "{ms} {p:?}");
        }
        assert_eq!(point(-12.), point(0.));
        assert_eq!(point(4300.), point(2180.));
    }

    #[test]
    fn the_sled_has_a_fixed_scale_and_rotates_through_a_complete_loop() {
        let mut v = Vec::new();
        let mut upside_down = false;
        for ms in (0..=2180).step_by(10) {
            v.clear();
            let pose = Pose::at(ms as f32);
            upside_down |= pose.cos < -0.95;
            sled(pose, &mut v);
            assert_eq!(v.len(), 18);
            let [x, y] = v[12].xy;
            let [a, b] = v[13].xy;
            assert!(((x - a).hypot(y - b) - 180. * 0.72).abs() < 2.0);
        }
        assert!(upside_down);
    }

    #[test]
    fn particles_trace_and_letters_are_bounded_and_finite() {
        let mut v = Vec::new();
        for ms in (0..=2600).step_by(7) {
            v.clear();
            scene(ms as f32, 0.0, &mut v);
            assert!(v.len() <= 2200 && v.len() % 6 == 0);
            let count = v.len();
            v.clear();
            scene(ms as f32, 1.0, &mut v);
            assert_eq!(v.len(), count + 24);
            assert!(v.iter().all(|v| v.xy.into_iter().all(f32::is_finite)
                    && v.color.into_iter().all(|c| (0.0..=1.0).contains(&c))));
        }
    }
}
