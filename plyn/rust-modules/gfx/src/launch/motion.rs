//! Launch choreography in SVG design units. Each frame depends only on elapsed time.
use super::{atlas::RECTS, Vertex};
use std::f32::consts::PI;

type Point = [f32; 2];
type Tint = [f32; 4];
const GLOW: usize = 10;
const SNOW: [[u8; 3]; 4] = [[250, 118, 4], [255; 3], [245, 11, 79], [186, 214, 255]];

fn tint(i: usize, alpha: f32) -> Tint {
    let [r, g, b] = SNOW[i % 4].map(|v| v as f32 / 255.0);
    [r, g, b, alpha]
}

fn white(alpha: f32) -> Tint {
    [1.0, 1.0, 1.0, alpha]
}

fn progress(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

fn smooth(t: f32, a: f32, b: f32) -> f32 {
    let u = progress(t, a, b);
    u * u * (3.0 - 2.0 * u)
}

fn bump(t: f32, a: f32, b: f32) -> f32 {
    if t <= a || t >= b { 0.0 } else { (PI * smooth(t, a, b)).sin() }
}

fn arc(t: f32, a: f32, b: f32) -> f32 {
    let u = progress(t, a, b);
    4.0 * u * (1.0 - u)
}

fn remaining(t: f32, a: f32, b: f32) -> f32 {
    (1.0 - progress(t, a, b)).powi(3)
}

// Basis columns and origin. Child transforms act before their SVG parent.
#[derive(Clone, Copy)]
struct Transform {
    x: Point,
    y: Point,
    origin: Point,
}

impl Transform {
    fn vector(self, [x, y]: Point) -> Point {
        [self.x[0] * x + self.y[0] * y, self.x[1] * x + self.y[1] * y]
    }

    fn at(self, point: Point) -> Point {
        let [x, y] = self.vector(point);
        [x + self.origin[0], y + self.origin[1]]
    }

    fn shift(self, x: f32, y: f32) -> Self {
        Self { origin: self.at([x, y]), ..self }
    }

    fn group(self, pos: Point, angle: f32, [w, h]: Point, [cx, cy]: Point) -> Self {
        let (s, c) = angle.to_radians().sin_cos();
        Self {
            x: self.vector([w * c, w * s]),
            y: self.vector([-h * s, h * c]),
            origin: self.at([pos[0] + cx, pos[1] + cy]),
        }.shift(-cx, -cy)
    }

    fn sled(self, pos: Point, angle: f32, scale: Point) -> Self {
        self.group(pos, angle, scale, [101.0, 152.0])
            .group([1.0, 17.0], 0.0, [0.91; 2], [0.0; 2])
    }
}

const ROOT: Transform = Transform {
    x: [1.0, 0.0],
    y: [0.0, 1.0],
    origin: [0.0, -34.0],
};

fn vertex(id: usize, xy: Point, [u, v]: Point, color: Tint) -> Vertex {
    // The glow is a continuous SVG gradient. Zero RGB selects it in the
    // shader, with local unit-square coordinates instead of an atlas sample.
    if id == GLOW {
        return Vertex { xy, uv: [u, v], color: [0., 0., 0., color[3]] };
    }
    let [_, _, _, _, l, t, r, b] = RECTS[id];
    Vertex { xy, uv: [l + u * (r - l), t + v * (b - t)], color }
}

fn sprite(out: &mut Vec<Vertex>, id: usize, tr: Transform, color: Tint) {
    if color[3] <= 0.0 {
        return;
    }
    let [x, y, w, h, ..] = RECTS[id];
    for [u, v] in [[0., 0.], [1., 0.], [1., 1.], [0., 0.], [1., 1.], [0., 1.]] {
        out.push(vertex(id, tr.at([x + w * u, y + h * v]), [u, v], color));
    }
}

fn rear(out: &mut Vec<Vertex>, tr: Transform, cover: f32) {
    if cover >= 1.0 {
        sprite(out, 1, tr, white(1.0));
        return;
    }
    let rail = tr.shift(73.0, -31.0);
    if cover <= 0.0 {
        sprite(out, 13, rail, white(1.0));
        return;
    }

    // Clip the full rail perpendicular to its straight stroke, then round the moving end.
    let start = [17.0 + 69.0 * cover, 105.0 + 39.0 * cover];
    let distance = |[x, y]: Point| 69.0 * (x - start[0]) + 39.0 * (y - start[1]);
    let [x, y, w, h, ..] = RECTS[13];
    let mut polygon = [[0.0; 2]; 5];
    let mut n = 0;
    let mut a = [x, y + h];
    for b in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
        let (da, db) = (distance(a), distance(b));
        if (da < 0.0) != (db < 0.0) {
            let f = da / (da - db);
            polygon[n] = [a[0] + f * (b[0] - a[0]), a[1] + f * (b[1] - a[1])];
            n += 1;
        }
        if db >= 0.0 {
            polygon[n] = b;
            n += 1;
        }
        a = b;
    }
    for i in 2..n {
        for p in [polygon[0], polygon[i - 1], polygon[i]] {
            let uv = [(p[0] - x) / w, (p[1] - y) / h];
            out.push(vertex(13, rail.at(p), uv, white(1.0)));
        }
    }
    sprite(out, 8, rail.group(start, 0.0, [10.5; 2], [0.0; 2]), tint(2, 1.0));
}

