//! Translate Silo badge presets into whole-pixel native drawing operations.
use super::*;
use crate::view::{MediaBadges, PosterBadge};
use serde_json::Value;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn small_transparent_pill_keeps_original_regular_face() {
        let paint = PaintSpec::new("square", &json!({"size":0.75,"shape":"pill",
            "fontWeight":"regular","background":"#00000000","uppercase":false}), None);
        assert_eq!(paint.font, face(12,400));
        assert_eq!(paint.bg[3], 0.0);
        assert_eq!(paint.radius, paint.height / 2.0);
        assert!(paint.shadow && !paint.upper);
        assert_eq!(PaintSpec::new("classic",&json!({"size":2}),None).font,face(36,600));
        assert_eq!(PaintSpec::new("classic",&json!({"size":20}),None).font,face(36,600));
        assert_eq!(PaintSpec::new("square",&json!({"size":0.1}),None).font,face(12,700));
    }

    #[test]
    fn scale_follows_the_profile_and_uses_native_units_by_default() {
        for (preset, base) in [
            ("minimal", 16), ("classic", 18), ("vibrant", 18), ("pill", 18),
            ("square", 16), ("plate", 21), ("band", 22),
        ] {
            let face_size = |style| text::fit::px(PaintSpec::new(preset, &style, None).font);
            assert_eq!(face_size(json!({})), base);
            assert_eq!(face_size(json!({"size":0.75})), (base as f32 * 0.75).round() as i32);
            assert_eq!(face_size(json!({"size":2.0})), base * 2);
            let mut last = 0;
            for step in 15..=40 {
                let px = face_size(json!({"size":step as f64/20.0}));
                assert!((12..=44).contains(&px) && px >= last);
                last = px;
            }
        }
        assert_eq!(watch_metrics(176., 264.), (16., 14, 20.));
        assert_eq!(watch_metrics(352., 198.), (18., 17, 24.));
    }

    #[test]
    fn long_audio_and_one_rating_clear_the_count_and_progress_strip() {
        let mut layout = Layout::new(176.,264.,8.);
        layout.used.push((128.,8.,40.,20.));
        let room = layout.first_line_room(0);
        let lines = lines_for("1080p HDR10+ TrueHD Atmos",Some("TrueHD Atmos"),true,
            |s| s.len() as f32 * 7. <= room).unwrap();
        assert_eq!(lines,["1080p HDR10+","TrueHD Atmos",""]);
        let (_,top,_) = layout.place(0,98.,31.).unwrap();
        let (_,channels,_) = layout.place(0,30.,16.).unwrap();
        let (right,rating,_) = layout.place(2,60.,16.).unwrap();
        assert!(top+31. < channels && channels+16. < rating);
        assert_eq!(right+60.,168.);
        assert!(rating+16. <= 252.);
    }

    #[test]
    fn overflow_never_shrinks_below_the_preset_minimum() {
        for (preset,min) in [("minimal",12),("square",12),("classic",14),("vibrant",14),
            ("pill",14),("plate",16),("band",17)] {
            for size in [0.75,1.0,2.0] {
                let paint = PaintSpec::new(preset,&json!({"size":size}),None);
                assert_eq!(paint.minimum,min);
                assert!(text::fit::px(paint.font) >= min);
            }
        }
    }

    #[test]
    fn square_respects_explicit_text_while_minimal_uses_accent() {
        let c = rgb(250,50,10);
        let style = json!({"textColor":"#FFFFFF","shape":"pill","background":"#00000000"});
        assert_eq!(PaintSpec::new("square",&style,Some(c)).fg,white(1.));
        assert_eq!(PaintSpec::new("square",&json!({}),Some(c)).fg,c);
        assert_eq!(PaintSpec::new("minimal",&style,Some(c)).fg,c);
    }

    #[test]
    fn stack_complete_tokens_or_omit_the_badge() {
        let fits = |s: &str| s.len() <= 6;
        assert_eq!(lines_for("1080p HDR Atmos",Some("Atmos"),true,fits),Some(["1080p","HDR","Atmos"]));
        assert_eq!(lines_for("4K DV TrueHD Atmos",Some("TrueHD Atmos"),true,|s| s.len() <= 12),
            Some(["4K DV","TrueHD Atmos",""]));
        assert_eq!(lines_for("RT 100%",None,true,fits),Some(["RT","100%",""]));
        assert_eq!(lines_for("RT 100%",None,true,|s| s.len() <= 3),None);
        assert_eq!(lines_for("Returning",None,false,fits),None);
    }

    #[test]
    fn audio_can_stack_beside_the_episode_count() {
        let mut layout = Layout::new(192.,288.,9.);
        assert_eq!(layout.first_line_room(0),174.);
        layout.used.push((149.,9.,34.,34.));
        assert_eq!(layout.first_line_room(0),136.);
        assert_eq!(layout.first_line_room(1),174.);
        assert_eq!(layout.place(0,81.,52.),Some((9.,9.,136.)));
        assert_eq!(layout.place(0,50.,26.),Some((9.,64.,174.)));
    }

    #[test]
    fn ranked_rows_clear_counts_progress_and_opposite_edges() {
        let mut layout = Layout::new(176.,264.,8.);
        layout.used.push((128.,8.,40.,34.));
        assert_eq!(layout.place(0,125.,26.),Some((8.,66.,160.)));
        assert_eq!(layout.place(1,98.,26.),Some((8.,226.,160.)));
        assert_eq!(layout.place(2,79.,26.),Some((89.,197.,160.)));
        assert_eq!(layout.place(1,66.,26.),Some((8.,197.,77.)));
    }
}

