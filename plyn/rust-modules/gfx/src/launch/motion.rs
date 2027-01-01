//! Sprint in a 1600 × 900 viewport. Two runners draw level, the mark's top fades in as the
//! pink stroke shortens, and the finished mark accelerates away. Milliseconds throughout.
//!
//! The scene target has no multisampling. Every outline is therefore a solid core with a rim
//! one design pixel wide that fades to nothing, centred on the authored edge.
use super::{atlas::RECTS, Vertex};
use std::{f32::consts::PI, sync::OnceLock};

type Point = [f32; 2];
type Tint = [f32; 4];
/// A point of the mark and its coverage.
type Corner = (Point, f32);

const SCALE: f32 = 0.72;
const RADIUS: f32 = 10.5;
/// Half the soft rim, in the mark's own units.
const SOFT: f32 = 0.5 / SCALE;
const CURVE_STEPS: usize = 24;
const CAP_STEPS: usize = 16;
const STROKE_TRIANGLES: usize = 6 * (1 + CURVE_STEPS) + 6 * CAP_STEPS;
const WORDMARK: std::ops::RangeInclusive<usize> = 3..=6;
const PINK: Tint = [245. / 255., 11. / 255., 79. / 255., 1.];
const ORANGE: Tint = [250. / 255., 118. / 255., 4. / 255., 1.];

/// Where the runners' level cruise may end. Later while there is no page to go to.
const EXIT: f32 = 925.;
const CRUISE: f32 = 0.117;
/// A held mark coasts to a stop, at most `CRUISE * COAST` further on.
const COAST: f32 = 800.;
const GONE: f32 = 725.;

fn smooth(t: f32, start: f32, end: f32) -> f32 {
    let u = ((t - start) / (end - start)).clamp(0., 1.);
    u * u * (3. - 2. * u)
}

fn lerp(a: Point, b: Point, t: f32) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn offset(p: Point, direction: Point, distance: f32) -> Point {
    [p[0] + direction[0] * distance, p[1] + direction[1] * distance]
}

fn direction(a: Point, b: Point) -> Point {
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    let length = x.hypot(y);
    [x / length, y / length]
}

/// The mark's centre. `exit` is when it leaves, infinite while it is held. Both the position
/// and the speed are continuous there.
fn centre(ms: f32, exit: f32) -> f32 {
    let q = (1. - (ms - 95.) / 530.).max(0.);
    // A ready page can release the runners before the normal coast.
    let held = (ms.min(exit) - EXIT).max(0.);
    let after = (ms - exit).max(0.);
    let coast = (-held / COAST).exp();
    800. + CRUISE * (ms.min(EXIT).min(exit) - 790. + COAST * (1. - coast) + after * coast)
        - 934. * q.powf(2.5) + 983. * (after / 480.).powf(2.7)
}

struct Painter<'a> {
    out: &'a mut Vec<Vertex>,
    origin: Point,
    color: Tint,
}

impl Painter<'_> {
    fn triangle(&mut self, corners: [Corner; 3]) {
        // The middle of the atlas's solid white patch.
        let [_, _, _, _, l, t, r, b] = RECTS[14];
        let uv = [(l + r) / 2., (t + b) / 2.];
        let [red, green, blue, alpha] = self.color;
        self.out.extend(corners.map(|([x, y], coverage)| Vertex {
            xy: [self.origin[0] + x * SCALE, self.origin[1] + y * SCALE],
            uv,
            color: [red, green, blue, alpha * coverage],
        }));
    }

    fn quad(&mut self, [a, b]: [Corner; 2], [c, d]: [Corner; 2]) {
        self.triangle([a, b, d]);
        self.triangle([a, d, c]);
    }

    /// Consecutive cross-sections of a stroke, from one rim to the other.
    fn segment(&mut self, from: [Corner; 4], to: [Corner; 4]) {
        for i in 0..3 {
            self.quad([from[i], from[i + 1]], [to[i], to[i + 1]]);
        }
    }

    fn stroke(&mut self, start: Point, join: Point, control: Point, end: Point) {
        // The authored line and curve tangents differ by less than 0.005°.
        // Sharing one cross-section keeps the joint and the closing tail seamless.
        let tangent = direction(join, control);
        let mut last = section(join, tangent);
        if start != join {
            self.segment(section(start, tangent), last);
        }
        self.cap(start, tangent, -1.);
        for step in 1..=CURVE_STEPS {
            let t = step as f32 / CURVE_STEPS as f32;
            let (a, b) = (lerp(join, control, t), lerp(control, end, t));
            let next = section(lerp(a, b, t), direction(a, b));
            self.segment(last, next);
            last = next;
        }
        self.cap(end, direction(control, end), 1.);
    }

    fn cap(&mut self, centre: Point, tangent: Point, side: f32) {
        let across = [-tangent[1], tangent[0]];
        let edge = |step: usize| {
            let (sin, cos) = (PI * step as f32 / CAP_STEPS as f32).sin_cos();
            [(RADIUS - SOFT, 1.), (RADIUS + SOFT, 0.)].map(|(radius, coverage)| {
                (offset(offset(centre, across, radius * cos), tangent, side * radius * sin), coverage)
            })
        };
        let mut last = edge(0);
        for step in 1..=CAP_STEPS {
            let next = edge(step);
            self.triangle([(centre, 1.), last[0], next[0]]);
            self.quad(last, next);
            last = next;
        }
    }
}