fn spray(out: &mut Vec<Vertex>, t: f32, [x, y]: Point, dir: f32, count: usize) {
    for i in 0..count {
        let k = i as f32;
        let u = progress(t, k * 6.0, 225.0 + (i % 4) as f32 * 36.0);
        if u <= 0.0 || u >= 1.0 {
            continue;
        }
        let dx = dir * (28.0 + k * 10.0) * u;
        let dy = -(38.0 + (i % 4) as f32 * 18.0) * 4.0 * u * (1.0 - u) + 18.0 * u;
        let fade = 1.0 - u * u;
        let (id, scale) = if i % 4 == 1 {
            (9, [8.0 * fade, 10.0 * fade])
        } else {
            (8, [(2.0 + (i % 3) as f32) * fade; 2])
        };
        let tr = ROOT.group([x + dx, y + dy], u * 90.0, scale, [0.0; 2]);
        sprite(out, id, tr, tint(i, fade));
    }
}

fn intro(t: f32, out: &mut Vec<Vertex>) {
    let s = |a, b| smooth(t, a, b);
    let wave = |a, b| bump(t, a, b);
    let travel = 211.0 * (1.0 - s(796., 1190.)) + 18.0 * wave(658., 850.)
        - 11.0 * wave(1080., 1330.);
    let press = 0.14 * wave(613., 811.) + 0.105 * wave(1160., 1310.);
    let tilt = 6.0 * wave(620., 797.) - 14.0 * wave(780., 1040.)
        + 10.0 * wave(980., 1180.) - 4.0 * wave(1170., 1350.);
    let lift = -71.0 * arc(t, 800., 1160.) - 8.0 * arc(t, 1220., 1360.);
    let sled = ROOT.sled([travel, lift], tilt, [1.0 + press * 0.45, 1.0 - press]);
    let glow = s(50., 340.) * (1.0 - s(800., 1510.));
    sprite(out, GLOW, ROOT.shift(travel + 98.0, 110.0), white(glow));

    let mut runners = [sled; 2];
    for (i, runner) in runners.iter_mut().enumerate() {
        let a = i as f32 * 68.0;
        let q = remaining(t, a, a + 405.);
        let dx = -1100.0 * q + [25., 49.][i] * wave(a + 165., a + 441.);
        let dy = dx * 0.21 - [9., 23.][i] * wave(a + 90., a + 330.);
        let angle = [9., 13.][i] * q - 13.0 * wave(a + 164., a + 366.)
            + 4.0 * wave(a + 342., a + 448.);
        let pivot = [[76., 134.], [149., 103.]][i];
        *runner = sled.group([dx, dy], angle, [1.; 2], pivot);

        let opacity = (1.0 - s(a + 135., a + 287.)) * s(a, a + 55.);
        if opacity > 0.0 {
            let tr = ROOT.shift(travel + 0.91 * dx + [16., 83.][i], 0.91 * dy + [117., 88.][i]);
            for p in [[0., 0.], [-540., -114.], [0., -12.]] {
                out.push(vertex(11 + i, tr.at(p), [1.0 + p[0] / 540.0, 0.5], white(opacity)));
            }
        }
    }
    spray(out, t - 625., [247., 143.], -1., 6);
    spray(out, t - 801., [393., 141.], 1., 8);
    spray(out, t - 1160., [38., 151.], -1., 7);
    sprite(out, 0, runners[0], white(1.0));
    rear(out, runners[1], s(540., 635.));

    let drop = progress(t, 342., 625.);
    let dy = -316.0 * (1.0 - drop * drop) + 6.0 * wave(609., 674.) - 15.0 * arc(t, 670., 790.);
    let angle = -22.0 * (1.0 - drop) + 5.0 * wave(605., 730.);
    let deck = sled.group([-70.0 * (1.0 - drop), dy], angle, [1.; 2], [110., 64.]);
    sprite(out, 2, deck, white(s(343., 435.)));

    for (i, cx) in [20., 107., 217., 327.].into_iter().enumerate() {
        let a = 1080.0 + i as f32 * 60.0;
        let rem = |duration| remaining(t, a, a + duration);
        let letter = ROOT.shift(225., 10.).group(
            [16.0 * rem(230.), 43.0 * rem(220.) - 12.0 * wave(a + 45., a + 267.)],
            -8.0 * rem(180.),
            [1.0 - 0.12 * rem(200.), 1.0 + 0.065 * wave(a + 123., a + 270.)],
            [cx, 134.],
        );
        sprite(out, 3 + i, letter, white(s(a, a + 125.)));
    }
    sprite(out, 7, ROOT.shift(0., 12.0 * remaining(t, 1260., 1570.)), white(s(1260., 1570.)));
}