fn color(raw: &str) -> Option<Ink> {
    let digits = raw.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) { return None }
    let mut rgba = u32::from_str_radix(digits, 16).ok()?;
    if digits.len() == 6 { rgba = (rgba << 8) | 255; }
    Some(rgba.to_be_bytes().map(|n| n as f32 / 255.0))
}

fn tint(mut bg: Ink, accent: Ink, factor: f32) -> Ink {
    for i in 0..3 { bg[i] += factor * (accent[i] - bg[i]); }
    bg
}

fn luminance(c: Ink) -> f32 {
    let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    linear(c[0])*0.2126 + linear(c[1])*0.7152 + linear(c[2])*0.0722
}

struct PaintSpec {
    font: i32, minimum: i32, weight: i32, height: f32, pad: f32, radius: f32,
    bg: Ink, fg: Ink, border: Ink, stroke: f32,
    upper: bool, shadow: bool, icons: bool, band: bool,
}

impl PaintSpec {
    fn new(preset: &str, style: &Value, accent: Option<Ink>) -> Self {
        const MIN_SCALE: f32 = 0.75;
        let scale = (style["size"].as_f64().unwrap_or(1.0) as f32).clamp(MIN_SCALE,2.0);
        // Native 1080p design sizes. A 75% Square label is 12 px. The
        // caption minimum does not apply to overlays. Rasterise once per
        // integer size and keep it stable throughout the focus lift.
        let (base, weight, pad, space, round, mut bg, stroke) = match preset {
            "minimal" => (16.,600,4.,1.,8.,white(0.),0.),
            "classic" => (18.,600,8.,4.,99.,[0.,0.,0.,0.60],1.),
            "vibrant" => (18.,700,8.,4.,10.,white(0.95),0.),
            "pill" => (18.,600,10.,6.,99.,faint(rgb(20,20,30),0.70),1.),
            "square" => (16.,700,6.,3.,8.,[0.,0.,0.,0.8],0.),
            "plate" => (21.,900,7.,6.,6.,[0.,0.,0.,0.72],1.),
            "band" => (22.,900,0.,2.,0.,white(0.),0.),
            _ => (18.,600,5.,2.,4.,faint(rgb(8,9,10),0.9),0.),
        };
        let px = (base * scale).round();
        let weight = match style["fontWeight"].as_str() {
            Some("regular") => 400, Some("semibold") => 600, Some("extrabold") => 900, _ => weight,
        };
        let field = |key: &str| style[key].as_str().and_then(color);
        let explicit = field("background");
        bg = explicit.unwrap_or(bg);
        let mut border = field("borderColor").unwrap_or(white(0.15));
        let stroke = (style["borderWidth"].as_f64().unwrap_or(stroke).clamp(0.,3.) as f32 * scale).round();
        let mut foreground = field("textColor");
        if let Some(c) = accent {
            match preset {
                "classic" => bg = tint(bg,c,0.28),
                "pill" => bg = tint(bg,c,0.2),
                "vibrant" => bg = if explicit.is_none() { c } else { tint(bg,c,0.35) },
                "plate" => border = faint(c,0.45),
                "square" => {
                    border = c;
                    if foreground.is_none() && !explicit.is_some_and(|ink| ink[3] >= 0.5) { foreground = Some(c); }
                }
                _ => {
                    let (a,b) = (luminance(bg),luminance(c));
                    if bg[3] < 0.5 || (a.max(b)+0.05)/(a.min(b)+0.05) >= 3.0 { foreground = Some(c); }
                    else { bg = tint(bg,c,0.3); }
                }
            }
        }
        let fg = foreground.unwrap_or_else(|| if bg[3] >= 0.5 && luminance(bg) > 0.179 { rgb(0,0,0) } else { white(1.) });
        let boxed = explicit.is_some_and(|c| c[3] > 0.) || style["borderWidth"].as_u64().unwrap_or(0) > 0;
        let pad = (pad * scale * 0.8).round().max(if boxed { (px*0.6).round() } else { 0. });
        let space = (space * scale * 0.8).round().max(if boxed { (px*0.2).round() } else { 1. });
        let height = (px / 2.).ceil()*2. + space*2.;
        let radius = match style["shape"].as_str() {
            Some("pill") => height/2., Some("rounded") => 6., Some("square") => 2.,
            _ => (round * scale).round().min(height/2.),
        };
        let minimum = (base * MIN_SCALE).round() as i32;
        Self { font:face(px as i32,weight), minimum, weight, height, pad, radius, bg, fg, border, stroke,
            shadow:style["shadow"].as_bool().unwrap_or(bg[3] < 0.5),
            upper:style["uppercase"].as_bool().unwrap_or(!preset.is_empty()),
            icons:matches!(preset,"vibrant"|"pill"|"plate"), band:preset=="band" }
    }
}