fn section(centre: Point, tangent: Point) -> [Corner; 4] {
    let across = [-tangent[1], tangent[0]];
    [(RADIUS + SOFT, 0.), (RADIUS - SOFT, 1.), (SOFT - RADIUS, 1.), (-RADIUS - SOFT, 0.)]
        .map(|(distance, coverage)| (offset(centre, across, distance), coverage))
}

fn quadratic(points: &mut Vec<Point>, control: Point, end: Point) {
    const STEPS: usize = 8;
    let start = *points.last().unwrap();
    points.extend((1..=STEPS).map(|step| {
        let t = step as f32 / STEPS as f32;
        lerp(lerp(start, control, t), lerp(control, end, t), t)
    }));
}

fn top_mesh() -> &'static [[Corner; 3]] {
    static MESH: OnceLock<Vec<[Corner; 3]>> = OnceLock::new();
    MESH.get_or_init(|| {
        let mut body = vec![[98., 17.]];
        quadratic(&mut body, [110., 10.], [122., 17.]);
        body.push([193., 57.]);
        quadratic(&mut body, [205., 64.], [193., 71.]);
        body.push([122., 111.]);
        quadratic(&mut body, [110., 118.], [98., 111.]);
        body.push([27., 71.]);
        quadratic(&mut body, [15., 64.], [27., 57.]);

        let mut hole = vec![[136., 60.8607]];
        quadratic(&mut hole, [142., 64.], [136., 67.1393]);
        hole.push([100., 85.9754]);
        quadratic(&mut hole, [94., 89.1147], [94., 82.8361]);
        hole.push([94., 45.1639]);
        quadratic(&mut hole, [94., 38.8853], [100., 42.0246]);
        tessellate([soften(&body, -1.), soften(&hole, 1.)])
    })
}

/// Pairs each point of a clockwise contour's solid edge with its transparent one.
/// `solid` is the side the fill is on: 1 outside the contour, -1 inside.
fn soften(contour: &[Point], solid: f32) -> Vec<[Point; 2]> {
    let n = contour.len();
    (0..n).map(|i| {
        let p = contour[i];
        let [ax, ay] = direction(contour[(i + n - 1) % n], p);
        let [bx, by] = direction(p, contour[(i + 1) % n]);
        let reach = SOFT * solid / (1. + ax * bx + ay * by);
        let miter = [ay + by, -ax - bx];
        // On a fixed grid the left and right halves share their heights.
        [reach, -reach].map(|d| offset(p, miter, d).map(|v| (v * 1024.).round() / 1024.))
    }).collect()
}

/// Fills between the solid edges in horizontal bands and adds the rims. The contours are first
/// split at every band, so that fill and rim share all their corners and cannot leave a seam
/// or overlap while the top is translucent.
fn tessellate(contours: [Vec<[Point; 2]>; 2]) -> Vec<[Corner; 3]> {
    let mut heights: Vec<f32> = contours.iter().flatten().map(|[p, _]| p[1]).collect();
    heights.sort_unstable_by(f32::total_cmp);
    heights.dedup();

    let mut mesh = Vec::new();
    let mut quad = |a: Corner, b: Corner, c: Corner, d: Corner| mesh.extend([[a, b, c], [a, c, d]]);
    let mut edges = Vec::new();
    for contour in contours {
        for (i, &[a, soft_a]) in contour.iter().enumerate() {
            let [b, soft_b] = contour[(i + 1) % contour.len()];
            let mut last = [a, soft_a];
            let mut step = |next: [Point; 2]| {
                quad((last[0], 1.), (next[0], 1.), (next[1], 0.), (last[1], 0.));
                edges.push(if last[0][1] < next[0][1] { [last[0], next[0]] } else { [next[0], last[0]] });
                last = next;
            };
            let mut split = |&y: &f32| {
                if a[1].min(b[1]) < y && y < a[1].max(b[1]) {
                    let t = (y - a[1]) / (b[1] - a[1]);
                    step([[lerp(a, b, t)[0], y], lerp(soft_a, soft_b, t)]);
                }
            };
            if a[1] < b[1] { heights.iter().for_each(&mut split) } else { heights.iter().rev().for_each(&mut split) }
            step([b, soft_b]);
        }
    }
    // Across a band the edges keep their order. Successive pairs give the
    // even-odd fill and leave the cutout open.
    for band in heights.windows(2) {
        let mut across: Vec<_> = edges.iter().filter(|[p, q]| p[1] == band[0] && q[1] == band[1]).collect();
        across.sort_unstable_by(|a, b| (a[0][0] + a[1][0]).total_cmp(&(b[0][0] + b[1][0])));
        debug_assert_eq!(across.len() % 2, 0);
        for pair in across.chunks_exact(2) {
            let ([lt, lb], [rt, rb]) = (pair[0], pair[1]);
            quad((*lt, 1.), (*rt, 1.), (*rb, 1.), (*lb, 1.));
        }
    }
    mesh
}

