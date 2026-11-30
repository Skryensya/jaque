// The board. Three ways to draw the pieces: drawn (vector shapes rasterized in half blocks, two pixels per cell, at
// whatever size the square has, from 8 columns up), symbols (♚♛♜♝♞♟, filled and coloured) or letters. Every row is exactly as wide
// as the board, and `hit` turns a click back into a square.
use crate::ui::{bgc, fgc, mix, Rgb, PREMOVE, RED, RESET, YELLOW};
use shakmaty::{Board, CastlingSide, Chess, Color, Move, Piece, Position, Role, Square};

pub struct Theme {
    pub light: Rgb,
    pub dark: Rgb,
}
pub fn theme(name: &str) -> Theme {
    match name {
        "marrón" => Theme { light: [240, 217, 181], dark: [181, 136, 99] },
        "azul" => Theme { light: [222, 227, 230], dark: [120, 150, 172] },
        "gris" => Theme { light: [196, 196, 196], dark: [124, 124, 124] },
        "morado" => Theme { light: [220, 208, 236], dark: [138, 112, 172] },
        _ => Theme { light: [235, 236, 208], dark: [119, 149, 86] },
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Pixel,
    Symbol,
    Letter,
}

// Square sizes go in steps of two columns and one row (a cell is about twice as tall as it is wide), from 2×1 up.
// Drawn pieces need at least 8 columns; symbols and letters look lost past 8.
const DRAWN_MIN: usize = 8;
const TEXT_MAX: usize = 8;

pub struct Look {
    pub style: Style,
    pub sw: usize,
    pub sh: usize,
    pub coords: bool,
    pub theme: Theme,
    pub accent: Rgb,
}
impl Look {
    pub fn width(&self) -> usize {
        8 * self.sw + if self.coords { 2 } else { 0 }
    }
    #[cfg(test)]
    pub fn height(&self) -> usize {
        8 * self.sh + usize::from(self.coords)
    }
}

// The largest square that fits in w×h. `cap`: 0 as large as fits, 1 medium, 2 small.
pub fn choose(w: usize, h: usize, wanted: Style, cap: usize, coords: bool) -> (Style, usize, usize) {
    let mut largest = [40, 10, 6][cap.min(2)];
    if wanted != Style::Pixel {
        largest = largest.min(TEXT_MAX);
    }
    let extra_w = if coords { 2 } else { 0 };
    let extra_h = usize::from(coords);
    let mut sw = largest;
    // drawn pieces are pixel art: 8 or 16 pixels a side, or a whole multiple, so every pixel is the same block
    let between = |sw: usize| wanted == Style::Pixel && sw > 8 && sw % 8 != 0;
    while sw > 2 && (8 * sw + extra_w > w || 8 * (sw / 2) + extra_h > h || between(sw)) {
        sw -= 2;
    }
    let style = if wanted == Style::Pixel && sw < DRAWN_MIN { Style::Symbol } else { wanted };
    (style, sw, sw / 2)
}

fn symbol(role: Role) -> char {
    match role {
        Role::Pawn => '♟',
        Role::Knight => '♞',
        Role::Bishop => '♝',
        Role::Rook => '♜',
        Role::Queen => '♛',
        Role::King => '♚',
    }
}
pub fn letter(role: Role) -> char {
    role.upper_char()
}
// Pieces as text, for the captured ones beside the clocks.
pub fn glyph(role: Role, style: Style) -> char {
    if style == Style::Letter { letter(role) } else { symbol(role) }
}

pub fn piece_colors(c: Color) -> (Rgb, Rgb) {
    // body, outline
    match c {
        Color::White => ([246, 242, 230], [28, 28, 28]),
        Color::Black => ([48, 46, 52], [8, 8, 8]),
    }
}

// A move being shown: from where to where (the king's square when castling), the rook's way too then, and what it
// takes and where (not the same square for en passant).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Motion {
    pub from: Square,
    pub to: Square,
    pub rook: Option<(Square, Square)>,
    pub taken: Option<(Square, Piece)>,
}
impl Motion {
    // The move `m` made from `pos` (the position before it).
    pub fn of(pos: &Chess, m: &Move) -> Option<Motion> {
        let from = m.from()?;
        let (to, rook) = match *m {
            Move::Castle { king, rook } => {
                let side = if rook.file() > king.file() { CastlingSide::KingSide } else { CastlingSide::QueenSide };
                (Square::from_coords(side.king_to_file(), king.rank()), Some((rook, Square::from_coords(side.rook_to_file(), king.rank()))))
            }
            _ => (m.to(), None),
        };
        let taken = m.capture().map(|role| {
            let at = match *m {
                Move::EnPassant { from, to } => Square::from_coords(to.file(), from.rank()),
                _ => m.to(),
            };
            (at, Piece { color: !pos.turn(), role })
        });
        Some(Motion { from, to, rook, taken })
    }
}