struct Layout {
    w: f32, h: f32, inset: f32, rows: [usize;5],
    next_top: f32,
    used: Vec<(f32,f32,f32,f32)>,
}
impl Layout {
    fn new(w: f32, h: f32, inset: f32) -> Self {
        Self { w,h,inset,rows:[0;5],next_top:inset,used:Vec::new() }
    }

    fn first_line_room(&self, slot: usize) -> f32 {
        let full = self.w - self.inset*2.;
        if slot != 0 || self.rows[0] != 0 { return full }
        self.used.iter().filter(|(_,y,_,_)| *y == self.inset)
            .fold(full, |room,(left,_,_,_)| room.min(left-self.inset-4.))
    }

    // Test actual rectangles, including the status pill and uploaded artwork.
    // Prefer a complete mark on a later row to shortening a pair on one line.
    fn place(&mut self, slot: usize, width: f32, h: f32) -> Option<(f32,f32,f32)> {
        let right = matches!(slot,2|4);
        let step = h + 3.;
        let mut best = None;
        let limit = if slot >= 3 { 4 } else { 3 };
        for row in self.rows[slot]..limit {
            let y = match slot {
                0 => self.next_top + (row-self.rows[slot]) as f32 * step,
                1|2 => self.h - self.inset - 4. - h - row as f32 * step,
                _ => ((self.h-h)/2.).round() + [0.,-step,step,-2.*step][row],
            };
            if y < self.inset || y+h > self.h-self.inset-4. { continue }
            let mut room = self.w - self.inset*2.;
            for &(left,top,w,other_h) in &self.used {
                if top < y+h+3. && y < top+other_h+3. {
                    room = room.min(if right { self.w-self.inset-left-w-4. } else { left-self.inset-4. });
                }
            }
            if room >= width { best = Some((row,y,room)); break }
        }
        let (row,y,room) = best?;
        let w = width.min(room);
        let x = if right { self.w-self.inset-w } else { self.inset };
        self.used.push((x,y,w,h));
        if slot == 0 { self.next_top = y+step; }
        self.rows[slot] = row+1;
        Some((x,y,room))
    }
}

fn icon(id: &str) -> Option<Icon> {
    Some(match id {
        "resolution" | "resolution_hdr" | "resolution_hdr_audio" | "hdr" | "video_codec" => Icon::Playback,
        "audio" | "audio_channels" | "multi_audio" => Icon::Playback,
        "multi_sub" => Icon::Subtitles, "year" => Icon::History,
        "runtime" => Icon::History, "network" => Icon::Series, "studio" => Icon::Film,
        "request_status" => Icon::Requests, "availability" => Icon::Shelf,
        "rating_tmdb" | "rating_imdb" | "rating_rt" | "rating_rt_audience" => Icon::Star,
        "edition" | "release_type" | "container" => Icon::Collections,
        "show_status" => Icon::Series, "aspect_ratio" => Icon::Grid,
        "content_rating" | "advisory_age" | "original_language" => Icon::Support,
        _ => return None,
    })
}

