//! **The start in Spool's look**: the web app's own start screen (`components/player/StartArtwork.tsx`) again, so
//! that the change of app can't be seen: the title's picture, dim, its logo or name, a word, and how far the start
//! is. It covers the video's hole until the first picture, fades once, and then draws nothing. Change both together.
use std::sync::Arc;

use plx_data::metadata::MetadataView;
use plx_machine::machine::Measure;
use plx_media::spool::{About, Loading};
use plx_ui::label::HAlign;
use plx_ui::text_view::TextView;
use plx_ui::theme::spool;
use plx_ui::widgets::resolve_tex_wh_on;
use plx_ui::{Crop, Painter, Rect};

use super::web_wash::{self, Wash};
use super::web_look::{at, names, text, text_top, tracked_w, Said, TITLE_TRACKING};

/// The fade into the film.
const FADE_MS: u32 = 400;
/// A picture or a logo that comes late, and a new word.
const COME_MS: u32 = 240;
const WORD_MS: u32 = 2_500;
/// The bar goes to where the start is in about this long.
const BAR_MS: f32 = 300.0;

/// How far a start is, on the scale both players share (the web app's `core/startProgress.ts`). The web app's own
/// steps end where [`Loading::Order`] begins.
fn done(now: Loading) -> f32 {
    match now {
        Loading::Order => 0.25,
        Loading::Opening => 0.4,
        Loading::Filling(part) => 0.55 + 0.45 * f32::from(part.min(1000)) / 1000.0,
    }
}

/// The picture is this much of itself: black at 0.7 over it.
const DIM: f32 = 0.3;
const LOGO: (f32, f32) = (640.0, 220.0);
const LOGO_ALPHA: f32 = 0.72;
const NAME_W: f32 = 1440.0;
const NAME_LINE: f32 = 64.0;
const EPISODE: (f32, f32) = (28.0, 36.0);
const WORD: (f32, f32) = (760.0, 36.0);
const BAR: Rect = Rect { x: 780.0, y: 820.0, w: 360.0, h: 4.0 };

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    /// Nothing drawn: the film plays, or nothing starts.
    #[default]
    Away,
    Covering,
    Fading { since: u32 },
}

/// A failed decoder has released its plane. Never read it back or reuse the
/// previous page's still. Only this order's artwork can cover the gap.
pub fn recovery_backdrop(p: Painter, sid: u16, order: &str) {
    let ground = spool::CARD_GROUND;
    p.rect(Rect::FULL, 0.0, ground, ground, 0.0);
    let Some(film) = plx_media::spool::about().filter(|f| f.id == order && !f.backdrop.is_empty()) else { return };
    let (tex, w, h) = resolve_tex_wh_on(sid, &film.backdrop, 1920, 1080, 0);
    if tex != 0 {
        p.tex_uv(tex, Rect::FULL.cover_uv(w, h, Crop::Centre), Rect::FULL, 0.0, [DIM, DIM, DIM, 1.0]);
    }
}

/// The start screen's state, stepped once a frame by the player's page.
#[derive(Default)]
pub struct Start {
    phase: Phase,
    /// When this screen came.
    came: u32,
    /// The film before this one: its name and picture are not this start's.
    before: Option<Arc<About>>,
    /// This start's film, and when its words began.
    film: Option<(Arc<About>, u32)>,
    /// What is done, and how much of that the bar shows. Neither goes back within one start.
    done: f32,
    bar: f32,
    /// When the picture and the logo were first there to draw. Written by the draw, which alone sees them come.
    picture: Option<u32>,
    logo: Option<u32>,
    /// The picture's colours, until it is there.
    wash: Option<Wash>,
}

