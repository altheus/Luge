use super::GlyphProbe;
use std::fs;

fn words(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn face(table: &[u8], records: u16) -> Vec<u8> {
    let offset = 4 + 8 * u32::from(records);
    let mut font = words(&[1, 0, 1, 16, 0, 0]);
    font.extend(b"cmap");
    font.extend([0; 7]);
    font.push(28);
    font.extend((offset + table.len() as u32).to_be_bytes());
    font.extend(words(&[0, records]));
    for _ in 0..records {
        font.extend(words(&[3, 10]));
        font.extend(offset.to_be_bytes());
    }
    font.extend(table);
    font
}

fn groups(n: u32) -> Vec<u8> {
    let mut t = [12 << 16, 16 + n * 12, 0, n]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    for cp in 0..n {
        t.extend([cp, cp, 1].into_iter().flat_map(u32::to_be_bytes));
    }
    t
}

#[test]
fn notdef_is_absent() {
    for sub in [
        words(&[4, 32, 0, 4, 4, 1, 0, 1, 65535, 0, 1, 65535, 65535, 1, 0, 0]),
        words(&[4, 34, 0, 4, 4, 1, 0, 1, 65535, 0, 1, 65535, 5, 1, 4, 0, 0]),
        words(&[6, 12, 0, 1, 1, 0]),
        words(&[12, 0, 0, 28, 0, 0, 0, 1, 0, 1, 0, 2, 0, 0]),
        words(&[13, 0, 0, 28, 0, 0, 0, 1, 0, 1, 0, 2, 0, 0]),
    ] {
        let font = face(&sub, 1);
        assert_eq!(GlyphProbe::default().maps(&font, 1), Some(false));
        assert_eq!(GlyphProbe::default().maps(&font, 2), Some(sub[1] == 12));
    }
}

#[test]
fn large_and_repeated_tables_are_unknown() {
    for (n, records) in [(100_000, 1), (100_000, 100), (1_000_000, 100)] {
        assert_eq!(
            GlyphProbe::default().maps(&face(&groups(n), records), 0x301c),
            None
        );
    }
}

#[test]
fn title_budget_counts_each_distinct_table_once() {
    let font = face(&groups(2048), 16);
    let mut probe = GlyphProbe::default();
    for _ in 0..32 {
        assert_eq!(probe.maps(&font, 0x301c), Some(false));
    }
    assert_eq!(probe.maps(&font, 0x301c), None);
    let tiny = face(&groups(1), 1);
    let mut probe = GlyphProbe::default();
    for _ in 0..64 {
        assert_eq!(probe.maps(&tiny, 1), Some(false));
    }
    assert_eq!(probe.maps(&tiny, 1), None);
}

#[test]
fn a_later_map_can_supply_the_glyph_or_make_the_answer_unknown() {
    let mut font = face(&words(&[6, 12, 0, 1, 1, 0, 6, 12, 0, 1, 1, 2]), 2);
    font[44..48].copy_from_slice(&32u32.to_be_bytes());
    assert_eq!(GlyphProbe::default().maps(&font, 1), Some(true));
    font[61] = 2;
    assert_eq!(GlyphProbe::default().maps(&font, 1), None);
}

#[test]
fn incomplete_or_overlapping_maps_are_unknown() {
    let mut font = face(&words(&[6, 22, 0, 1, 6, 6, 12, 0, 1, 1, 0]), 2);
    for end in 0..font.len() {
        assert_eq!(GlyphProbe::default().maps(&font[..end], 1), None);
    }
    font[44..48].copy_from_slice(&30u32.to_be_bytes());
    assert_eq!(GlyphProbe::default().maps(&font, 1), None);
    for t in [
        words(&[6, 10, 0, 1, 2]),
        words(&[4, 8, 0, 8]),
        words(&[12, 0, 0, 16, 0, 0, 65535, 65535]),
        words(&[2, 4]),
    ] {
        assert_eq!(GlyphProbe::default().maps(&face(&t, 1), 1), None);
    }
}

#[test]
fn matches_full_decoder_on_shipped_faces() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for dir in ["../../../app", "../../pkg", "../../pkg/fonts/subs"] {
        let mut count = 0;
        for entry in fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if !matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("ttf" | "otf")
            ) {
                continue;
            }
            let bytes = fs::read(&path).unwrap();
            let cov = super::super::of_file(&path).unwrap();
            for cp in [
                0, 32, 65, 233, 0x5d0, 0x627, 0x915, 0xe01, 0x301c, 0x3042, 0x4e00, 0xac00, 0xff5e,
                0xffff, 0x10000, 0x1f600, 0x10ffff,
            ] {
                assert_eq!(
                    GlyphProbe::default().maps(&bytes, cp),
                    Some(cov.contains(cp)),
                    "{path:?} {cp:x}"
                );
            }
            count += 1;
        }
        assert!(count > 0);
    }
}