fn image(ui: &mut Ui, url: Option<&str>, w: f32, h: f32) -> Option<Picture> {
    ui.art.ready(url?, w as u32, h as u32, Fit::Whole, ui.now)
}

// Only break at semantic boundaries. Missing room must never turn a score into "8…".
fn lines_for<'a>(label: &'a str, audio: Option<&str>, stack: bool, fits: impl Fn(&str) -> bool)
    -> Option<[&'a str;3]> {
    if fits(label) { return Some([label,"",""]) }
    if !stack { return None }
    let (a,b) = audio.and_then(|s| label.strip_suffix(s))
        .map(|s| (s.trim_end(),label[s.len()..].trim_start()))
        .or_else(|| label.rsplit_once(' '))?;
    if fits(a) && fits(b) { return Some([a,b,""]) }
    if let Some((first,second)) = a.rsplit_once(' ') {
        if fits(first) && fits(second) && fits(b) { return Some([first,second,b]) }
    }
    if let Some((second,third)) = b.rsplit_once(' ') {
        if fits(a) && fits(second) && fits(third) { return Some([a,second,third]) }
    }
    None
}

fn render(ui: &mut Ui, layout: &mut Layout, x: f32, y: f32, label: &str, item: Option<&PosterBadge>) {
    if label.is_empty() { return }
    let slot = match item.map(|b| b.position.as_str()) {
        Some("bottom-left") => 1, Some("bottom-right") => 2,
        Some("left-edge") => 3, Some("right-edge" | "top-right") => 4, _ => 0,
    };
    if layout.rows[slot] >= if slot >= 3 { 4 } else { 3 } { return }
    let preset = item.and_then(|b| b.preset.as_deref()).unwrap_or("");
    let empty = Value::Null;
    let style = item.map_or(&empty, |b| &b.style);
    let id = item.map_or("", |b| b.id.as_str());
    let accent = item.and_then(|b| b.accent.as_deref()).and_then(color).or_else(|| match id {
        "rating_tmdb" => Some(rgb(1,180,228)), "rating_imdb" => Some(rgb(245,197,24)),
        "rating_rt" => Some(rgb(250,50,10)), "rating_rt_audience" => Some(rgb(250,100,0)),
        _ => None,
    });
    let paint = PaintSpec::new(preset,style,accent);
    let max_width = layout.w - layout.inset*2.;
    let replacement = item.and_then(|b| b.replacement.as_deref().or_else(|| if b.image_only { b.image.as_deref() } else { None }));
    if let Some(pic) = image(ui,replacement,max_width.min(152.),(paint.height*1.6).round()) {
        if let Some((dx,dy,_)) = layout.place(slot,pic.w,pic.h) {
            picture(pic,x+dx,y+dy,pic.w,pic.h,0.,1.);
            return
        }
    }
    let size = (paint.height*0.65).round();
    let pic = image(ui,item.and_then(|b| b.image.as_deref()),size*2.,size);
    let symbol = if pic.is_none() && item.and_then(|b| b.show_icon).unwrap_or(paint.icons) { icon(id) } else { None };
    let extra = pic.map_or(if symbol.is_some() { size+4. } else { 0. }, |p| p.w+4.);
    let label = if id.starts_with("rating_") && pic.is_some() {
        label.rsplit_once(' ').map_or(label, |(_,score)| score)
    } else { label };
    let caps;
    let label = if paint.upper { caps = label.to_uppercase(); caps.as_str() } else { label };
    let audio = item.and_then(|b| b.second.as_deref());
    let caps_audio = audio.filter(|_| paint.upper).map(str::to_uppercase);
    let suffix = caps_audio.as_deref().or(audio);
    let stack = id.starts_with("resolution_") || id.starts_with("rating_");
    let requested = text::fit::px(paint.font);
    let first_room = layout.first_line_room(slot);
    // Keep the requested face whenever possible. Try a smaller whole-pixel face
    // only for a complete mark that would otherwise be cut or cover another.
    let floor = paint.minimum;
    let mut placed = None;
    'sizes: for px in [requested,(requested*3/4).max(floor),floor] {
        let font = face(px,paint.weight);
        let line = (px as f32 * 1.16).ceil();
        let base_h = paint.height - ((requested-px)/2*2) as f32;
        let rooms = [first_room,max_width];
        for &room in &rooms[..if first_room < max_width { 2 } else { 1 }] {
            let Some(parts) = lines_for(label,suffix,stack,|s| wide(s,font).ceil()+4. <= room) else { continue };
            let width = parts.iter().filter(|s| !s.is_empty()).map(|s| wide(s,font).ceil()).fold(0.,f32::max);
            let h = base_h + line * parts.iter().skip(1).filter(|s| !s.is_empty()).count() as f32;
            let gap = if width+extra+4. <= room && size <= h { extra } else { 0. };
            if gap == 0. && pic.is_some() && id.starts_with("rating_") { continue }
            let pad = paint.pad.min(((room-width-gap)/2.).floor().max(2.));
            let w = width+gap+2.*pad;
            if let Some((dx,dy,_)) = layout.place(slot,w,h) {
                placed = Some((font,parts,line,base_h,h,gap,pad,w,x+dx,y+dy));
                break 'sizes
            }
        }
        if px == floor { break }
    }
    let Some((font,parts,line,base_h,h,extra,pad,w,left,top)) = placed else { return };
    if paint.band && layout.rows[slot] == 1 && slot == 0 {
        slope(x+2.,y+2.,layout.w-4.,h+layout.inset+8.,9.,[0.,0.,0.,0.74],[0.,0.,0.,0.],0.);
    }
    if paint.stroke > 0. {
        outline(left,top,w,h,paint.radius,paint.stroke,paint.border,paint.bg);
    } else if paint.bg[3] > 0. { fill(left,top,w,h,paint.radius,paint.bg); }
    if extra > 0. {
        if let Some(p) = pic { picture(p,left+pad,top+((h-p.h)/2.).round(),p.w,p.h,0.,1.); }
        else if let Some(mark) = symbol { ui.icon(mark,left+pad,top+((h-size)/2.).round(),size as i32,size as i32,paint.fg); }
    }
    for (index,part) in parts.into_iter().enumerate() {
        if part.is_empty() { continue }
        let tx = left+pad+extra;
        let ty = text::text_vcenter_y(font,0,top+base_h/2.+index as f32*line).round()
            + if text::fit::px(font) < 32 { 1. } else { 0. };
        if paint.shadow { put(part,tx,ty+1.,font,[0.,0.,0.,0.85]); }
        put(part,tx,ty,font,paint.fg);
    }
}