// Both quadratic edges share x. The SVG gradient follows horizontal position,
// so use the projected distance along x, independent of the curve parameter.
fn section(v: f32, length: f32, rise: f32) -> (f32, f32, f32) {
    let a = (1.0 - v).powi(2);
    let b = 2.0 * v * (1.0 - v);
    let c = v * v;
    let y = -0.5 * rise * b + (50.0 - rise) * c;
    (-length * (0.45 * b + c), y - 7.0 * a, y + 7.0 * a + 13.0 * b)
}

fn streaks(out: &mut Vec<Vertex>, x: f32, y: f32, u: f32) {
    let alpha = smooth(u, 0.24, 0.52) * (1.0 - smooth(u, 0.78, 1.0));
    if alpha <= 0.0 {
        return;
    }
    let length = 585.0 * u;
    let rise = (375.0 * u * u - 52.0 * PI * (PI * u).cos()) / (2800.0 * u + 1.0) * length;
    const STEPS: usize = 24;
    for (i, [dx, dy]) in [[18., 113.], [148., 119.]].into_iter().enumerate() {
        let tr = ROOT.shift(x + dx, y + dy);
        let mut prev = section(0., length, rise);
        for j in 1..=STEPS {
            let next = section(j as f32 / STEPS as f32, length, rise);
            let (ax, top, bottom) = prev;
            let (bx, upper, lower) = next;
            let mut add = |px, py| {
                out.push(vertex(11 + i, tr.at([px, py]), [1.0 + px / length, 0.5], white(alpha)));
            };
            add(ax, top);
            add(ax, bottom);
            add(bx, upper);
            if j < STEPS {
                add(bx, upper);
                add(ax, bottom);
                add(bx, lower);
            }
            prev = next;
        }
    }
}

fn exit(t: f32, out: &mut Vec<Vertex>) {
    let caption = smooth(t, 0., 175.);
    sprite(out, 7, ROOT.shift(0., 10.0 * caption), white(1.0 - caption));
    for i in 0..4 {
        let a = 80.0 + 41.0 * i as f32;
        let v = smooth(t, a, a + 176.);
        sprite(out, 3 + i, ROOT.shift(225.0 + 44.0 * v, 10.0 - 49.0 * v), white(1.0 - v));
    }
    for i in 0..11 {
        let k = i as f32;
        let start = 185.0 + 6.0 * k;
        let v = progress(t, start, start + 220.0 + 28.0 * (i % 4) as f32);
        if v <= 0.0 || v >= 1.0 {
            continue;
        }
        let x = 8.0 - (36.0 + 13.0 * k) * v;
        let y = 144.0 - 4.0 * v * (1.0 - v) * (30.0 + 17.0 * (i % 5) as f32) + 24.0 * v;
        let dot = ROOT.group([x, y], 0., [3.0 + (i % 3) as f32; 2], [0.; 2]);
        sprite(out, 8, dot, tint(i, 1.0 - v * v));
    }

    let u = progress(t, 175., 645.);
    let x = -39.0 * smooth(t, 0., 190.) + 1400.0 * u * u;
    let y = -52.0 * (PI * u).sin() + 125.0 * u.powi(3);
    streaks(out, x, y, u);
    let tilt = 6.0 * bump(t, 0., 200.) - 13.0 * bump(t, 155., 443.) + 13.0 * smooth(t, 370., 600.);
    let squash = 0.14 * bump(t, 0., 242.);
    let sled = ROOT.sled([x, y], tilt, [1.0 + squash * 0.48, 1.0 - squash]);
    for id in 0..3 {
        sprite(out, id, sled, white(1.0));
    }
}

