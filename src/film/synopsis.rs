//! Keep long, unspaced text readable without measuring it on every frame.
use super::*;

const PAGE: usize = 17;
const WIDTH: f32 = 1200.0;

pub(super) struct Reader {
    lines: Vec<String>,
    first: usize,
    pub(super) pointer: Option<usize>,
}

fn lines(text: &str, fits: impl Fn(&str) -> bool) -> Vec<String> {
    let mut result = Vec::new();
    for paragraph in text.lines() {
        let mut rest = paragraph.trim();
        while !rest.is_empty() {
            // Bound shaping work even for a paragraph without spaces.
            let ends: Vec<_> = rest.char_indices().skip(1).map(|(i, _)| i)
                .chain(std::iter::once(rest.len())).take(256).collect();
            let count = ends.partition_point(|&i| fits(&rest[..i]));
            let mut end = ends[count.saturating_sub(1)];
            if end < rest.len() && !rest[end..].starts_with(char::is_whitespace) {
                end = rest[..end].rfind(char::is_whitespace).filter(|&i| i > 0).unwrap_or(end);
            }
            result.push(rest[..end].trim_end().to_owned());
            rest = rest[end..].trim_start();
        }
    }
    result
}

impl Reader {
    pub(super) fn new(text: &str) -> Self {
        Self { lines: lines(text, |s| wide(s, face(27, 400)) <= WIDTH), first: 0, pointer: None }
    }

    pub(super) fn step(&mut self, key: Key) -> bool {
        let key = match (key, self.pointer.take()) {
            (Key::Ok, Some(1)) => Key::Up,
            (Key::Ok, Some(2)) => Key::Down,
            (key, _) => key,
        };
        match key {
            Key::Back | Key::Ok => return true,
            Key::Down | Key::Right => self.first = (self.first + PAGE).min(self.lines.len().saturating_sub(1) / PAGE * PAGE),
            Key::Up | Key::Left => self.first = self.first.saturating_sub(PAGE),
        }
        false
    }

    pub(super) fn draw(&self, ui: &mut Ui, title: &str) {
        fill(0.0, 0.0, 1920.0, 1080.0, 0.0, PANEL);
        let x = |s: &str, font| if crate::localize::active().rtl() {
            1560.0 - wide(s, font).round()
        } else { 360.0 };
        let name = cut(title, WIDTH, face(40, 700));
        put(&name, x(&name, face(40, 700)), 102.0, face(40, 700), TEXT);
        for (i, line) in self.lines.iter().skip(self.first).take(PAGE).enumerate() {
            put(line, x(line, face(27, 400)), 196.0 + 40.0 * i as f32, face(27, 400), TEXT);
        }
        let pages = self.lines.len().div_ceil(PAGE);
        if pages > 1 {
            let count = format!("{} / {pages}", self.first / PAGE + 1);
            centred(&count, 960.0, 930.0, face(24, 600), GREY);
        }
        for (n, left, icon, enabled) in [(1, 770.0, Icon::Up, self.first > 0),
            (2, 1086.0, Icon::Down, self.first + PAGE < self.lines.len())] {
            if enabled {
                fill(left, 912.0, 64.0, 64.0, 32.0, white(0.16));
                spot(left, 912.0, 64.0, 64.0, (SYNOPSIS, n));
                ui.icon(icon, left + 18.0, 930.0, 28, 28, TEXT);
            }
        }
        let done = tr(K::CommonDone, "Done");
        let w = wide(done, face(24, 600)).ceil() + 56.0;
        fill(1560.0 - w, 914.0, w, 60.0, 30.0, TEXT);
        spot(1560.0 - w, 914.0, w, 60.0, (SYNOPSIS, 0));
        centred(done, 1560.0 - (w / 2.0).round(), 930.0, face(24, 600), PANEL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unbroken_words_and_rtl_keep_every_character() {
        for s in ["海辺の町".repeat(90), "سلام".repeat(60)] {
            let lines = lines(&s, |line| line.chars().count() <= 9);
            assert_eq!(lines.concat(), s);
            assert!(lines.iter().all(|l| l.chars().count() <= 9));
        }
    }

    #[test]
    fn pointer_and_remote_reach_the_last_line_and_return() {
        let mut reader = Reader { lines: vec![String::new(); PAGE + 1], first: 0, pointer: Some(2) };
        assert!(!reader.step(Key::Ok));
        assert_eq!(reader.first, PAGE);
        assert!(!reader.step(Key::Down));
        assert_eq!(reader.first, PAGE);
        assert!(!reader.step(Key::Up));
        assert_eq!(reader.first, 0);
        assert!(reader.step(Key::Back));
    }
}
