// The look, as in rymus: powerline ribbons for the tab bar, panes with the title in the border, a line of key hints,
// modals spliced over the screen. Pure string builders, no state but the mode and the border style. 24-bit color.
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub type Rgb = [u8; 3];
pub const RED: Rgb = [232, 72, 72];
pub const YELLOW: Rgb = [214, 196, 82];
pub const PREMOVE: Rgb = [84, 128, 220]; // the squares of a move made in advance
pub const RESET: &str = "\x1b[0m";

// Dark or light terminal (Config > Aspecto > Modo). Per thread: the app draws on one, each test runs on its own.
thread_local!(static LIGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
thread_local!(static BORDER: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
pub fn set_light(on: bool) {
    LIGHT.set(on);
}
fn pick(dark: Rgb, light: Rgb) -> Rgb {
    if LIGHT.get() { light } else { dark }
}
pub fn gray() -> Rgb {
    pick([90, 90, 90], [178, 178, 178]) // frames not in focus
}
pub fn bar() -> Rgb {
    pick([28, 28, 28], [232, 232, 234]) // the tab bar
}
// Behind the 3D board: a floor fading from the top of the view to its bottom.
pub fn backdrop() -> (Rgb, Rgb) {
    (pick([14, 15, 19], [240, 240, 238]), pick([36, 37, 45], [210, 210, 206]))
}
pub fn rib() -> Rgb {
    pick([48, 48, 52], [216, 216, 222]) // tabs, labels and the selected row
}
pub fn txt() -> Rgb {
    pick([208, 208, 208], [45, 45, 48])
}
pub fn soft() -> Rgb {
    pick([130, 130, 130], [120, 120, 124]) // secondary text
}
pub fn on_accent() -> Rgb {
    pick([0, 0, 0], [255, 255, 255])
}
pub fn strong() -> Rgb {
    pick([255, 255, 255], [0, 0, 0])
}
// The accent as drawn: on a light background a pale one is darkened until it reads well.
pub fn readable(c: Rgb) -> Rgb {
    let lum = 0.2126 * c[0] as f64 + 0.7152 * c[1] as f64 + 0.0722 * c[2] as f64;
    if !LIGHT.get() || lum <= 110.0 {
        return c;
    }
    c.map(|v| (v as f64 * 110.0 / lum).round() as u8)
}
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    std::array::from_fn(|i| (a[i] as f64 + (b[i] as f64 - a[i] as f64) * t).round().clamp(0.0, 255.0) as u8)
}

pub struct Border {
    pub corners: [char; 4],
    pub top: char,
    pub side: char,
}
// In the order of Config's choices.
pub const BORDERS: [Border; 6] = [
    Border { corners: ['╭', '╮', '╰', '╯'], top: '─', side: '│' },
    Border { corners: ['┌', '┐', '└', '┘'], top: '─', side: '│' },
    Border { corners: ['┏', '┓', '┗', '┛'], top: '━', side: '┃' },
    Border { corners: ['╔', '╗', '╚', '╝'], top: '═', side: '║' },
    Border { corners: ['╭', '╮', '╰', '╯'], top: '┄', side: '┆' },
    Border { corners: ['+', '+', '+', '+'], top: '-', side: '|' },
];
pub fn set_border(style: usize) {
    BORDER.set(style.min(BORDERS.len() - 1));
}
fn border() -> &'static Border {
    &BORDERS[BORDER.get()]
}

pub fn fgc([r, g, b]: Rgb) -> String {
    format!("\x1b[38;2;{r};{g};{b}m")
}
pub fn bgc([r, g, b]: Rgb) -> String {
    format!("\x1b[48;2;{r};{g};{b}m")
}
pub fn fg(a: Rgb, s: &str) -> String {
    format!("{}{s}\x1b[39m", fgc(a))
}
pub fn bold(s: &str) -> String {
    format!("\x1b[1m{s}\x1b[22m")
}

pub fn width(s: &str) -> usize {
    s.width()
}
pub fn spaces(n: usize) -> String {
    " ".repeat(n)
}
// The first characters of s that fit in n columns.
pub fn take(s: &str, n: usize) -> &str {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        used += c.width().unwrap_or(0);
        if used > n {
            return &s[..i];
        }
    }
    s
}
pub fn cut(s: &str, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    if width(s) > n { format!("{}…", take(s, n - 1)) } else { s.to_string() }
}
pub fn pad(s: &str, w: usize) -> String {
    format!("{s}{}", spaces(w.saturating_sub(width(s))))
}
// Text padded or cut to exactly w visible columns.
pub fn cell(s: &str, w: usize) -> String {
    pad(&cut(s, w), w)
}
pub fn center(s: &str, w: usize) -> String {
    let s = cut(s, w);
    let n = width(&s);
    let l = (w - n) / 2;
    format!("{}{s}{}", spaces(l), spaces(w - n - l))
}
// The text without its colour codes.
pub fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            let _ = chars.by_ref().find(|c| c.is_ascii_alphabetic());
        } else {
            out.push(c);
        }
    }
    out
}
// Styled text padded to exactly w visible columns; cut, without its colours, when it is longer.
pub fn fit(s: &str, w: usize) -> String {
    let n = width(&plain(s));
    if n > w { cut(&plain(s), w) } else { format!("{s}{}", spaces(w - n)) }
}
// Two styled texts at both ends of w columns; the right one wins when they do not both fit.
pub fn ends(left: &str, right: &str, w: usize) -> String {
    let r = width(&plain(right));
    if r >= w {
        return fit(right, w);
    }
    format!("{}{right}", fit(left, w - r))
}