impl Start {
    /// `loading`: where the start is, `None` when nothing starts. `failed`: a sentence has the screen instead.
    pub fn step(&mut self, loading: Option<Loading>, failed: bool, about: Option<&Arc<About>>, now: u32, dt: f32) {
        let goes_on = |film: &About, about: &About| !film.id.is_empty() && film.id == about.id;
        let Some(loading) = loading.filter(|_| !failed) else {
            // A cancellation can replace the words on the very frame that
            // begins the fade. Keep its original timing and artwork.
            if let (Some((film, _)), Some(about)) = (&mut self.film, about) {
                if goes_on(film, about) && !Arc::ptr_eq(film, about) { *film = about.clone(); }
            }
            self.phase = match self.phase {
                Phase::Covering if !failed && !self.calm() => Phase::Fading { since: now },
                Phase::Fading { since } if !failed && !self.calm() && now.wrapping_sub(since) < FADE_MS => self.phase,
                _ => Phase::Away,
            };
            if self.phase == Phase::Away {
                *self = Start { before: about.cloned(), ..Start::default() };
            }
            return;
        };
        if self.phase != Phase::Covering {
            let before = self.film.take().map(|(film, _)| film).or(self.before.take());
            *self = Start { phase: Phase::Covering, came: now, before, ..Start::default() };
            // the web app's bar stands there already
            self.bar = done(Loading::Order);
        }
        match (&mut self.film, about) {
            // the order of the title that was announced: its picture and words are on the screen already
            (Some((film, _)), Some(about)) if goes_on(film, about) => *film = about.clone(),
            (film, Some(about)) if !film.as_ref().map(|(film, _)| film).or(self.before.as_ref()).is_some_and(|known| Arc::ptr_eq(known, about)) => {
                *film = Some((about.clone(), now));
                (self.picture, self.logo) = (None, None);
                self.wash = None;
            }
            _ => {}
        }
        self.done = self.done.max(done(loading));
        self.bar += (self.done - self.bar).max(0.0) * (1.0 - plx_machine::motion::exp(-dt * 1000.0 * 4.0 / BAR_MS));
        if self.calm() || self.done - self.bar < 0.5 / BAR.w {
            self.bar = self.bar.max(self.done);
        }
    }

    /// The viewer wants no motion: everything is where it goes at once, as in the web app.
    fn calm(&self) -> bool {
        plx_base::motion::reduced() || self.film.as_ref().is_some_and(|(film, _)| film.reduce_motion)
    }

    /// The whole screen is this one's: the controls wait, as they have nothing to control yet.
    pub fn covers(&self) -> bool {
        self.phase == Phase::Covering
    }

    pub fn alpha(&self, now: u32) -> f32 {
        match self.phase {
            Phase::Away => 0.0,
            Phase::Covering => 1.0,
            Phase::Fading { since } => (1.0 - now.wrapping_sub(since) as f32 / FADE_MS as f32).clamp(0.0, 1.0),
        }
    }

    /// The word now, and how long it has been the one. The first is on the web app's screen already.
    fn word(&self, now: u32) -> Option<(&str, u32)> {
        let (film, since) = self.film.as_ref()?;
        let ms = now.wrapping_sub(*since);
        let last = film.loading.len().checked_sub(1)?;
        let i = ((ms / WORD_MS) as usize).min(last);
        let shown = if i == 0 || self.calm() { COME_MS } else { ms - i as u32 * WORD_MS };
        Some((film.loading[i].as_str(), shown))
    }

    /// Changes whenever this has something new to draw with nothing else moving.
    pub fn fingerprint(&self, now: u32) -> u64 {
        if self.phase == Phase::Away {
            return 0;
        }
        let coming = |since: Option<u32>| since.is_some_and(|since| now.wrapping_sub(since) <= COME_MS);
        let word = self.word(now);
        let moves = matches!(self.phase, Phase::Fading { .. }) || coming(Some(self.came)) || self.bar < self.done || coming(self.picture) || coming(self.logo)
            || word.is_some_and(|(_, ms)| ms <= COME_MS);
        let word = word.map_or(0, |(word, _)| word.as_ptr() as u64);
        1 ^ (word << 1) ^ (u64::from(self.bar.to_bits()) << 16) ^ if moves { u64::from(now) << 32 } else { 0 }
    }

