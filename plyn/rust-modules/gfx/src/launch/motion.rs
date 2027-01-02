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

const CRUISE: f32 = 0.117;
const GONE: f32 = 725.;
const WORD_DUCK: (f32, f32) = (95., 455.);
const WORD_SLIDE: (f32, f32) = (840., 1220.);
const WORD_FADE: (f32, f32) = (880., 1220.);
const WORD_MID: f32 = 491.;
const WORD_REST: f32 = 625.;
const WORD_END: f32 = 721.;
const WORD_SCALE: f32 = 0.44144;
const SCREEN_SCALE: f32 = 1.2;
// The atlas rectangles have one unit of transparent margin.
const LETTER_LEFT: f32 = 7.5;
const LETTER_TOP: f32 = 5.5;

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

/// Position and speed are continuous at the mark's departure.
fn centre(ms: f32, exit: f32) -> f32 {
    let q = (1. - (ms - 95.) / 530.).max(0.);
    let r = ((ms - exit) / 480.).max(0.);
    800. + CRUISE * (ms - 790.) - 934. * q.powf(2.5) + 983. * r.powf(2.7)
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

pub(super) fn scene(ms: f32, exit: f32, out: &mut Vec<Vertex>) {
    if ms > WORD_DUCK.0 && ms - exit < GONE {
        mark(ms, exit, out);
    }
    let (top, alpha) = word(ms);
    if alpha > 0. {
        for id in WORDMARK {
            letter(id, top, alpha, out);
        }
    }
}

fn mark(ms: f32, exit: f32, out: &mut Vec<Vertex>) {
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

fn word(ms: f32) -> (f32, f32) {
    let top = WORD_MID
        + (WORD_REST - WORD_MID) * smooth(ms, WORD_DUCK.0, WORD_DUCK.1)
        + (WORD_END - WORD_REST) * smooth(ms, WORD_SLIDE.0, WORD_SLIDE.1);
    (top, 1. - smooth(ms, WORD_FADE.0, WORD_FADE.1))
}

fn letter(id: usize, top: f32, alpha: f32, out: &mut Vec<Vertex>) {
    let [x, y, w, h, l, t, r, b] = RECTS[id];
    let [a, b, c, d] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[u, v]| Vertex {
        xy: [
            862. / SCREEN_SCALE + WORD_SCALE * (x + w * u - LETTER_LEFT),
            top / SCREEN_SCALE + WORD_SCALE * (y + h * v - LETTER_TOP),
        ],
        uv: [l + u * (r - l), t + v * (b - t)],
        color: [1., 1., 1., alpha],
    });
    out.extend([a, b, c, a, c, d]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXIT: f32 = 840.;

    fn scene_at(ms: f32) -> Vec<Vertex> {
        let mut out = Vec::new();
        scene(ms, EXIT, &mut out);
        out
    }

    fn mark_at(ms: f32) -> Vec<Vertex> {
        let mut out = Vec::new();
        mark(ms, EXIT, &mut out);
        out
    }

    fn ends(vertices: &[Vertex], colour: Tint) -> [f32; 2] {
        vertices.iter().filter(|v| v.color[..3] == colour[..3]).fold(
            [f32::INFINITY, f32::NEG_INFINITY], |[left, right], v| {
                let x = v.xy[0] * SCREEN_SCALE;
                [left.min(x), right.max(x)]
            },
        )
    }

    fn near(actual: f32, expected: f32, ms: f32) {
        assert!((actual - expected).abs() <= 1., "{ms} ms: {actual} vs {expected}");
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

    fn clearance(mark: &[Vertex], top: f32) -> f32 {
        let bottom = top + 99.;
        let corners = [[862., top], [1058., top], [1058., bottom], [862., bottom]];
        let mut nearest = f32::INFINITY;
        for tri in mark.chunks_exact(3) {
            let points: [Point; 3] = std::array::from_fn(|i| tri[i].xy.map(|v| v * SCREEN_SCALE));
            // First test the box's axes. Only triangles whose boxes overlap
            // also need the triangle's own axes to rule out contact.
            let xs = points.map(|p| p[0]);
            let ys = points.map(|p| p[1]);
            let dx = (862. - xs.into_iter().fold(f32::NEG_INFINITY, f32::max))
                .max(xs.into_iter().fold(f32::INFINITY, f32::min) - 1058.).max(0.);
            let dy = (top - ys.into_iter().fold(f32::NEG_INFINITY, f32::max))
                .max(ys.into_iter().fold(f32::INFINITY, f32::min) - bottom).max(0.);
            if dx.hypot(dy) >= nearest { continue; }
            let edges = [(points[0], points[1]), (points[1], points[2]), (points[2], points[0])];
            if dx == 0. && dy == 0. && !edges.iter().any(|&(a, b)| {
                let negative = corners.iter().all(|&p| area([a, b, p]) < 0.);
                let positive = corners.iter().all(|&p| area([a, b, p]) > 0.);
                (negative && points.iter().any(|&p| area([a, b, p]) > 0.))
                    || (positive && points.iter().any(|&p| area([a, b, p]) < 0.))
            }) {
                return 0.;
            }
            for [x, y] in points {
                let dx = x - x.clamp(862., 1058.);
                let dy = y - y.clamp(top, bottom);
                nearest = nearest.min(dx.hypot(dy));
            }
            for (a, b) in edges {
                let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
                let length_squared = dx * dx + dy * dy;
                if length_squared == 0. { continue; }
                for [x, y] in corners {
                    let [x, y] = [x - a[0], y - a[1]];
                    let t = ((x * dx + y * dy) / length_squared).clamp(0., 1.);
                    nearest = nearest.min((x - t * dx).hypot(y - t * dy));
                }
            }
        }
        nearest
    }

    #[test]
    fn held_scene_contains_only_the_centred_word() {
        let out = scene_at(95.);
        assert_eq!(out.len(), 6 * WORDMARK.count());
        assert!(out.iter().all(|v| v.color == [1.; 4]));
        let [left, right] = ends(&out, [1.; 4]);
        let top = out.iter().map(|v| v.xy[1] * SCREEN_SCALE).fold(f32::INFINITY, f32::min);
        let bottom = out.iter().map(|v| v.xy[1] * SCREEN_SCALE).fold(0., f32::max);
        let margin = WORD_SCALE * SCREEN_SCALE;
        near(left + margin, 862., 95.);
        near(right - margin, 1058., 95.);
        near(top + margin, 491., 95.);
        near(bottom - margin, 590., 95.);
    }

    #[test]
    fn word_and_runners_match_the_opening_table() {
        let samples = [
            (95., 491., 100., [-211., -95.], [-423., -307.]),
            (115., 492., 100., [-105., 11.], [-317., -201.]),
            (155., 501., 100., [87., 203.], [-122., -6.]),
            (195., 516., 100., [252., 368.], [55., 171.]),
            (255., 547., 100., [456., 572.], [284., 400.]),
            (325., 585., 100., [633., 749.], [499., 616.]),
            (395., 615., 100., [755., 871.], [659., 775.]),
            (455., 625., 100., [825., 941.], [753., 869.]),
            (465., 625., 100., [835., 951.], [765., 881.]),
            (515., 625., 100., [872., 989.], [809., 925.]),
            (755., 625., 100., [988., 1044.], [865., 981.]),
            (840., 625., 100., [1000., 1056.], [877., 993.]),
            (880., 628., 100., [1007., 1063.], [884., 1000.]),
            (950., 644., 89., [1037., 1094.], [915., 1031.]),
            (1000., 662., 71., [1083., 1139.], [960., 1076.]),
            (1050., 681., 50., [1156., 1212.], [1033., 1149.]),
            (1100., 698., 29., [1262., 1318.], [1139., 1255.]),
            (1150., 712., 11., [1406., 1462.], [1283., 1399.]),
            (1220., 721., 0., [1681., 1737.], [1558., 1674.]),
            (1295., 721., 0., [2085., 2141.], [1962., 2078.]),
            (1380., 721., 0., [2697., 2753.], [2574., 2690.]),
        ];
        for (ms, top, percent, pink, orange) in samples {
            let (y, alpha) = word(ms);
            near(y, top, ms);
            assert!((100. * alpha - percent).abs() <= 0.51, "{ms}: {alpha}");
            let mark = mark_at(ms);
            for (colour, expected) in [(PINK, pink), (ORANGE, orange)] {
                for (actual, expected) in ends(&mark, colour).into_iter().zip(expected) {
                    near(actual, expected, ms);
                }
            }
        }
        for (ms, gap) in [
            (115., 851.), (155., 659.), (195., 494.), (255., 292.), (325., 125.),
            (395., 52.), (455., 17.), (465., 15.), (515., 19.), (755., 20.), (840., 20.),
            (880., 23.), (950., 39.), (1000., 56.), (1050., 93.), (1100., 161.), (1150., 273.),
        ] {
            near(clearance(&mark_at(ms), word(ms).0), gap, ms);
        }
    }

    #[test]
    fn runners_keep_moving_and_visible_steps_stay_bounded() {
        for step in [8, 17, 20, 33] {
            for colour in [PINK, ORANGE] {
                let mut last = ends(&mark_at(95.), colour);
                for ms in (95 + step..=1380).step_by(step) {
                    let next = ends(&mark_at(ms as f32), colour);
                    assert!(next[0] > last[0] && next[1] > last[1], "{ms}: {last:?} to {next:?}");
                    if next[0] >= 1920. { break; }
                    last = next;
                }
            }
        }
        for ms in (95..1295).map(|ms| ms as f32) {
            let before = mark_at(ms);
            let after = mark_at(ms + 34.);
            for colour in [PINK, ORANGE] {
                let last = ends(&before, colour);
                let next = ends(&after, colour);
                if next[0] < 1920. {
                    assert!(next[0] - last[0] <= 199. && next[1] - last[1] <= 199., "{ms}");
                }
            }
            assert!(word(ms + 34.).0 - word(ms).0 <= 20., "{ms}");
        }
    }

    #[test]
    fn the_word_only_moves_down_and_clears_the_mark() {
        let mut previous = word(95.);
        for ms in (96..=1220).map(|ms| ms as f32) {
            let (top, alpha) = word(ms);
            assert!(top >= previous.0 && alpha <= previous.1);
            if (455.0..=840.0).contains(&ms) { assert_eq!(top, 625.); }
            if ms <= 880. { assert_eq!(alpha, 1.); }
            previous = (top, alpha);
            if alpha == 0. { continue; }

            let gap = clearance(&mark_at(ms), top);
            assert!(gap >= 14., "{ms}: {gap}");
        }
        assert_eq!(previous, (721., 0.));
    }

    #[test]
    fn runners_draw_level_as_the_pink_shortens_and_the_top_fades_in() {
        let [pl, pr] = ends(&mark_at(120.), PINK);
        let [ol, or] = ends(&mark_at(120.), ORANGE);
        assert!(((pr - pl) - (or - ol)).abs() < 0.96);
        let [_, pr] = ends(&mark_at(540.), PINK);
        let [_, or] = ends(&mark_at(540.), ORANGE);
        assert!(((pr - or) - 73. * SCALE * SCREEN_SCALE).abs() < 0.01);
        assert!(ends(&mark_at(755.), PINK)[0] > ends(&mark_at(540.), PINK)[0] + 69. * SCALE * SCREEN_SCALE);

        let white = |ms| mark_at(ms).iter().filter(|v| v.color[..3] == [1.; 3])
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
        for ms in (95..=1600_u16).step_by(7).rev() {
            out.clear();
            scene(ms as f32, EXIT, &mut out);
            assert_eq!(out.len() % 3, 0);
            assert!(out.iter().all(|v| v.xy.into_iter().all(f32::is_finite)
                && v.color.into_iter().all(|c| (0.0..=1.0).contains(&c))));
        }
        assert_eq!((out.as_ptr(), out.capacity()), (pointer, room));
        // Everything is on the screen while the pink is still closing.
        out.clear();
        scene(700., EXIT, &mut out);
        assert_eq!(out.len(), capacity());
    }
}