// Tab bar: [♞ jaque][tab][tab]... as ribbons, with a note at the right end. Returns the line and each tab's columns.
pub fn tab_bar(w: usize, tabs: &[&str], active: usize, accent: Rgb, note: Option<(&str, bool)>) -> (String, Vec<(usize, usize)>) {
    let sep = "\u{e0b0}";
    let mut items = vec![(" ♞ jaque ".to_string(), bar(), accent, true)];
    for (i, t) in tabs.iter().enumerate() {
        let label = format!(" {t} ");
        items.push(if i == active { (label, accent, on_accent(), true) } else { (label, rib(), txt(), false) });
    }
    let (mut s, mut col, mut last) = (String::new(), 0usize, None::<Rgb>);
    let mut spans = Vec::new();
    for (i, (t, bg, color, strong)) in items.iter().enumerate() {
        if let Some(l) = last {
            s += &format!("{}{}{sep}", fgc(l), bgc(*bg));
            col += 1;
        } else {
            s += &bgc(*bg);
        }
        s += &format!("{}{}{t}\x1b[22m", fgc(*color), if *strong { "\x1b[1m" } else { "" });
        if i > 0 {
            spans.push((col, col + width(t)));
        }
        col += width(t);
        last = Some(*bg);
    }
    s += &format!("{}{}{sep}", bgc(bar()), fgc(last.unwrap_or(bar())));
    col += 1;
    if col > w {
        // too narrow for the ribbons: just the tab you are on
        let t = format!(" ♞ {} ", tabs.get(active).unwrap_or(&""));
        return (format!("{}{}\x1b[1m{}{RESET}", bgc(accent), fgc(on_accent()), cell(&t, w)), vec![]);
    }
    let room = w - col;
    let tail = match note {
        Some((n, error)) if room > 6 => {
            let n = cut(n, room - 2);
            let color = if error { RED } else { accent };
            format!("{}{}{n}  ", spaces(room - 2 - width(&n)), fgc(color))
        }
        _ => spaces(room),
    };
    (format!("{s}{}{tail}{RESET}", bgc(bar())), spans)
}

// A pane: rows must already be exactly w-2 visible columns. The title sits in the top border.
pub fn frame(title: &str, tcol: Rgb, inner: &[String], w: usize, color: Rgb) -> Vec<String> {
    let x = border();
    let [tl, tr, bl, br] = x.corners;
    let line = |n: usize| x.top.to_string().repeat(n);
    let t = cut(title, w.saturating_sub(6));
    let tw = width(&t);
    let top = if tw == 0 {
        fg(color, &format!("{tl}{}{tr}", line(w.saturating_sub(2))))
    } else {
        format!("{}{}\x1b[1m{t}\x1b[22m{}", fg(color, &format!("{tl}{} ", line(1))), fgc(tcol), fg(color, &format!(" {}{tr}", line(w.saturating_sub(5 + tw)))))
    };
    let mut out = vec![top];
    let side = fg(color, &x.side.to_string());
    out.extend(inner.iter().map(|l| format!("{side}{l}{RESET}{side}")));
    out.push(fg(color, &format!("{bl}{}{br}", line(w.saturating_sub(2)))));
    out
}
// A pane exactly h rows tall: the rows given, cut or filled with blanks.
pub fn pane(title: &str, tcol: Rgb, rows: &[String], w: usize, h: usize, color: Rgb) -> Vec<String> {
    let inner: Vec<String> = (0..h.saturating_sub(2)).map(|i| rows.get(i).map_or_else(|| spaces(w.saturating_sub(2)), |r| fit(r, w.saturating_sub(2)))).collect();
    frame(title, tcol, &inner, w, color)
}

// Bottom bar: key + label, as many as fit.
pub fn hints(list: &[(&str, &str)], w: usize, accent: Rgb) -> String {
    let (mut s, mut len) = (" ".to_string(), 1);
    for (k, l) in list {
        let n = width(k) + width(l) + 4;
        if len + n > w {
            break;
        }
        s += &format!("{}\x1b[1m{k}\x1b[22m {}{l}   ", fgc(accent), fgc(soft()));
        len += n;
    }
    s + &spaces(w.saturating_sub(len)) + RESET
}