// A move part of the way through: t from 0 to 1.
#[derive(Clone, Copy, Debug)]
pub struct Anim {
    pub m: Motion,
    pub t: f64,
}
impl Anim {
    // Eased in and out: it sets off, flies, and settles.
    pub fn ease(&self) -> f64 {
        let t = self.t.clamp(0.0, 1.0);
        if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
    }
    // How high the piece is lifted: none at either end, most half way.
    pub fn lift(&self) -> f64 {
        (std::f64::consts::PI * self.t.clamp(0.0, 1.0)).sin()
    }
    // What hashes it, so an image is sent again only when it shows something else.
    pub fn key(&self) -> (Motion, i64) {
        (self.m, (self.t * 100.0).round() as i64)
    }
}

// What the board marks, besides the pieces.
#[derive(Default, Debug)]
pub struct Marks {
    pub cursor: Option<Square>,
    pub selected: Option<Square>,
    pub sources: Vec<Square>, // pieces that can make what is being typed
    pub targets: Vec<Square>,
    pub last: Option<(Square, Square)>,
    pub premove: Option<(Square, Square)>,
    pub check: Option<Square>,
}

// Which square sits at board row r (0 at the top) and column c.
pub fn square_at(r: usize, c: usize, white_bottom: bool) -> Square {
    let (file, rank) = if white_bottom { (c, 7 - r) } else { (7 - c, r) };
    Square::new((rank * 8 + file) as u32)
}

// The square under a click at (x, y), counted from the board's top-left corner.
pub fn hit(look: &Look, x: usize, y: usize, white_bottom: bool) -> Option<Square> {
    let x = x.checked_sub(if look.coords { 2 } else { 0 })?;
    let (c, r) = (x / look.sw, y / look.sh);
    (c < 8 && r < 8).then(|| square_at(r, c, white_bottom))
}

// Writes colours only when they change, so a row stays short.
struct Pen {
    out: String,
    fg: Option<Rgb>,
    bg: Option<Rgb>,
}
impl Pen {
    fn new() -> Pen {
        Pen { out: String::new(), fg: None, bg: None }
    }
    fn put(&mut self, fg: Rgb, bg: Rgb, c: char) {
        if self.bg != Some(bg) {
            self.out += &bgc(bg);
            self.bg = Some(bg);
        }
        if c != ' ' && self.fg != Some(fg) {
            self.out += &fgc(fg);
            self.fg = Some(fg);
        }
        self.out.push(c);
    }
    fn text(&mut self, s: &str, color: Rgb) {
        self.out += RESET;
        self.out += &fgc(color);
        self.out += s;
        self.fg = Some(color);
        self.bg = None;
    }
    fn done(mut self) -> String {
        self.out += RESET;
        self.out
    }
}

// The board's place with only its letters and numbers, the squares left blank for an image to go under them.
pub fn blank(white_bottom: bool, look: &Look) -> Vec<String> {
    let (sw, sh) = (look.sw, look.sh);
    let label = crate::ui::soft();
    let mut rows = Vec::new();
    for r in 0..8 {
        for sub in 0..sh {
            let rank = if white_bottom { 8 - r } else { r + 1 };
            let coord = if !look.coords { String::new() } else if sub == sh / 2 { format!("{}{rank} {RESET}", fgc(label)) } else { "  ".into() };
            rows.push(format!("{coord}{}", " ".repeat(8 * sw)));
        }
    }
    if look.coords {
        let mut s = String::from("  ");
        for c in 0..8 {
            let file = if white_bottom { c } else { 7 - c };
            let mut cell = vec![' '; sw];
            cell[(sw - 1) / 2] = (b'a' + file as u8) as char;
            s.extend(cell);
        }
        rows.push(format!("{}{s}{RESET}", fgc(label)));
    }
    rows
}

