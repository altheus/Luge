//! **A picture's colours before the picture**: its ThumbHash, decoded as the web app does it (`core/artwork.ts`,
//! `thumbHashToRGBA`) into a few pixels, which the GPU stretches into the same soft blur.
use std::f64::consts::PI;

use plx_ui::{Crop, Painter, Rect};

/// The longer side, as in the web app: a ThumbHash holds a few low frequencies, and more pixels show no more of it.
const SIDE: f64 = 16.0;

/// Width, height and RGBA.
type Pixels = (usize, usize, Vec<u8>);

/// The wash of one hash, on the GPU while this lives.
pub struct Wash {
    of: String,
    tex: u32,
    size: (f32, f32),
}

impl Drop for Wash {
    fn drop(&mut self) {
        plx_gfx::gfx::delete_tex(self.tex);
    }
}

/// Draws `hash` over the whole screen at `light` of itself. `held` keeps it from frame to frame; a hash that can't be
/// read is held too, with nothing to draw, so it is tried once.
pub fn draw(held: &mut Option<Wash>, p: Painter, hash: &str, light: f32) {
    if held.as_ref().is_none_or(|wash| wash.of != hash) {
        *held = Some(match decode(hash) {
            Some((w, h, px)) => Wash { of: hash.to_owned(), tex: plx_gfx::gfx::upload_rgba(0, w as i32, h as i32, px.as_ptr()), size: (w as f32, h as f32) },
            None => Wash { of: hash.to_owned(), tex: 0, size: (0.0, 0.0) },
        });
    }
    if let Some(Wash { tex, size: (w, h), .. }) = held.as_ref().filter(|wash| wash.tex != 0) {
        p.tex_uv(*tex, Rect::FULL.cover_uv(*w, *h, Crop::Centre), Rect::FULL, 0.0, [light, light, light, 1.0]);
    }
}

/// Base64, with or without its padding. The store's own decoder is part of the key service, which this app doesn't link.
fn bytes(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut held, mut bits) = (Vec::new(), 0u32, 0);
    for b in text.trim().trim_end_matches('=').bytes() {
        let six = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = (held << 6 | u32::from(six)) & 0xffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    Some(out)
}

/// The terms of one channel: how many across and down, and their weights.
struct Channel {
    across: usize,
    down: usize,
    weights: Vec<f64>,
}

/// Which terms a channel of this size has, in the order they are written.
fn terms(across: usize, down: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..down).flat_map(move |cy| (usize::from(cy == 0)..).take_while(move |cx| cx * down < across * (down - cy)).map(move |cx| (cx, cy)))
}

impl Channel {
    /// The next terms of the one stream of half bytes all channels share. `None` where the hash ends too soon.
    fn read(nibbles: &mut impl Iterator<Item = u8>, across: usize, down: usize, scale: f64) -> Option<Channel> {
        let weights = terms(across, down).map(|_| nibbles.next().map(|n| (f64::from(n) / 7.5 - 1.0) * scale)).collect::<Option<_>>()?;
        Some(Channel { across, down, weights })
    }

    fn at(&self, u: f64, v: f64) -> f64 {
        let cos = |turns: f64| f64::from(plx_machine::motion::sin_cos((PI * turns) as f32).1);
        terms(self.across, self.down).zip(&self.weights).map(|((cx, cy), weight)| weight * cos(u * cx as f64) * cos(v * cy as f64) * 2.0).sum()
    }
}