/// The most vertices a scene can take. Also prepares the mark before its first frame.
pub(super) fn capacity() -> usize {
    3 * (2 * STROKE_TRIANGLES + top_mesh().len()) + 6 * WORDMARK.count()
}

pub(super) fn scene(ms: f32, exit: f32, brand: f32, out: &mut Vec<Vertex>) {
    if ms - exit < GONE {
        let base = centre(ms, exit);
        let lead = 62. * (1. - smooth(ms, 120., 515.));
        let split = 47. * (1. - smooth(ms, 175., 540.)) * SCALE;
        let tail = 1. - smooth(ms, 545., 755.);
        let top = smooth(ms, 510., 725.);
        let origin = [base - 110. * SCALE, 450. - 89. * SCALE];
        let mut painter = Painter { out, origin: [origin[0] + lead, origin[1] - split], color: PINK };
        painter.stroke([159. - 69. * tail, 113. - 39. * tail], [159., 113.], [202., 137.3], [202., 99.3]);
        painter.origin = [origin[0] - lead, origin[1] + split];
        painter.color = ORANGE;
        painter.stroke([17., 105.], [86., 144.], [129., 168.3], [129., 130.3]);
        if top > 0. {
            painter.origin = origin;
            painter.color = [1., 1., 1., top];
            for &triangle in top_mesh() {
                painter.triangle(triangle);
            }
        }
    }
    if brand > 0. {
        for id in WORDMARK {
            letter(id, brand, out);
        }
    }
}

