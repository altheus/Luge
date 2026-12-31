//! Single-codepoint checks for borrowed subtitle fonts. Unlike the trusted file
//! decoder, never copy a cmap, expand ranges or allocate per record.
use super::{be16, be32, is_unicode};

const RECORDS: usize = 16;

/// One budget per title, including fonts arriving after playback starts.
pub struct GlyphProbe {
    faces: usize,
    ranges: usize,
}

impl Default for GlyphProbe {
    fn default() -> Self {
        Self {
            faces: 64,
            ranges: 65_536,
        }
    }
}

impl GlyphProbe {
    /// None means the original text must be preserved. Only a complete scan of
    /// supported Unicode maps can establish that a glyph is absent.
    pub fn maps(&mut self, font: &[u8], cp: u32) -> Option<bool> {
        self.faces = self.faces.checked_sub(1)?;
        if !matches!(font.get(..4)?, b"\0\x01\0\0" | b"OTTO" | b"true") {
            return None;
        }
        let count = be16(font, 4)? as usize;
        if count > 128 {
            return None;
        }
        let mut cmap = None;
        for entry in font.get(12..12 + count * 16)?.chunks_exact(16) {
            if &entry[..4] == b"cmap" {
                let off = be32(entry, 8)? as usize;
                if cmap.is_some() || off < 12 + count * 16 {
                    return None;
                }
                cmap = Some(font.get(off..)?.get(..be32(entry, 12)? as usize)?);
            }
        }
        let t = cmap?;
        let n = be16(t, 2)? as usize;
        if be16(t, 0)? != 0 || n > RECORDS {
            return None;
        }
        let mut seen = [(0, 0); RECORDS];
        let mut used = 0;
        let mut mapped = None;
        for rec in t.get(4..4 + 8 * n)?.chunks_exact(8) {
            let (platform, encoding) = (be16(rec, 0)?, be16(rec, 2)?);
            if !is_unicode(platform, encoding) {
                continue;
            }
            let start = be32(rec, 4)? as usize;
            if start < 4 + 8 * n {
                return None;
            }
            if seen[..used].iter().any(|&(a, _)| a == start) {
                continue;
            }
            let sub = t.get(start..)?;
            let format = be16(sub, 0)?;
            let len = match format {
                4 | 6 => be16(sub, 2)?,
                12 | 13 if be16(sub, 2)? == 0 => be32(sub, 4)?,
                // Variation selectors never supply a standalone codepoint.
                14 if (platform, encoding) == (0, 5) => be32(sub, 2)?,
                _ => return None,
            } as usize;
            let sub = sub.get(..len)?;
            let end = start + len;
            if seen[..used].iter().any(|&(a, b)| start < b && a < end) {
                return None;
            }
            seen[used] = (start, end);
            used += 1;
            if format == 14 {
                if be32(sub, 6)? as usize > (len - 10) / 11 {
                    return None;
                }
                continue;
            }
            let hit = match format {
                4 => self.bmp(sub, cp)?,
                6 => {
                    let first = be16(sub, 6)?;
                    let count = be16(sub, 8)?;
                    if first + count > 65536 || len != 10 + 2 * count as usize {
                        return None;
                    }
                    (first..first + count).contains(&cp)
                        && be16(sub, 10 + 2 * (cp - first) as usize)? != 0
                }
                _ => self.groups(sub, cp, format == 12)?,
            };
            mapped = Some(mapped.unwrap_or(false) || hit);
        }
        mapped
    }

    fn groups(&mut self, t: &[u8], cp: u32, sequential: bool) -> Option<bool> {
        let n = be32(t, 12)? as usize;
        self.ranges = self.ranges.checked_sub(n)?;
        if t.len() != 16 + 12 * n {
            return None;
        }
        let mut next = 0;
        let mut hit = false;
        for g in t[16..].chunks_exact(12) {
            let (lo, hi, gid) = (be32(g, 0)?, be32(g, 4)?, be32(g, 8)?);
            if lo < next
                || lo > hi
                || hi > 0x10ffff
                || gid > 65535
                || (sequential && hi - lo > 65535 - gid)
            {
                return None;
            }
            next = hi + 1;
            if (lo..=hi).contains(&cp) {
                hit = gid != 0 || (sequential && cp > lo);
            }
        }
        Some(hit)
    }

    fn bmp(&mut self, t: &[u8], cp: u32) -> Option<bool> {
        let width = be16(t, 6)? as usize;
        if t.len() % 2 != 0 || width == 0 || width % 2 != 0 || be16(t, 14 + width)? != 0 {
            return None;
        }
        self.ranges = self.ranges.checked_sub(width / 2)?;
        let mut next = 0;
        let mut hit = false;
        for i in (0..width).step_by(2) {
            let lo = be16(t, 16 + width + i)?;
            let hi = be16(t, 14 + i)?;
            if lo < next || lo > hi {
                return None;
            }
            next = hi + 1;
            let delta = be16(t, 16 + 2 * width + i)?;
            let slot = 16 + 3 * width + i;
            let offset = be16(t, slot)? as usize;
            let at = slot + offset;
            if offset != 0 {
                if offset % 2 != 0 || at < 16 + 4 * width {
                    return None;
                }
                be16(t, at + 2 * (hi - lo) as usize)?;
            }
            if (lo..=hi).contains(&cp) && cp != 65535 {
                let glyph = if offset == 0 {
                    cp
                } else {
                    be16(t, at + 2 * (cp - lo) as usize)?
                };
                hit = (offset == 0 || glyph != 0) && (glyph + delta) & 65535 != 0;
            }
        }
        (next == 65536).then_some(hit)
    }
}

#[cfg(test)]
mod tests;