fn decode(hash: &str) -> Option<Pixels> {
    let hash = bytes(hash)?;
    let [a, b, c, d, e, rest @ ..] = hash.as_slice() else { return None };
    let part = |v: u32, from: u32, bits: u32| f64::from(v >> from & ((1 << bits) - 1));
    let (first, second) = (u32::from_le_bytes([*a, *b, *c, 0]), u32::from_le_bytes([*d, *e, 0, 0]));
    let (clear, wide, count) = (first >> 23 != 0, second >> 15 != 0, (second & 7) as usize);
    let long = if clear { 5 } else { 7 };
    let (across, down) = if wide { (long, count.max(3)) } else { (count.max(3), long) };
    let (alpha, rest) = if clear {
        let (alpha, rest) = rest.split_first()?;
        (Some((f64::from(alpha & 15) / 15.0, f64::from(alpha >> 4) / 15.0)), rest)
    } else {
        (None, rest)
    };
    let mut nibbles = rest.iter().flat_map(|b| [b & 15, b >> 4]);
    let light = Channel::read(&mut nibbles, across, down, part(first, 18, 5) / 31.0)?;
    let yellow = Channel::read(&mut nibbles, 3, 3, part(second, 3, 6) / 63.0 * 1.25)?;
    let red = Channel::read(&mut nibbles, 3, 3, part(second, 9, 6) / 63.0 * 1.25)?;
    let alpha = match alpha {
        Some((mean, scale)) => Some((mean, Channel::read(&mut nibbles, 5, 5, scale)?)),
        None => None,
    };
    let ratio = across as f64 / down as f64;
    let side = |v: f64| v.round().max(1.0) as usize;
    let (w, h) = if ratio > 1.0 { (side(SIDE), side(SIDE / ratio)) } else { (side(SIDE * ratio), side(SIDE)) };
    let mut px = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64);
            let l = part(first, 0, 6) / 63.0 + light.at(u, v);
            let p = part(first, 6, 6) / 31.5 - 1.0 + yellow.at(u, v);
            let q = part(first, 12, 6) / 31.5 - 1.0 + red.at(u, v);
            let b = l - 2.0 / 3.0 * p;
            let r = (3.0 * l - b + q) / 2.0;
            let a = alpha.as_ref().map_or(1.0, |(mean, channel)| mean + channel.at(u, v));
            px.extend([r, r - q, b, a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    }
    Some((w, h, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answers are the web app's own (`thumbHashToRGBA(…, 16)`): the first pixel, the end of the first row, the
    /// middle one, the last, and all bytes added up.
    #[test]
    fn it_is_the_web_apps_picture() {
        let cases = [
            ("1QcSHQRnh493V4dIh4eXh1h4kJUI", (11, 16), [[66, 79, 114, 255], [85, 109, 138, 255], [76, 55, 47, 255], [0, 6, 41, 255]], 89_967),
            ("1QcSHYRnh493V4dIh4eXh1h4kJUI", (16, 11), [[58, 71, 105, 255], [47, 71, 100, 255], [80, 49, 29, 255], [0, 14, 49, 255]], 90_065),
            ("1QeSHYRnh493V4dIh4eXh1h4kJUIZ4ePd1eHSIeHl4dYeJCVCGeHj3dXh0iHh5eHWHiQlQg=", (16, 16),
                [[92, 92, 94, 0], [20, 25, 33, 255], [148, 140, 147, 0], [50, 40, 39, 255]], 97_472),
        ];
        for (hash, size, want, sum) in cases {
            let (w, h, px) = decode(hash).unwrap();
            assert_eq!((w, h), size, "{hash}");
            let at = |i: usize| <[u8; 4]>::try_from(&px[i * 4..i * 4 + 4]).unwrap();
            assert_eq!([at(0), at(w - 1), at(w * h / 2), at(w * h - 1)], want, "{hash}");
            assert_eq!(px.iter().map(|b| u32::from(*b)).sum::<u32>(), sum, "{hash}");
        }
        assert_eq!(decode("1QeSHYRnh493V4dIh4eXh1h4kJUIZ4ePd1eHSIeHl4dYeJCVCGeHj3dXh0iHh5eHWHiQlQg"), decode(cases[2].0), "without its padding");
    }

    #[test]
    fn what_is_no_hash_draws_nothing() {
        for hash in ["", "AAAA", "1QcSHQRnh493V4dI", "not a hash"] {
            assert_eq!(decode(hash), None, "{hash}");
        }
    }
}