fn letter(id: usize, alpha: f32, out: &mut Vec<Vertex>) {
    let [x, y, w, h, l, t, r, b] = RECTS[id];
    let [a, b, c, d] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[u, v]| Vertex {
        xy: [800. + 0.44 * (x + w * u - 192.5), 789. + 0.44 * (y + h * v - 99.)],
        uv: [l + u * (r - l), t + v * (b - t)],
        color: [1., 1., 1., alpha],
    });
    out.extend([a, b, c, a, c, d]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: f32 = f32::INFINITY;

    fn drawn(ms: f32, exit: f32, brand: f32) -> Vec<Vertex> {
        let mut out = Vec::new();
        scene(ms, exit, brand, &mut out);
        out
    }

    fn area([a, b, c]: [Point; 3]) -> f32 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }

    /// Coverage of the mark's top at a point, and how many triangles contain it.
    fn cover(p: Point) -> (f32, usize) {
        let mut found = (0., 0);
        for &[a, b, c] in top_mesh() {
            let whole = area([a.0, b.0, c.0]);
            let [u, v, w] = [[p, b.0, c.0], [a.0, p, c.0], [a.0, b.0, p]].map(|t| area(t) / whole);
            if whole != 0. && u > 0. && v > 0. && w > 0. {
                found = (u * a.1 + v * b.1 + w * c.1, found.1 + 1);
            }
        }
        found
    }

    #[test]
    fn the_centre_follows_the_approved_study() {
        for (ms, x) in [(120., -106.114), (755., 795.905), (925., 815.795)] {
            assert!((centre(ms, EXIT) - x).abs() < 0.01, "{ms}");
        }
        for ms in (0..=1650).map(|ms| ms as f32) {
            let q = (1. - (ms - 95.) / 530.).max(0.);
            let r = ((ms - 925.) / 480.).max(0.);
            let x = 800. + (ms - 790.) * 0.117 - 934. * q.powf(2.5) + 983. * r.powf(2.7);
            assert!((centre(ms, EXIT) - x).abs() < 0.01, "{ms}");
        }
    }

    #[test]
    fn a_held_mark_stays_in_view_and_leaves_without_a_jump() {
        for ms in (925..20_000).step_by(16) {
            let x = centre(ms as f32, HELD);
            assert!((815.0..910.0).contains(&x), "{ms} {x}");
        }
        for exit in [925., 1100., 1625., 6000.] {
            let step = |ms| centre(ms + 1., exit) - centre(ms, exit);
            assert_eq!(centre(exit, exit), centre(exit, HELD));
            assert!((step(exit) - step(exit - 1.)).abs() < 0.002, "{exit}");
            for after in 0..725 { assert!(step(exit + after as f32) >= 0.); }
            // Out of the picture before its drawing stops.
            assert!(centre(exit + GONE, exit) > 1600. + 160.);
            assert!(!drawn(exit + GONE - 1., exit, 0.).is_empty());
            assert!(drawn(exit + GONE, exit, 0.).is_empty());
        }
    }

    #[test]
    fn runners_draw_level_as_the_pink_shortens_and_the_top_fades_in() {
        let ends = |ms: f32, tint: Tint| {
            let xs: Vec<_> = drawn(ms, EXIT, 0.).iter()
                .filter(|v| v.color[..3] == tint[..3]).map(|v| v.xy).collect();
            let low = |i: usize| xs.iter().map(|p| p[i]).fold(f32::INFINITY, f32::min);
            let high = |i: usize| xs.iter().map(|p| p[i]).fold(f32::NEG_INFINITY, f32::max);
            [low(0), high(0), low(1), high(1)]
        };
        // Equal runners: the same length until the pink closes.
        let ([pl, pr, ..], [ol, or, ..]) = (ends(120., PINK), ends(120., ORANGE));
        assert!(((pr - pl) - (or - ol)).abs() < 0.8, "{} {}", pr - pl, or - ol);
        let ([_, pr, ..], [_, or, ..]) = (ends(540., PINK), ends(540., ORANGE));
        assert!(((pr - or) - 73. * SCALE).abs() < 0.01);
        assert!(ends(755., PINK)[0] > ends(540., PINK)[0] + 69. * SCALE);

        let white = |ms| drawn(ms, EXIT, 0.).iter().filter(|v| v.color[..3] == [1.; 3])
            .map(|v| v.color[3]).fold(0., f32::max);
        assert_eq!([white(510.), white(617.5), white(725.)], [0., 0.5, 1.]);
    }

    #[test]
    fn the_top_has_an_open_cutout_and_no_seam_or_overlap() {
        // Off 64, where two bands meet and neither strictly contains the point.
        for p in [[83., 64.1], [148., 64.1], [110., 25.], [110., 103.]] {
            assert!((cover(p).0 - 1.).abs() < 0.001, "{p:?} {:?}", cover(p));
        }
        for p in [[96., 64.1], [110., 64.1], [138., 64.1], [110., 11.], [200., 64.1]] {
            assert_eq!(cover(p).1, 0, "{p:?}");
        }
        // The authored edge is half covered.
        for p in [[157.5, 37.], [94., 64.1], [62.5, 91.]] {
            assert!((cover(p).0 - 0.5).abs() < 0.02, "{p:?} {:?}", cover(p));
        }
        let mut solid = 0;
        for y in 0..174 {
            for x in 0..287 {
                let p = [10.013 + x as f32 * 0.7113, 5.017 + y as f32 * 0.6879];
                let (coverage, count) = cover(p);
                assert!(count <= 1, "{p:?}");
                solid += usize::from(coverage > 0.999);
            }
        }
        assert!(solid > 12_000, "{solid}");
    }

    #[test]
    fn every_scene_is_finite_and_fits_the_reserved_vertices() {
        let mut out = Vec::with_capacity(capacity());
        let (pointer, room) = (out.as_ptr(), out.capacity());
        assert!(room < 4000, "{room}");
        for ms in (0..=6000_u16).step_by(7).rev() {
            for exit in [EXIT, 1625., HELD] {
                out.clear();
                scene(ms as f32, exit, 1., &mut out);
                assert_eq!(out.len() % 3, 0);
                assert!(out.iter().all(|v| v.xy.into_iter().all(f32::is_finite)
                    && v.color.into_iter().all(|c| (0.0..=1.0).contains(&c))));
            }
        }
        assert_eq!((out.as_ptr(), out.capacity()), (pointer, room));
        // Everything is on the screen while the pink is still closing.
        out.clear();
        scene(700., HELD, 1., &mut out);
        assert_eq!(out.len(), capacity());
    }
}
