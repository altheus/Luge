//! An inventory travels with every source snapshot, including sidecars. Its
//! renderers share the answers and work budget without acquiring the store lock.
use super::Font;
use plx_base::fontcov::GlyphProbe;
use std::sync::{Arc, Mutex, Weak};

#[derive(Clone, Default)]
pub struct FontInventory {
    faces: Arc<[Font]>,
    pub(in crate::player) probe: SharedProbe,
}

impl From<Vec<Font>> for FontInventory {
    fn from(fonts: Vec<Font>) -> Self {
        Self { faces: fonts.into(), probe: Default::default() }
    }
}

impl std::ops::Deref for FontInventory {
    type Target = Arc<[Font]>;
    fn deref(&self) -> &Self::Target { &self.faces }
}

impl std::fmt::Debug for FontInventory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.faces.fmt(f) }
}

impl PartialEq for FontInventory {
    fn eq(&self, other: &Self) -> bool { self.faces == other.faces }
}

pub(in crate::player) type SharedProbe = Arc<Mutex<Answers>>;

#[derive(Default)]
pub(in crate::player) struct Answers {
    budget: GlyphProbe,
    // Weak keeps the allocation identity reserved even if a reopen retires
    // this face. Never compare the contents of a potentially very large font.
    entries: Vec<(Weak<[u8]>, Option<bool>)>,
}

impl Answers {
    fn maps_wave(&mut self, face: &Arc<[u8]>) -> Option<bool> {
        let key = Arc::downgrade(face);
        if let Some((_, answer)) = self.entries.iter().find(|(held, _)| held.ptr_eq(&key)) {
            return *answer;
        }
        if self.entries.len() == 64 { return None; }
        let answer = self.budget.maps(face, 0x301c);
        self.entries.push((key, answer));
        answer
    }
}

pub(in crate::player) fn can_alias(probe: &SharedProbe, attached: &[Arc<[u8]>], chosen: &[Arc<[u8]>]) -> bool {
    if attached.len() > 64 { return false; }
    // The viewer's bundled choices never consume the attachment allowance.
    chosen.iter().all(|face| GlyphProbe::default().maps(face, 0x301c) == Some(false))
        && attached.iter().all(|face| {
            probe.lock().is_ok_and(|mut cache| cache.maps_wave(face) == Some(false))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(name: &str) -> Arc<[u8]> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pkg").join(name)).unwrap().into()
    }

    fn rebuild(faces: &[Arc<[u8]>], expected: bool) {
        let probe = SharedProbe::default();
        for n in 0..200 {
            let track = probe.clone();
            assert_eq!(can_alias(&track, &faces[..1], &[]), expected, "seek {n}");
            assert_eq!(can_alias(&track, faces, &[]), expected, "late admission {n}");
        }
        assert_eq!(probe.lock().unwrap().entries.len(), faces.len());
    }

    #[test]
    fn ten_fonts_and_late_admissions_survive_200_rebuilds() {
        let faces: Vec<_> = (0..10).map(|_| shipped("appfont.ttf")).collect();
        rebuild(&faces, true);
        let probe = SharedProbe::default();
        assert!(can_alias(&probe, &[], &faces));
        assert!(probe.lock().unwrap().entries.is_empty());
    }

    #[test]
    fn cjk_answer_survives_200_rebuilds() {
        rebuild(&[shipped("appfont-cjk.ttf")], false);
        if let Some(path) = std::env::var_os("PLX_TEST_DROID_FONT") {
            rebuild(&[std::fs::read(path).unwrap().into()], true);
        }
    }

    #[test]
    fn unknown_faces_are_cached_and_a_new_title_starts_fresh() {
        let probe = SharedProbe::default();
        let bad: Vec<Arc<[u8]>> = (0..100).map(|_| Arc::from(&b"bad"[..])).collect();
        for _ in 0..200 {
            for face in &bad {
                assert!(!can_alias(&probe, std::slice::from_ref(face), &[]));
            }
        }
        let cache = probe.lock().unwrap();
        assert_eq!(cache.entries.len(), 64);
        assert!(cache.entries.iter().all(|(_, v)| v.is_none()));
        drop(cache);
        let good = [shipped("appfont.ttf")];
        assert!(!can_alias(&probe, &good, &[]));
        assert!(can_alias(&SharedProbe::default(), &good, &[]));
    }

    #[test]
    fn two_renderers_agree_on_the_same_face() {
        let probe = SharedProbe::default();
        let faces = [shipped("appfont.ttf")];
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    for _ in 0..200 { assert!(can_alias(&probe, &faces, &[])); }
                });
            }
        });
        assert_eq!(probe.lock().unwrap().entries.len(), 1);
    }
}