// `insert` (w visible columns) over `line` from column x on; what is around it keeps its colours.
pub fn splice(line: &str, x: usize, insert: &str, w: usize) -> String {
    let mut out = String::new();
    let mut sgr = String::new(); // the colours in force, to restore after the insert
    let mut col = 0;
    let mut chars = line.chars().peekable();
    let escape = |chars: &mut std::iter::Peekable<std::str::Chars>, sgr: &mut String| {
        let mut seq = String::from('\x1b');
        for c in chars.by_ref() {
            seq.push(c);
            if c.is_ascii_alphabetic() {
                break;
            }
        }
        if seq == "\x1b[0m" { sgr.clear() } else { sgr.push_str(&seq) }
        seq
    };
    while col < x {
        match chars.next() {
            Some('\x1b') => out += &escape(&mut chars, &mut sgr),
            Some(c) => {
                let cw = c.width().unwrap_or(0);
                if col + cw > x {
                    out += &spaces(x - col);
                    col = x + (col + cw - x); // the rest of the wide char falls under the insert
                    break;
                }
                out.push(c);
                col += cw;
            }
            None => {
                out += &spaces(x - col);
                col = x;
            }
        }
    }
    out += RESET;
    out += insert;
    out += RESET;
    let end = x + w;
    let mut gap = 0;
    while col < end {
        match chars.next() {
            Some('\x1b') => {
                escape(&mut chars, &mut sgr);
            }
            Some(c) => {
                col += c.width().unwrap_or(0);
                gap = col.saturating_sub(end);
            }
            None => break,
        }
    }
    out += &sgr;
    out += &spaces(gap);
    out.extend(chars);
    out
}

// A box in the middle of the screen with real buttons, as in gowa. Danger draws it red.
pub fn modal(title: &str, text: &[String], buttons: &[String], chosen: usize, danger: bool, accent: Rgb, max_w: usize) -> Vec<String> {
    let edge = if danger { RED } else { accent };
    let buttons_w: usize = buttons.iter().map(|b| width(b) + 6).sum();
    let text_w = text.iter().map(|t| width(&plain(t))).max().unwrap_or(0);
    let w = (text_w.max(buttons_w).max(width(title) + 4) + 6).min(max_w).max(12);
    let inner = w - 2;
    let mut rows = vec![spaces(inner)];
    for t in text {
        rows.push(format!("  {}", fit(t, inner - 2)));
    }
    rows.push(spaces(inner));
    if !buttons.is_empty() {
        let mut line = String::new();
        for (i, b) in buttons.iter().enumerate() {
            if i == chosen {
                line += &format!(" {}{}\x1b[1m  {b}  {RESET} ", bgc(edge), fgc(on_accent()));
            } else {
                line += &format!(" {}  {b}  {RESET} ", fgc(txt()));
            }
        }
        let lw = width(&plain(&line));
        rows.push(format!("{}{line}", spaces(inner.saturating_sub(lw))));
        rows.push(spaces(inner));
    }
    let back = format!("{RESET}{}", bgc(bar()));
    let rows: Vec<String> = rows.iter().map(|r| format!("{}{}{}", bgc(bar()), fit(r, inner).replace(RESET, &back), RESET)).collect();
    frame(title, edge, &rows, w, edge).into_iter().map(|r| format!("{}{r}", bgc(bar()))).collect()
}
// Lays `boxed` over the middle of the screen's rows.
pub fn overlay(screen: &mut [String], boxed: &[String], w: usize) {
    let bw = boxed.first().map_or(0, |r| width(&plain(r)));
    let top = screen.len().saturating_sub(boxed.len()) / 2;
    let x = w.saturating_sub(bw) / 2;
    for (i, row) in boxed.iter().enumerate() {
        if let Some(line) = screen.get_mut(top + i) {
            *line = splice(line, x, row, bw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_bars_keep_the_width() {
        for style in 0..BORDERS.len() {
            set_border(style);
            let rows = frame("Título", [255; 3], &[spaces(20), spaces(20)], 22, [255; 3]);
            assert!(rows.iter().all(|r| width(&plain(r)) == 22), "style {style}");
        }
        set_border(0);
        for w in [10, 30, 80, 200] {
            let (bar, _) = tab_bar(w, &["Inicio", "Partida", "Config"], 1, [200, 100, 50], Some(("un aviso largo de verdad", false)));
            assert_eq!(width(&plain(&bar)), w, "{w}");
            assert_eq!(width(&plain(&hints(&[("⏎", "jugar"), ("q", "salir")], w, [1, 2, 3]))), w);
        }
    }

    #[test]
    fn splice_keeps_what_is_around() {
        let line = format!("{}abcdef{}ghij", fgc(RED), fgc(YELLOW));
        let out = splice(&line, 2, "XY", 2);
        assert_eq!(plain(&out), "abXYefghij");
        assert_eq!(plain(&splice("ab", 4, "Z", 1)), "ab  Z");
        let boxed = modal("¿Rendirte?", &["Pierdes la partida".into()], &["Cancelar".into(), "Rendirme".into()], 0, true, YELLOW, 60);
        let mut screen: Vec<String> = (0..20).map(|_| "·".repeat(70)).collect();
        overlay(&mut screen, &boxed, 70);
        assert!(screen.iter().all(|r| width(&plain(r)) == 70));
    }
}