// For an image: the largest square, in columns and rows, that is square in pixels and fits in w×h cells.
pub fn choose_image(w: usize, h: usize, cap: usize, coords: bool, cell: (f64, f64)) -> (usize, usize) {
    let (extra_w, extra_h) = (if coords { 2 } else { 0 }, usize::from(coords));
    let mut sw = [40, 10, 6][cap.min(2)];
    loop {
        let sh = ((sw as f64 * cell.0 / cell.1).round() as usize).max(1);
        if sw <= 2 || (8 * sw + extra_w <= w && 8 * sh + extra_h <= h) {
            return (sw, sh);
        }
        sw -= 1;
    }
}

pub fn draw(board: &Board, white_bottom: bool, marks: &Marks, look: &Look) -> Vec<String> {
    let (sw, sh) = (look.sw, look.sh);
    // drawn pieces need room
    let style = if look.style == Style::Pixel && sw < DRAWN_MIN { Style::Symbol } else { look.style };
    let label = crate::ui::soft();
    // each square's background: its colour, tinted by what is marked on it
    let bg = |sq: Square| -> Rgb {
        let light = (sq.file() as usize + sq.rank() as usize) % 2 == 1;
        let mut c = if light { look.theme.light } else { look.theme.dark };
        if style != Style::Pixel && light {
            c = mix(c, [0, 0, 0], 0.12); // white symbols need a little contrast on light squares
        }
        if marks.last.is_some_and(|(a, b)| a == sq || b == sq) {
            c = mix(c, YELLOW, 0.45);
        }
        if marks.check == Some(sq) {
            c = mix(c, RED, 0.65);
        }
        if marks.premove.is_some_and(|(a, b)| a == sq || b == sq) {
            c = mix(c, PREMOVE, 0.6);
        }
        if marks.selected == Some(sq) || marks.sources.contains(&sq) {
            c = mix(c, look.accent, 0.7);
        } else if marks.cursor == Some(sq) {
            c = mix(c, look.accent, 0.45);
        }
        c
    };
    let mut rows = Vec::new();
    for r in 0..8 {
        for sub in 0..sh {
            let mut pen = Pen::new();
            if look.coords {
                let rank = if white_bottom { 8 - r } else { r + 1 };
                let s = if sub == sh / 2 { format!("{rank} ") } else { "  ".into() };
                pen.text(&s, label);
            }
            for c in 0..8 {
                let sq = square_at(r, c, white_bottom);
                let back = bg(sq);
                let piece = board.piece_at(sq);
                let target = marks.targets.contains(&sq);
                let dot = mix(back, [0, 0, 0], 0.32);
                match style {
                    Style::Pixel => {
                        // sw × sw pixels: two per cell, one above the other
                        let n = sw;
                        let shape = piece.map(|p| (crate::pieces::raster(p.role, n), p.color == Color::White));
                        let mid = (n as f64 - 1.0) / 2.0;
                        let pixel = |py: usize, px: usize| -> Rgb {
                            if let Some((r, white)) = &shape {
                                if let Some(c) = crate::pieces::shade(r[py * n + px], *white) {
                                    return c;
                                }
                                // a capture: the corners darken
                                let corner = n as f64 * 0.3;
                                let (x, y) = (px.min(n - 1 - px) as f64, py.min(n - 1 - py) as f64);
                                return if target && x + y < corner { dot } else { back };
                            }
                            let d = ((px as f64 - mid).powi(2) + (py as f64 - mid).powi(2)).sqrt();
                            if target && d <= (n as f64 * 0.16).max(1.0) { dot } else { back }
                        };
                        for px in 0..n {
                            let (top, bottom) = (pixel(2 * sub, px), pixel(2 * sub + 1, px));
                            if top == bottom { pen.put(top, top, ' ') } else { pen.put(top, bottom, '▀') }
                        }
                    }
                    Style::Symbol | Style::Letter => {
                        let mid = (sw - 1) / 2;
                        for x in 0..sw {
                            let center = sub == sh / 2 && x == mid;
                            match piece {
                                Some(p) if center => {
                                    let ch = if style == Style::Letter { letter(p.role) } else { symbol(p.role) };
                                    pen.put(piece_colors(p.color).0.map(|v| if p.color == Color::Black { v / 3 } else { v }), back, ch);
                                }
                                // a capture: the square's edges darken a little
                                Some(_) if target && sw > 2 && (x == 0 || x == sw - 1) => pen.put(dot, back, if sub == sh / 2 { '·' } else { ' ' }),
                                None if target && center => pen.put(dot, back, '•'),
                                _ => pen.put(back, back, ' '),
                            }
                        }
                    }
                }
            }
            rows.push(pen.done());
        }
    }
    if look.coords {
        let mut s = String::from("  ");
        for c in 0..8 {
            let file = if white_bottom { c } else { 7 - c };
            let mut cell = vec![' '; sw];
            cell[(sw - 1) / 2] = (b'a' + file as u8) as char;
            s.extend(cell);
        }
        rows.push(format!("{}{s}{RESET}", fgc(label)));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{plain, width};

    #[test]
    fn every_size_and_style_is_exact() {
        let board = Board::default();
        let marks = Marks { cursor: Some(Square::E2), selected: Some(Square::E2), sources: vec![Square::G1], targets: vec![Square::E3, Square::E4, Square::D7], last: Some((Square::D2, Square::D4)), premove: Some((Square::G1, Square::F3)), check: Some(Square::E8) };
        for style in [Style::Pixel, Style::Symbol, Style::Letter] {
            for (sw, sh) in [(16, 8), (10, 5), (8, 4), (6, 3), (4, 2), (2, 1)] {
                for coords in [true, false] {
                    let look = Look { style, sw, sh, coords, theme: theme("verde"), accent: [200, 100, 50] };
                    let rows = draw(&board, true, &marks, &look);
                    assert_eq!(rows.len(), look.height());
                    assert!(rows.iter().all(|r| width(&plain(r)) == look.width()), "{style:?} {sw}x{sh}");
                }
            }
        }
    }

    #[test]
    fn moves_know_what_moves_with_them() {
        let play = |ucis: &[&str]| {
            let mut pos = Chess::default();
            let mut last = None;
            for u in ucis {
                let m = crate::game::parse_uci(&pos, u).unwrap();
                last = Motion::of(&pos, &m);
                pos.play_unchecked(&m);
            }
            last.unwrap()
        };
        let castle = play(&["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "e1g1"]);
        assert_eq!((castle.from, castle.to, castle.rook, castle.taken), (Square::E1, Square::G1, Some((Square::H1, Square::F1)), None));
        let take = play(&["e2e4", "d7d5", "e4d5"]);
        assert_eq!(take.taken, Some((Square::D5, Piece { color: Color::Black, role: Role::Pawn })));
        let passant = play(&["e2e4", "a7a6", "e4e5", "d7d5", "e5d6"]);
        assert_eq!(passant.taken.map(|t| t.0), Some(Square::D5), "en passant takes beside it");
        let a = Anim { m: take, t: 0.5 };
        assert!((a.ease() - 0.5).abs() < 1e-9 && (a.lift() - 1.0).abs() < 1e-9);
        assert!(Anim { m: take, t: 0.1 }.ease() < 0.1, "it sets off slowly");
    }

    #[test]
    fn clicks_find_their_square() {
        let look = Look { style: Style::Symbol, sw: 4, sh: 2, coords: true, theme: theme("verde"), accent: [0; 3] };
        assert_eq!(hit(&look, 2, 0, true), Some(Square::A8));
        assert_eq!(hit(&look, 2 + 4 * 4, 2 * 6, true), Some(Square::E2));
        assert_eq!(hit(&look, 2, 0, false), Some(Square::H1));
        assert_eq!(hit(&look, 0, 0, true), None);
        assert_eq!(choose(200, 60, Style::Pixel, 0, true), (Style::Pixel, 8, 4));
        assert_eq!(choose(300, 80, Style::Pixel, 0, true), (Style::Pixel, 16, 8));
        assert_eq!(choose(60, 30, Style::Pixel, 0, true), (Style::Symbol, 6, 3));
        assert_eq!(choose(80, 40, Style::Pixel, 0, true), (Style::Pixel, 8, 4));
        assert_eq!(choose(40, 20, Style::Pixel, 0, true), (Style::Symbol, 4, 2));
        assert_eq!(choose(200, 60, Style::Symbol, 0, true), (Style::Symbol, 8, 4));
        assert_eq!(choose(200, 60, Style::Pixel, 1, true), (Style::Pixel, 8, 4));
        assert_eq!(choose(130, 48, Style::Pixel, 0, true), (Style::Pixel, 8, 4));
    }
}