pub(super) fn scene(ms: f32, out: &mut Vec<Vertex>) {
    if ms <= 2400.0 {
        intro(ms, out);
    } else {
        exit(ms - 2400.0, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.001, "{a} vs {b}");
    }

    #[test]
    fn hop_and_nested_pivot() {
        close(arc(800., 800., 1160.), 0.);
        close(arc(980., 800., 1160.), 1.);
        close(arc(1160., 800., 1160.), 0.);
        let tr = ROOT.sled([211., -71.], -14., [1.063, 0.86]);
        let [x, y] = tr.at([100. / 0.91, 135. / 0.91]);
        close(x, 312.);
        close(y, 47.);
    }

    #[test]
    fn moving_cap_and_sled_match_reference_keyframes() {
        let mut frame = Vec::new();
        scene(587.5, &mut frame);
        // The cap is immediately behind the deck. Average opposite corners.
        let cap = &frame[frame.len() - 12..];
        close((cap[0].xy[0] + cap[2].xy[0]) * 0.5, 212.0 + 0.91 * (51.5 + 73.0));
        close((cap[0].xy[1] + cap[2].xy[1]) * 0.5, -17.0 + 0.91 * (124.5 - 31.0));

        // At both instants the last three sprites are the assembled sled.
        for (ms, x, y, angle) in [
            (980.0, 216.92773, 81.0, -5.76859_f32),
            (2810.0, 412.0, 115.625, -0.43970_f32),
        ] {
            frame.clear();
            scene(ms, &mut frame);
            let front = &frame[frame.len() - 18];
            let (s, c) = angle.to_radians().sin_cos();
            let dx = 0.91 * RECTS[0][0] - 100.0;
            let dy = 0.91 * RECTS[0][1] - 135.0;
            close(front.xy[0], x + c * dx - s * dy);
            close(front.xy[1], y - 34.0 + s * dx + c * dy);
        }
    }

    #[test]
    fn only_the_first_quad_is_the_glow_and_it_fades_before_the_hold() {
        let mut frame = Vec::new();
        for ms in 0..=3050 {
            frame.clear();
            scene(ms as f32, &mut frame);
            let glowing = (51..1510).contains(&ms);
            for (i, v) in frame.iter().enumerate() {
                assert_eq!(v.color[..3] == [0.; 3], glowing && i < 6);
            }
            if glowing {
                assert_eq!(frame[0].uv, [0., 0.]);
                assert_eq!(frame[2].uv, [1., 1.]);
                close(frame[0].color[3], smooth(ms as f32, 50., 340.) * (1. - smooth(ms as f32, 800., 1510.)));
            }
        }
    }

    #[test]
    fn caption_midpoint_and_hold_match_exit_start() {
        let mut frame = Vec::new();
        scene(1415., &mut frame);
        let caption = frame.last().unwrap();
        close(caption.color[3], 0.5);
        close(caption.xy[1], RECTS[7][1] + RECTS[7][3] - 34. + 1.5);
        frame.clear();
        scene(2400., &mut frame);
        exit(0., &mut frame);
        assert_eq!(frame.len(), 96);
        // Exit paints caption and type behind the sled.
        for (i, j) in [5, 6, 7, 1, 2, 3, 4, 0].into_iter().enumerate() {
            for k in 0..6 {
                let a = &frame[i * 6 + k];
                let b = &frame[48 + j * 6 + k];
                close(a.xy[0], b.xy[0]);
                close(a.xy[1], b.xy[1]);
                assert_eq!(a.uv, b.uv);
                assert_eq!(a.color, b.color);
            }
        }
    }

    #[test]
    fn trail_edges_converge_and_gradient_tracks_x() {
        assert_eq!(section(0., 400., 30.), (0., -7., 7.));
        assert_eq!(section(0.5, 400., 30.), (-190., -4.25, 5.75));
        assert_eq!(section(1., 400., 30.), (-400., 20., 20.));
        let mut frame = Vec::new();
        streaks(&mut frame, 0., 0., 0.5);
        for (i, strip) in frame.chunks_exact(frame.len() / 2).enumerate() {
            let [_, _, _, _, left, _, right, _] = RECTS[11 + i];
            for v in strip {
                let u = 1.0 + (v.xy[0] - [18., 148.][i]) / 292.5;
                close(v.uv[0], left + (right - left) * u);
            }
        }
    }

    #[test]
    fn triangle_bounds_and_clear_finish() {
        let mut frame = Vec::new();
        for ms in 0..=3050 {
            frame.clear();
            scene(ms as f32, &mut frame);
            assert_eq!(frame.len() % 3, 0);
            assert!(frame.len() <= 400);
            for v in &frame {
                assert!(v.xy.iter().all(|n| n.is_finite()));
                assert!(v.uv.iter().chain(&v.color).all(|n| (0.0..=1.0).contains(n)));
            }
        }
        assert!(frame.iter().all(|v| v.xy[0] > 1108.0));
    }
}