// Scale status marks from the native 176 px poster, independently of
// the viewer's Media Info preset. Bound them on smaller and wider cards.
fn watch_metrics(w: f32, h: f32) -> (f32, i32, f32) {
    let check = (w.min(h) * (16. / 176.)).round().clamp(16., 20.);
    let count = (w * (14. / 176.)).round().clamp(14., 17.) as i32;
    let height = (w * (20. / 176.)).round().clamp(20., 24.);
    (check, count, height)
}

pub(super) fn draw(ui: &mut Ui, badges: Option<&MediaBadges>, x: f32, y: f32, w: f32, h: f32, watched: bool) {
    let inset = (w.min(h)*0.045).round().clamp(8.,12.);
    let mut layout = Layout::new(w,h,inset);
    let (d, count, height) = watch_metrics(w, h);
    if watched {
        let left = w-inset-d;
        layout.used.push((left,inset,d,d));
        fill(x+left,y+inset,d,d,d/2.,rgb(16,185,129));
        let size = (d*0.70).round();
        let delta = ((d-size)/2.).round();
        ui.icon(Icon::Check,x+left+delta,y+inset+delta,size as i32,size as i32,rgb(0,0,0));
    } else if let Some(MediaBadges::Status { remaining, .. }) = badges {
        let n = remaining.to_string();
        let font = face(count,700);
        let width = height.max(wide(&n,font).ceil()+10.).min(w-2.*inset);
        let left = w-inset-width;
        layout.used.push((left,inset,width,height));
        outline(x+left,y+inset,width,height,height/2.,1.,white(0.25),[0.,0.,0.,0.78]);
        centred(&cut(&n,width-4.,font),x+left+width/2.,text::text_vcenter_y(font,0,y+inset+height/2.)+1.,font,TEXT);
    }
    match badges {
        None => (),
        Some(MediaBadges::Single(label)) => render(ui,&mut layout,x,y,label,None),
        Some(MediaBadges::Positioned(items) | MediaBadges::Status { items,.. }) => {
            for item in items { render(ui,&mut layout,x,y,&item.label,Some(item)); }
        }
    }
}
