//! Luge's second-text menu and its read-only view of the current film.
//! A UI choice carries only local numbers and its owning order.
use super::{film, headers, key, Delivery, File, Film, Order, Subtitle, SubtitleSource};
use crate::{player::secondary, route::silo};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondaryChoices {
    pub binding: Option<secondary::Binding>,
    pub busy: bool,
    pub restoring: bool,
    pub order_id: String,
    pub primary: i64,
    pub selected: Option<i64>,
    pub adjustment: Option<secondary::Adjustment>,
    pub rows: Vec<SecondaryRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondaryRow {
    pub stream_id: i64,
    pub name: String,
    pub second: String,
    pub detail: String,
}

fn text_link(track: &Subtitle) -> bool {
    matches!(&track.source, SubtitleSource::Link { link } if !link.url.0.is_empty())
        && matches!(track.codec.as_str(), "subrip" | "webvtt")
}

// A fresh allocation per open, even when the host reuses every visible ID.
// Keys are places in the order. Values are (subtitle ordinal, absolute FFmpeg index).
pub(crate) type EmbeddedOrder = std::sync::Arc<BTreeMap<usize, (i32, i32)>>;

pub(super) fn embedded(order: &Order) -> EmbeddedOrder {
    let mut map = BTreeMap::new();
    if order.delivery != Delivery::File || order.id.is_empty() || order.media.url.0.is_empty() {
        return EmbeddedOrder::default();
    }
    let mut streams = BTreeSet::new();
    for spec in &order.embedded_primaries {
        let mut matches = order.subtitles.iter().enumerate().filter(|(_, s)| s.id == spec.id);
        let Some((i, track)) = matches.next() else { return EmbeddedOrder::default() };
        let SubtitleSource::File { ordinal } = &track.source else { return EmbeddedOrder::default() };
        let (Ok(slot), Ok(stream)) = (i32::try_from(*ordinal), i32::try_from(spec.stream_index))
            else { return EmbeddedOrder::default() };
        if spec.id.is_empty() || matches.next().is_some() || track.codec != "subrip"
            || order.secondary_candidates.contains(&spec.id) || !streams.insert(stream)
            || order.subtitles.iter().filter(|t| matches!(&t.source,
                SubtitleSource::File { ordinal: other } if other == ordinal)).count() != 1
            || map.insert(i, (slot, stream)).is_some()
        { return EmbeddedOrder::default() }
    }
    std::sync::Arc::new(map)
}

// Only an explicit, unambiguous subset may be used above. A bad subset
// never widens the linked fetch list or disqualifies a valid lower track.
pub(super) fn upper_places(order: &Order, embedded: &EmbeddedOrder) -> Vec<usize> {
    let ids = &order.embedded_secondaries;
    if ids.is_empty() || ids.len() > embedded.len() { return Vec::new() }
    let wanted: BTreeSet<_> = ids.iter().map(String::as_str).collect();
    if wanted.len() != ids.len() { return Vec::new() }
    let places: Vec<_> = embedded.keys().copied()
        .filter(|&i| wanted.contains(order.subtitles[i].id.as_str())).collect();
    if places.len() == ids.len() { places } else { Vec::new() }
}

pub(crate) fn embedded_order() -> Option<EmbeddedOrder> {
    let guard = film();
    let f = guard.as_ref()?;
    (!f.closed && !f.embedded.is_empty()).then(|| f.embedded.clone())
}

pub(crate) enum PrimaryKind {
    Linked,
    Embedded(EmbeddedOrder, i32, i32),
}

pub(crate) fn primary_kind(order: &str, primary: i64) -> Option<PrimaryKind> {
    let guard = film();
    let f = guard.as_ref()?;
    if f.closed || f.temporary_subtitle || f.id != order { return None }
    let i = silo::subtitle_place(primary)?;
    if f.paired.contains(&i) { return Some(PrimaryKind::Linked) }
    let &(ordinal, index) = f.embedded.get(&i)?;
    Some(PrimaryKind::Embedded(f.embedded.clone(), ordinal, index))
}

fn can_lead(f: &Film, i: usize) -> bool {
    f.embedded.contains_key(&i) || ((!f.upper.is_empty() || f.paired.len() >= 2) && f.paired.contains(&i))
}

/// The host checks file and session identity. Reject duplicates and
/// contradictory orders here too, before they can become a menu action.
pub(super) fn candidates(order: &Order) -> Vec<usize> {
    if order.delivery != Delivery::File || order.id.is_empty() || (order.secondary_candidates.len() < 2 && order.embedded_primaries.is_empty()) {
        return Vec::new();
    }
    let wanted: BTreeSet<_> = order.secondary_candidates.iter().map(String::as_str).collect();
    if wanted.len() != order.secondary_candidates.len() || wanted.contains("") { return Vec::new() }
    let mut ids = BTreeSet::new();
    let mut links = BTreeSet::new();
    let mut places = Vec::new();
    for (i, track) in order.subtitles.iter().enumerate() {
        if !wanted.contains(track.id.as_str()) { continue }
        let SubtitleSource::Link { link } = &track.source else { return Vec::new() };
        if !text_link(track) || !ids.insert(&track.id) || !links.insert(&link.url.0) { return Vec::new() }
        places.push(i);
    }
    if places.len() == wanted.len() { places } else { Vec::new() }
}

fn label(track: &Subtitle, place: usize) -> String {
    [&track.name, &track.language, &track.title].into_iter().find(|s| !s.trim().is_empty())
        .cloned().unwrap_or_else(|| format!("Track {}", place + 1))
}

fn choices(current: &Film, primary: i64) -> Option<SecondaryChoices> {
    let used = silo::subtitle_place(primary)?;
    if current.closed || current.temporary_subtitle || !can_lead(current, used) { return None }
    let mut rows = Vec::new();
    let mut counts = BTreeMap::new();
    for &i in current.paired.iter().chain(&current.upper) {
        let t = current.about.subtitles.get(i)?;
        let name = label(t, i);
        *counts.entry((name.clone(), &t.second, &t.detail)).or_insert(0_usize) += 1;
        if i != used { rows.push((i, name, t)); }
    }
    // The inventory place is shared by links and file tracks.
    rows.sort_unstable_by_key(|&(i, _, _)| i);
    let rows = rows.into_iter().map(|(i, name, t)| {
        let second = if counts[&(name.clone(), &t.second, &t.detail)] > 1 {
            let number = plx_os::i18n::msg::widgets_tracks_track_ordinal(i as i64 + 1);
            if t.second.is_empty() { number.to_string() } else { format!("{number} · {}", t.second) }
        } else { t.second.clone() };
        SecondaryRow { stream_id: silo::subtitle_id(i), name, second, detail: t.detail.clone() }
    }).collect();
    Some(SecondaryChoices { binding: None, busy: false, restoring: false, order_id: current.id.clone(), primary, selected: None, adjustment: None, rows })
}

/// Skip-back can put a temporary text track on screen while the viewer's
/// actual choice is Off. Never offer or commit a pair on that track.
pub fn temporary_subtitle(order_id: &str, active: bool) {
    if let Some(f) = film().as_mut().filter(|f| f.id == order_id && !f.closed) {
        f.temporary_subtitle = active;
    }
}

/// A snapshot for the open player. Never hold the film lock across a
/// renderer call, a fetch or publication of a new selection.
pub fn secondary_choices(ps: &crate::route::PlaybackSession, primary: i64) -> Option<SecondaryChoices> {
    poll_secondary(ps, primary, None)
}

/// Only an already open picker can survive a contended read. Keep its
/// proven binding, never replace it with a partially known generation.
pub fn poll_secondary(ps: &crate::route::PlaybackSession, primary: i64,
                      open: Option<&SecondaryChoices>) -> Option<SecondaryChoices> {
    let (mut result, embedded) = {
        let guard = film();
        let current = guard.as_ref()?;
        (choices(current, primary)?, current.embedded.clone())
    };
    let (mut binding, mut busy) = secondary::offer(ps, &result.order_id, primary)?;
    result.rows.retain(|row| {
        let Some(place) = silo::subtitle_place(row.stream_id) else { return false };
        let Some(&(ordinal, index)) = embedded.get(&place) else { return true };
        let Some((stamp, snapshot)) = secondary::upper_probe(ps, embedded.clone(), ordinal, index)
            else { return false };
        if binding.as_ref().is_some_and(|b| !b.matches(&stamp)) { return false }
        if snapshot.is_none() {
            // A contended upper cannot add a row, even to an existing picker.
            if !open.is_some_and(|old| old.rows.contains(row)) { return false }
            busy = true;
        }
        if binding.is_none() { binding = Some(stamp); }
        true
    });
    if result.rows.is_empty() { return None }
    if busy {
        let old = open?;
        if old.order_id != result.order_id || old.primary != primary || old.rows != result.rows
            || !old.binding.as_ref()?.matches(binding.as_ref()?)
        { return None }
        result.binding = old.binding.clone();
    } else {
        result.binding = binding;
    }
    result.busy = busy;
    result.restoring = secondary::restoring();
    result.selected = secondary::selected(&result.order_id, primary);
    if let Some(selected) = result.selected.filter(|_| !result.restoring) {
        // An existing screen may show its last confirmed values while
        // disabled. A new menu cannot gain an offer from a busy probe.
        result.adjustment = if busy {
            open.and_then(|s| s.adjustment)
        } else {
            secondary::adjustment(ps, &result.order_id, primary)
        }.filter(|value| value.stream == selected);
    }
    Some(result)
}

fn pair_index(current: &Film, order_id: &str, primary: i64, other: i64) -> Option<usize> {
    let i = silo::subtitle_place(other)?;
    if current.closed || current.temporary_subtitle || current.id != order_id || primary == other
        || !can_lead(current, silo::subtitle_place(primary)?) || !(current.paired.contains(&i) || current.upper.contains(&i))
    { return None }
    Some(i)
}

pub(crate) fn upper_kind(order: &str, primary: i64, other: i64) -> Option<PrimaryKind> {
    let guard = film();
    let f = guard.as_ref()?;
    let i = pair_index(f, order, primary, other)?;
    if f.paired.contains(&i) { return Some(PrimaryKind::Linked) }
    let &(ordinal, index) = f.embedded.get(&i)?;
    Some(PrimaryKind::Embedded(f.embedded.clone(), ordinal, index))
}

// A settings read cannot build menu choices again. Check the same
// membership without making a label, link or renderer request.
pub(crate) fn owns_secondary(order: &str, primary: i64, other: i64) -> bool {
    film().as_ref().is_some_and(|f| pair_index(f, order, primary, other).is_some())
}

fn allowed(current: &Film, order_id: &str, primary: i64, other: i64) -> Option<(String, String)> {
    let i = pair_index(current, order_id, primary, other)?;
    Some((key(order_id, File::Subtitle(i)), current.about.subtitles.get(i)?.codec.clone()))
}

/// The caller checks that the primary is still the viewer's live stream.
/// A stale menu must not even clear a newer film's selection.
pub fn choose_secondary(ps: &crate::route::PlaybackSession, order_id: &str, primary: i64, other: Option<i64>) -> bool {
    request_secondary(ps, order_id, primary, other, false)
}

fn request_secondary(ps: &crate::route::PlaybackSession, order_id: &str, primary: i64,
                     other: Option<i64>, ordered: bool) -> bool {
    let request = {
        let guard = film();
        let Some(f) = guard.as_ref().filter(|f| !f.closed && f.id == order_id) else { return false };
        match other {
            Some(id) => {
                let Some((key, codec)) = allowed(f, order_id, primary, id) else { return false };
                Some((id, key, codec))
            }
            None => None,
        }
    };
    if let Some((id, key, codec)) = request {
        return secondary::select(ps, order_id, primary, id, &key, &codec, ordered);
    } else {
        secondary::clear();
    }
    true
}

/// Apply a complete pair on a replacement or a tracks command. Never
/// attach a secondary to a primary the engine rejected or substituted.
pub fn ordered_secondary(ps: &crate::route::PlaybackSession, order: &Order, primary: i64, first: Option<&str>, other: Option<&str>) -> bool {
    if other.is_none() {
        return choose_secondary(ps, &order.id, primary, None)
    }
    let Some(index) = order.subtitles.iter().position(|t| Some(t.id.as_str()) == other) else { return false };
    if first.is_none() || silo::subtitle_name(order, primary).as_deref() != first { return false }
    {
        let guard = film();
        let Some(f) = guard.as_ref().filter(|f| f.id == order.id && !f.closed) else { return false };
        let Some(lower) = silo::subtitle_place(primary) else { return false };
        for place in [lower, index] {
            let Some(live) = f.about.subtitles.get(place) else { return false };
            let Some(requested) = order.subtitles.get(place) else { return false };
            if live.id != requested.id || live.codec != requested.codec { return false }
            if let Some(&(ordinal, stream)) = f.embedded.get(&place) {
                if !matches!(&requested.source, SubtitleSource::File { ordinal: o } if i32::try_from(*o) == Ok(ordinal))
                    || !order.embedded_primaries.iter().any(|e| e.id == live.id && i32::try_from(e.stream_index) == Ok(stream))
                    || (place == index && !order.embedded_secondaries.contains(&live.id))
                { return false }
            } else if !text_link(requested) || !order.secondary_candidates.contains(&live.id) {
                return false;
            }
        }
    }
    request_secondary(ps, &order.id, primary, Some(silo::subtitle_id(index)), true)
}

/// The optional track must never trigger renewal of the viewer's film.
/// One bounded read is enough. An unavailable link leaves the primary alone.
pub(crate) fn read_secondary(order_id: &str, file_key: &str, cancelled: &AtomicBool) -> Option<Vec<u8>> {
    let link = {
        let current = film();
        if cancelled.load(std::sync::atomic::Ordering::Acquire) { return None }
        let f = current.as_ref().filter(|f| f.id == order_id && !f.closed)?;
        if !f.paired.iter().any(|&i| key(order_id, File::Subtitle(i)) == file_key) { return None }
        f.files.iter().find(|(k, _)| k == file_key)?.1.clone()
    };
    plx_net::range_io::parallel::fetch_selected(
        &link.url.0, headers(&link), plx_plex::plex::SIDECAR_MAX_BYTES, cancelled,
    ).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spool;
    use spool_handoff::{Link, Secret};

    fn test_order() -> Order {
        let mut order = spool::announced("film".into(), Default::default(), vec![]);
        for i in 0..3 {
            let id = format!("s{i}");
            let link = Link { url: Secret(format!("local-{i}")), ..Link::default() };
            order.subtitles.push(Subtitle {
                id: id.clone(), source: SubtitleSource::Link { link }, codec: "webvtt".into(),
                language: "fr".into(), name: "French".into(), title: String::new(),
                second: "Festival".into(), detail: "Text".into(),
                forced: false, default: false, hearing_impaired: false,
            });
            order.secondary_candidates.push(id);
        }
        order
    }

    #[test]
    fn embedded_upper_requires_a_unique_explicit_subset_and_never_a_link() {
        let mut order = test_order();
        order.media.url = Secret("fixture".into());
        order.secondary_candidates = vec!["s2".into()];
        for i in 0..2 {
            order.subtitles[i].source = SubtitleSource::File { ordinal: i as _ };
            order.subtitles[i].codec = "subrip".into();
            order.embedded_primaries.push(spool_handoff::EmbeddedPrimary {
                id: format!("s{i}"), stream_index: (4 + i) as u32,
            });
        }
        let places = |o: &Order| upper_places(o, &embedded(o));
        assert!(places(&order).is_empty());
        for ids in [vec!["s1", "s1"], vec!["s1", "missing"], vec!["s2"], vec![""]] {
            order.embedded_secondaries = ids.into_iter().map(str::to_owned).collect();
            assert!(places(&order).is_empty());
            assert_eq!(candidates(&order), [2]);
        }
        order.embedded_secondaries = vec!["s1".into()];
        assert_eq!(places(&order), [1]);
        let mut bad = order.clone();
        bad.embedded_primaries[1].stream_index = 4;
        assert!(places(&bad).is_empty());
        let mut bad = order.clone();
        bad.subtitles[1].codec = "ass".into();
        assert!(places(&bad).is_empty());
        order.delivery = Delivery::Hls;
        assert!(places(&order).is_empty());
    }

    #[test]
    fn mixed_pair_is_directional_and_bound_to_the_open_film() {
        let _serial = plx_base::testlock::serial();
        let mut order = test_order();
        order.media.url = Secret("fixture".into());
        order.subtitles.truncate(2);
        order.subtitles[0].source = SubtitleSource::File { ordinal: 1 };
        order.subtitles[0].codec = "subrip".into();
        order.secondary_candidates = vec!["s1".into()];
        order.embedded_primaries.push(spool_handoff::EmbeddedPrimary { id: "s0".into(), stream_index: 5 });
        let (first, other) = (silo::subtitle_id(0), silo::subtitle_id(1));
        spool::open(&order);
        let owner = embedded_order().unwrap();
        assert_eq!(owner.get(&0), Some(&(1, 5)));
        {
            let f = film();
            let f = f.as_ref().unwrap();
            assert_eq!(choices(f, first).unwrap().rows[0].stream_id, other);
            assert!(choices(f, other).is_none());
            assert!(allowed(f, "film", first, other).is_some());
            assert!(allowed(f, "film", other, first).is_none());
            assert!(allowed(f, "old", first, other).is_none());
        }
        temporary_subtitle("film", true);
        assert!(primary_kind("film", first).is_none());
        spool::open(&order);
        assert!(!std::sync::Arc::ptr_eq(&owner, &embedded_order().unwrap()));
        assert!(spool::Retirement::default().stop(|| true));
        assert!(embedded_order().is_none());
        film().take();
        for codec in ["ass", "hdmv_pgs_subtitle", "webvtt"] {
            let mut bad = order.clone();
            bad.subtitles[0].codec = codec.into();
            assert!(embedded(&bad).is_empty());
        }
        let mut bad = order.clone();
        bad.subtitles[1].source = SubtitleSource::File { ordinal: 1 };
        assert!(embedded(&bad).is_empty());
        let mut bad = order.clone();
        bad.embedded_primaries.push(order.embedded_primaries[0].clone());
        assert!(embedded(&bad).is_empty());
        order.delivery = Delivery::Hls;
        assert!(embedded(&order).is_empty() && candidates(&order).is_empty());
    }

    #[test]
    fn only_a_consistent_file_order_can_offer_a_secondary() {
        let order = test_order();
        assert_eq!(candidates(&order), [0, 1, 2]);
        let mut broken = order.clone();
        broken.delivery = Delivery::Hls;
        assert!(candidates(&broken).is_empty());
        for ids in [vec![], vec!["s1"], vec!["s0","s0"], vec!["s0","absent"]] {
            let mut broken = order.clone();
            broken.secondary_candidates = ids.into_iter().map(str::to_owned).collect();
            assert!(candidates(&broken).is_empty());
        }
        for source in [SubtitleSource::File { ordinal: 1 }, order.subtitles[0].source.clone(),
                       SubtitleSource::Link { link: Link::default() }] {
            let mut broken = order.clone();
            broken.subtitles[1].source = source;
            assert!(candidates(&broken).is_empty());
        }
        let mut broken = order;
        broken.subtitles[1].codec = "ass".into();
        assert!(candidates(&broken).is_empty());
    }

    #[test]
    fn duplicate_labels_remain_distinct_and_a_stale_choice_never_reaches_a_new_film() {
        let _serial = plx_base::testlock::serial();
        let _on = spool::OnForTest::new();
        let ps = &crate::route::PlaybackSession::default();
        let mut order = test_order();
        spool::open(&order);
        let primary = silo::subtitle_id(0);
        let other = silo::subtitle_id(1);
        assert!(secondary_choices(ps, 0).is_none());
        // The menu cannot be shown until a matching primary is loading or ready.
        assert!(secondary_choices(ps, primary).is_none());
        let shown = choices(film().as_ref().unwrap(), primary).unwrap();
        assert_eq!(shown.rows.iter().map(|r| r.stream_id).collect::<Vec<_>>(), [other, silo::subtitle_id(2)]);
        for (row, n) in shown.rows.iter().zip([2, 3]) {
            let number = plx_os::i18n::msg::widgets_tracks_track_ordinal(n);
            assert_eq!(row.second, format!("{number} · Festival"));
            assert_eq!(row.detail, "Text");
        }
        assert!(!format!("{shown:?}").contains("local-"));
        assert!(!choose_secondary(ps, &order.id, primary, Some(primary)));
        assert!(!choose_secondary(ps, &order.id, primary, Some(silo::subtitle_id(4))));
        assert!(!ordered_secondary(ps, &order, primary, Some("s2"), Some("s1")));
        assert!(choose_secondary(ps, &order.id, primary, None));
        order.id = "new".into();
        spool::open(&order);
        assert!(!choose_secondary(ps, &shown.order_id, primary, Some(other)));
        assert!(!choose_secondary(ps, &shown.order_id, primary, None));
        let cancel = AtomicBool::new(false);
        assert!(read_secondary(&shown.order_id, &key("film", File::Subtitle(1)), &cancel).is_none());
        assert!(read_secondary("new", &key("new", File::Poster), &cancel).is_none());
        assert!(spool::Retirement::default().stop(|| true));
        assert!(secondary_choices(ps, primary).is_none());
        assert!(!choose_secondary(ps, "new", primary, Some(other)));
        film().take();
    }

    #[test]
    fn temporary_skip_back_subtitles_cannot_offer_or_accept_a_second_track() {
        let _serial = plx_base::testlock::serial();
        let _on = spool::OnForTest::new();
        let order = test_order();
        spool::open(&order);
        let (primary, second) = (silo::subtitle_id(0), silo::subtitle_id(1));
        let eligible = || {
            let f = film();
            let now = f.as_ref().unwrap();
            let menu = choices(now, primary).is_some();
            assert_eq!(allowed(now, &order.id, primary, second).is_some(), menu);
            menu
        };
        assert!(eligible());
        temporary_subtitle(&order.id, true);
        assert!(!eligible());
        temporary_subtitle("previous", false);
        assert!(!eligible());
        temporary_subtitle(&order.id, false);
        assert!(eligible());
        assert!(spool::Retirement::default().stop(|| true));
        film().take();
    }
}