    /// `say`: something else says what goes on, in the captions' place, so the word waits.
    pub fn draw(&mut self, p: Painter, meta: MetadataView<'_>, said: &Said, sid: u16, say: bool, now: u32, measure: &dyn Measure) {
        let alpha = self.alpha(now);
        if alpha <= 0.0 {
            return;
        }
        let p = p.alpha(alpha);
        let film = self.film.as_ref().map(|(film, _)| film.clone());
        let (tex, w, h) = film.as_ref().filter(|film| !film.backdrop.is_empty())
            .map_or((0, 0.0, 0.0), |film| resolve_tex_wh_on(sid, &film.backdrop, 1920, 1080, 0));
        let calm = self.calm();
        let picture = come(&mut self.picture, tex != 0, now, calm);
        if picture < 1.0 {
            p.rect(Rect::FULL, 0.0, BLACK, BLACK, 0.0);
            // the page before it was this program's: its picture stays and gets as dark as this one
            if let Some((tex, w, h)) = plx_media::spool::still() {
                let light = if calm { DIM } else { 1.0 - (1.0 - DIM) * dimmed(self.came, now) };
                p.tex_uv(tex, Rect::FULL.cover_uv(w, h, Crop::Centre), Rect::FULL, 0.0, [light, light, light, 1.0]);
            } else if let Some(film) = film.as_ref().filter(|film| !film.wash.is_empty()) {
                web_wash::draw(&mut self.wash, p, &film.wash, DIM);
            }
        } else {
            self.wash = None;
        }
        if tex != 0 {
            p.tex_uv(tex, Rect::FULL.cover_uv(w, h, Crop::Centre), Rect::FULL, 0.0, [DIM, DIM, DIM, picture]);
        }
        if let (Some(film), Some(now_playing)) = (&film, meta.now_playing()) {
            let (show, title, code) = names(now_playing, said);
            let line = show.map(|_| code.into_iter().chain([title.to_owned()]).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "));
            let line_h = if line.is_some() { EPISODE.0 + EPISODE.1 } else { 0.0 };
            let name = show.unwrap_or(title);
            let (logo, w, h) = if film.logo.is_empty() { (0, 0.0, 0.0) } else { resolve_tex_wh_on(sid, &film.logo, LOGO.0 as i32, LOGO.1 as i32, 1) };
            let shown = come(&mut self.logo, logo != 0, now, calm);
            let name_h = if logo != 0 {
                let fit = (LOGO.0 / w).min(LOGO.1 / h).min(1.0);
                let even = |v: f32| 2.0 * (v * fit * 0.5).round();
                let (w, h) = (even(w), even(h));
                let r = Rect::new((1920.0 - w) * 0.5, (1080.0 - h - line_h) * 0.5, w, h);
                p.tex(logo, r, 0.0, [1.0, 1.0, 1.0, LOGO_ALPHA * shown]);
                h
            } else if film.logo.is_empty() || plx_ui::tex::failed_on(sid, &film.logo, LOGO.0 as i32, LOGO.1 as i32, true) {
                draw_name(p, name, line_h, measure)
            } else {
                NAME_LINE
            };
            if let Some(line) = line {
                let top = ((1080.0 - name_h - line_h) * 0.5).round() + name_h + EPISODE.0;
                let line = measure.fit_line(&line, NAME_W, spool::CARD, false);
                centred(p, &line.to_string_lossy(), (top, EPISODE.1), 0.55, measure);
            }
        }
        // before the order there is no picture to stand on: plain dark, without a lone bar
        if say || (self.done <= done(Loading::Order) && self.word(now).is_none()) {
            return;
        }
        if let Some((word, shown)) = self.word(now) {
            centred(p.alpha((shown as f32 / COME_MS as f32).min(1.0)), word, WORD, 0.72, measure);
        }
        p.rect(BAR, BAR.h * 0.5, at(spool::LIFT, 0.16), at(spool::LIFT, 0.16), 0.0);
        let full = Rect { w: (BAR.w * self.bar).round(), ..BAR };
        p.rect(full, BAR.h * 0.5, at(spool::INK, 0.86), at(spool::INK, 0.86), 0.0);
    }
}

const BLACK: [f32; 4] = plx_ui::theme::scrim_black(1.0);

/// How far the page's picture is on its way to this screen's light.
fn dimmed(came: u32, now: u32) -> f32 {
    (now.wrapping_sub(came) as f32 / COME_MS as f32).min(1.0)
}

/// How much of a picture shows that was first `there` a moment ago. `calm`: all of it.
fn come(since: &mut Option<u32>, there: bool, now: u32, calm: bool) -> f32 {
    if !there {
        return 0.0;
    }
    if calm {
        return 1.0;
    }
    (now.wrapping_sub(*since.get_or_insert(now)) as f32 / COME_MS as f32).min(1.0)
}

/// The name in place of a logo, on one line or two. Returns its height.
fn draw_name(p: Painter, name: &str, under: f32, measure: &dyn Measure) -> f32 {
    let ink = at(spool::INK, 0.72);
    let view = TextView::new(name, spool::TITLE, ink).with_measure(measure).tracking(TITLE_TRACKING).leading(NAME_LINE).max_lines(2).h(HAlign::Center).on_whole_pixels();
    let h = view.line_count(NAME_W) as f32 * NAME_LINE;
    let top = ((1080.0 - h - under) * 0.5).round();
    if h > NAME_LINE {
        view.draw(p, Rect::new((1920.0 - NAME_W) * 0.5, text_top((top, NAME_LINE), spool::TITLE), NAME_W, 0.0));
    } else {
        let w = tracked_w(name, spool::TITLE, TITLE_TRACKING, measure);
        text(p, name, middle(w), (top, NAME_LINE), spool::TITLE, ink, TITLE_TRACKING);
    }
    h
}

/// Where a line this wide starts to stand in the middle: the web player rounds its width up to an even one.
fn middle(w: f32) -> f32 {
    960.0 - (w * 0.5).ceil()
}

fn centred(p: Painter, s: &str, line: (f32, f32), alpha: f32, measure: &dyn Measure) {
    text(p, s, middle(measure.width_str(s, spool::CARD, false)), line, spool::CARD, at(spool::INK, alpha), 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(words: &[&str]) -> Arc<About> {
        Arc::new(About { loading: words.iter().map(|w| w.to_string()).collect(), ..About::default() })
    }

    /// Every step of a start in turn, a second each: the bar only goes forward, and is where the start is.
    #[test]
    fn the_bar_goes_where_the_start_is_and_never_back() {
        let (mut start, about) = (Start::default(), film(&[]));
        let steps = [(Loading::Order, 0.25), (Loading::Opening, 0.4), (Loading::Filling(0), 0.55), (Loading::Filling(500), 0.775),
            // a server that starts over loads from nothing
            (Loading::Filling(100), 0.775), (Loading::Opening, 0.775), (Loading::Filling(1000), 1.0)];
        let (mut now, mut last) = (0, 0.0);
        for (loading, want) in steps {
            for _ in 0..60 {
                now += 17;
                start.step(Some(loading), false, Some(&about), now, 0.017);
                assert!(start.bar >= last && start.bar <= start.done, "{loading:?}: {} after {last}", start.bar);
                last = start.bar;
            }
            assert_eq!(start.bar, want, "{loading:?}");
        }
    }

    #[test]
    fn a_word_every_two_and_a_half_seconds_from_the_web_apps_own_and_the_last_stays() {
        let (mut start, about) = (Start::default(), film(&["Lurking…", "Creeping…", "Dreading…"]));
        start.step(Some(Loading::Opening), false, Some(&about), 10_000, 0.016);
        let at = |ms: u32| start.word(10_000 + ms).map(|(word, _)| word);
        assert_eq!([at(0), at(2_499), at(2_500), at(5_000), at(60_000)],
            [Some("Lurking…"), Some("Lurking…"), Some("Creeping…"), Some("Dreading…"), Some("Dreading…")]);
        assert_eq!(start.word(10_000).map(|(_, ms)| ms), Some(COME_MS), "the first is there at once");
    }

    #[test]
    fn it_covers_until_the_picture_fades_once_and_then_draws_nothing() {
        let (mut start, about) = (Start::default(), film(&["Lurking…"]));
        start.step(Some(Loading::Filling(900)), false, Some(&about), 1_000, 0.016);
        assert!(start.covers() && start.alpha(1_000) == 1.0);
        start.step(None, false, Some(&about), 2_000, 0.016);
        assert!(!start.covers() && start.alpha(2_200) == 0.5);
        assert_ne!(start.fingerprint(2_016), start.fingerprint(2_032), "a fade is a frame each time");
        start.step(None, false, Some(&about), 2_400, 0.016);
        assert_eq!((start.alpha(2_400), start.fingerprint(2_400), start.fingerprint(9_000)), (0.0, 0, 0));
    }

    #[test]
    fn the_order_of_an_announced_title_does_not_start_its_words_again() {
        let about = |id: &str| Arc::new(About { id: id.into(), ..(*film(&["One…", "Two…"])).clone() });
        let mut start = Start::default();
        start.step(Some(Loading::Order), false, Some(&about("a")), 1_000, 0.016);
        start.step(Some(Loading::Opening), false, Some(&about("a")), 2_000, 0.016);
        assert_eq!(start.word(3_500).map(|(word, _)| word), Some("Two…"));
        start.step(Some(Loading::Opening), false, Some(&about("b")), 4_000, 0.016);
        assert_eq!(start.word(4_000).map(|(word, _)| word), Some("One…"), "another title");
    }

    #[test]
    fn cancelling_loading_words_on_the_first_picture_also_removes_them_from_the_fade() {
        let mut about = Arc::new(About { id: "film".into(), ..(*film(&["Unavailable"])).clone() });
        let mut start = Start::default();
        start.step(Some(Loading::Opening), false, Some(&about), 1_000, 0.016);
        assert!(start.word(1_000).is_some());
        Arc::make_mut(&mut about).loading.clear();
        start.step(None, false, Some(&about), 1_200, 0.016);
        assert!(start.alpha(1_200) > 0.0 && start.word(1_200).is_none());
    }

    #[test]
    fn without_motion_nothing_takes_its_time() {
        let about = Arc::new(About { reduce_motion: true, ..(*film(&["One…", "Two…"])).clone() });
        let mut start = Start::default();
        start.step(Some(Loading::Filling(500)), false, Some(&about), 1_000, 0.016);
        assert_eq!(start.bar, start.done);
        assert_eq!(start.word(3_500), Some(("Two…", COME_MS)));
        assert_eq!(come(&mut None, true, 1_000, true), 1.0);
        start.step(None, false, Some(&about), 3_516, 0.016);
        assert_eq!(start.alpha(3_516), 0.0);
    }

    #[test]
    fn a_failure_has_the_screen_at_once() {
        let mut start = Start::default();
        start.step(Some(Loading::Opening), false, None, 0, 0.016);
        start.step(None, true, None, 16, 0.016);
        assert_eq!(start.alpha(16), 0.0);
    }

    /// While the next order waits, the film before it is still the one the player knows.
    #[test]
    fn the_next_film_does_not_start_under_the_last_ones_name() {
        let (mut start, one, two) = (Start::default(), film(&["One…"]), film(&["Two…"]));
        start.step(Some(Loading::Opening), false, Some(&one), 0, 0.016);
        assert_eq!(start.word(0).map(|(word, _)| word), Some("One…"));
        start.step(None, false, Some(&one), 100, 0.016);
        start.step(None, false, Some(&one), 1_000, 0.016);
        start.step(Some(Loading::Opening), false, Some(&one), 2_000, 0.016);
        assert_eq!(start.word(2_000), None);
        start.step(Some(Loading::Opening), false, Some(&two), 2_100, 0.016);
        assert_eq!(start.word(2_100).map(|(word, _)| word), Some("Two…"));
    }
}
