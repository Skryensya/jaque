// The board in 3D: a slab seen from a camera that orbits its centre (yaw, turned with [ ]) at a height (pitch, with
// { }). The board is ray cast cell by cell; the pieces stand on it as billboards that always face you, drawn far to
// near, with a shadow under each. Two looks: color (half blocks, two pixels per cell, two rays per pixel so edges are
// smooth, the drawn pieces rasterized at the size their depth gives them)
// and ascii (the floor in . and :, the pieces as little ASCII figures filled with their colour).
use crate::board::{piece_colors, Anim, Marks, Theme};
use crate::ui::{bgc, fgc, mix, Rgb, PREMOVE, RED, RESET, YELLOW};
use shakmaty::{Board, Color, Piece, Role, Square};

#[derive(Clone, Copy, Debug)]
struct V3(f64, f64, f64);
impl V3 {
    fn add(self, o: V3) -> V3 {
        V3(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
    fn sub(self, o: V3) -> V3 {
        V3(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
    fn mul(self, k: f64) -> V3 {
        V3(self.0 * k, self.1 * k, self.2 * k)
    }
    fn dot(self, o: V3) -> f64 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    fn cross(self, o: V3) -> V3 {
        V3(self.1 * o.2 - self.2 * o.1, self.2 * o.0 - self.0 * o.2, self.0 * o.1 - self.1 * o.0)
    }
    fn norm(self) -> V3 {
        self.mul(1.0 / self.dot(self).sqrt().max(1e-9))
    }
    fn get(self, i: usize) -> f64 {
        [self.0, self.1, self.2][i]
    }
}

const DIST: f64 = 18.0; // from the camera to the centre of the board
const RIM: f64 = 0.6; // the frame around the squares
const DEPTH: f64 = 0.35; // the slab's thickness
const CENTER: V3 = V3(4.0, 0.0, 4.0);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera {
    pub yaw: f64,   // degrees; 0 looks from white's side
    pub pitch: f64, // degrees above the board
    pub zoom: f64,  // 1 fits the board; more comes closer
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look3 {
    Color,
    Ascii,
}

fn basis(yaw: f64, pitch: f64) -> (V3, V3, V3, V3) {
    let (t, p) = (yaw.to_radians(), pitch.to_radians());
    let c = V3(4.0 - DIST * p.cos() * t.sin(), DIST * p.sin(), 4.0 - DIST * p.cos() * t.cos());
    let fwd = CENTER.sub(c).norm();
    let right = V3(0.0, 1.0, 0.0).cross(fwd).norm();
    let up = fwd.cross(right);
    (c, right, up, fwd)
}

// Where the camera is and how it maps the world onto the screen: x in cells, y in half cells (square pixels).
#[derive(Clone, Copy, Debug)]
pub struct Proj {
    c: V3,
    right: V3,
    up: V3,
    fwd: V3,
    k: f64,
    cx: f64,
    cy: f64,
    pitch: f64,
}

impl Proj {
    // Fits the board in w cells by h2 half cells, at the same size whichever way it is turned.
    pub fn new(cam: Camera, w: usize, h2: usize) -> Proj {
        let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        let mut points = vec![];
        for (x, z) in [(-RIM, -RIM), (8.0 + RIM, -RIM), (-RIM, 8.0 + RIM), (8.0 + RIM, 8.0 + RIM)] {
            points.push(V3(x, 0.0, z));
            points.push(V3(x, -DEPTH, z));
        }
        for (x, z) in [(0.5, 0.5), (7.5, 0.5), (0.5, 7.5), (7.5, 7.5)] {
            points.push(V3(x, 1.05, z));
        }
        // fitted from the four sides: the same size as it turns, the corners may peek out on a diagonal
        for s in 0..4 {
            let (c, right, up, fwd) = basis(s as f64 * 90.0, cam.pitch);
            for p in &points {
                let v = p.sub(c);
                let z = v.dot(fwd);
                if z > 0.1 {
                    let (x, y) = (v.dot(right) / z, v.dot(up) / z);
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
            }
        }
        let k = ((w as f64 - 2.0) / (x1 - x0)).min((h2 as f64 - 2.0) / (y1 - y0)).max(1.0) * cam.zoom;
        let (c, right, up, fwd) = basis(cam.yaw, cam.pitch);
        Proj { c, right, up, fwd, k, cx: w as f64 / 2.0 - k * (x0 + x1) / 2.0, cy: h2 as f64 / 2.0 + k * (y0 + y1) / 2.0, pitch: cam.pitch }
    }
    fn project(&self, p: V3) -> Option<(f64, f64, f64)> {
        let v = p.sub(self.c);
        let z = v.dot(self.fwd);
        (z > 0.1).then(|| (self.cx + self.k * v.dot(self.right) / z, self.cy - self.k * v.dot(self.up) / z, z))
    }
    fn ray(&self, sx: f64, sy: f64) -> V3 {
        self.fwd.add(self.right.mul((sx - self.cx) / self.k)).add(self.up.mul(-(sy - self.cy) / self.k))
    }
    // Where a ray from the camera meets the slab, and which face: 0 the top, 1–4 the sides, 5 the bottom.
    fn hit(&self, d: V3) -> Option<(V3, usize)> {
        let (lo, hi) = (V3(-RIM, -DEPTH, -RIM), V3(8.0 + RIM, 0.0, 8.0 + RIM));
        let (mut tmin, mut tmax, mut face) = (f64::MIN, f64::MAX, 0);
        for i in 0..3 {
            let (o, di) = (self.c.get(i), d.get(i));
            if di.abs() < 1e-9 {
                if o < lo.get(i) || o > hi.get(i) {
                    return None;
                }
                continue;
            }
            let (t1, t2) = ((lo.get(i) - o) / di, (hi.get(i) - o) / di);
            let (near, far, high) = if t1 < t2 { (t1, t2, false) } else { (t2, t1, true) };
            if near > tmin {
                tmin = near;
                face = match (i, high) {
                    (1, true) => 0,
                    (1, false) => 5,
                    (0, false) => 1,
                    (0, true) => 2,
                    (2, false) => 3,
                    _ => 4,
                };
            }
            tmax = tmax.min(far);
        }
        (tmin <= tmax && tmax > 0.0).then(|| (self.c.add(d.mul(tmin)), face))
    }
    // The square under the cell (x, y) of the view, for the mouse.
    #[cfg(test)]
    pub fn pick(&self, x: usize, y: usize) -> Option<Square> {
        self.pick_at(x as f64 + 0.5, 2.0 * y as f64 + 1.0)
    }
    // The square under a point of the view, in its own units (half cells, or pixels for an image).
    pub fn pick_at(&self, sx: f64, sy: f64) -> Option<Square> {
        let (p, face) = self.hit(self.ray(sx, sy))?;
        (face == 0 && (0.0..8.0).contains(&p.0) && (0.0..8.0).contains(&p.2)).then(|| Square::new((p.2 as u32) * 8 + p.0 as u32))
    }
    // The direction on the board that goes up the screen and the one that goes right, snapped to files and ranks.
    pub fn arrows(cam: Camera) -> ((i32, i32), (i32, i32)) {
        let t = cam.yaw.to_radians();
        let snap = |x: f64, z: f64| if x.abs() > z.abs() { (x.signum() as i32, 0) } else { (0, z.signum() as i32) };
        (snap(t.sin(), t.cos()), snap(t.cos(), -t.sin()))
    }
}

fn wood(theme: &Theme) -> Rgb {
    mix(theme.dark, [70, 46, 28], 0.65)
}
fn shade(c: Rgb, face: usize) -> Rgb {
    let light = match face {
        1 => 0.55,
        2 => 0.7,
        3 => 0.45,
        4 => 0.8,
        _ => 0.35,
    };
    mix([0, 0, 0], c, light)
}

// A square's colour at a point of it (lx, lz from its centre), with what is marked on it.
fn square_color(sq: Square, lx: f64, lz: f64, board: &Board, marks: &Marks, theme: &Theme, accent: Rgb) -> Rgb {
    let light = (sq.file() as usize + sq.rank() as usize) % 2 == 1;
    let mut c = if light { theme.light } else { theme.dark };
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
        c = mix(c, accent, 0.7);
    } else if marks.cursor == Some(sq) {
        c = mix(c, accent, 0.45);
    }
    if marks.targets.contains(&sq) {
        let ring = lx.abs().max(lz.abs()) > 0.38;
        let dot = (lx * lx + lz * lz).sqrt() < 0.15;
        if (board.piece_at(sq).is_some() && ring) || (board.piece_at(sq).is_none() && dot) {
            c = mix(c, [0, 0, 0], 0.32);
        }
    }
    c
}


fn center_of(sq: Square) -> V3 {
    V3(sq.file() as u32 as f64 + 0.5, 0.0, sq.rank() as u32 as f64 + 0.5)
}

// Where every piece stands, with the move being shown in flight: the piece lifted along its way (a knight higher), the
// rook gliding when castling, and what it takes still there until it is about to land.
fn placed(scene: &Scene) -> Vec<(V3, Piece)> {
    let mut out = vec![];
    let along = |from: Square, to: Square, e: f64| center_of(from).add(center_of(to).sub(center_of(from)).mul(e));
    if let Some((sq, p)) = scene.hide.and_then(|m| m.taken) {
        out.push((center_of(sq), p));
    }
    for sq in Square::ALL {
        let Some(p) = scene.board.piece_at(sq) else { continue };
        if scene.hide.is_some_and(|m| m.to == sq || m.rook.is_some_and(|r| r.1 == sq)) {
            continue;
        }
        let mut at = center_of(sq);
        if let Some(a) = scene.slide {
            if a.m.to == sq {
                at = along(a.m.from, a.m.to, a.ease());
                at.1 = a.lift() * if p.role == Role::Knight { 0.7 } else { 0.35 };
            } else if let Some((rf, rt)) = a.m.rook.filter(|r| r.1 == sq) {
                at = along(rf, rt, a.ease());
                at.1 = a.lift() * 0.15;
            }
        }
        out.push((at, p));
    }
    if let Some((sq, p)) = scene.slide.and_then(|a| a.m.taken.filter(|_| a.t < 0.7)) {
        out.push((center_of(sq), p));
    }
    out
}

// Little ASCII figures: 5×4 when near, 3×2 with the piece's letter when far.
fn figure(role: Role) -> [&'static str; 4] {
    match role {
        Role::King => [" _+_ ", " \\ / ", " ) ( ", "/___\\"],
        Role::Queen => ["\\^^^/", " ) ( ", " ) ( ", "/___\\"],
        Role::Rook => ["|'|'|", " | | ", " | | ", "/___\\"],
        Role::Bishop => [" (/) ", " ) ( ", " ) ( ", "/___\\"],
        Role::Knight => ["  _  ", " / o)", " \\ ( ", "/___\\"],
        Role::Pawn => ["     ", "  _  ", " ( ) ", " /_\\ "],
    }
}

type Cell = Option<(char, Rgb, Option<Rgb>)>;

pub struct Scene<'a> {
    pub board: &'a Board,
    pub marks: &'a Marks,
    pub theme: &'a Theme,
    pub accent: Rgb,
    pub look: Look3,
    pub slide: Option<Anim>,
    pub hide: Option<crate::board::Motion>, // a move flying over the picture as sprites: its pieces left out
    pub letter: &'a dyn Fn(Role) -> char,
    pub label: Rgb,
}

pub fn draw(scene: &Scene, proj: &Proj, w: usize, h: usize) -> Vec<String> {
    let h2 = h * 2;
    let mut px: Vec<Option<Rgb>> = vec![None; w * h2];
    let mut text: Vec<Cell> = vec![None; w * h];
    let wood = wood(scene.theme);

    // the board, ray cast: per half cell in color, per cell in ascii
    let surface = |sx: f64, sy: f64| -> Option<(Rgb, usize, Option<(Square, f64, f64)>)> {
        let (p, face) = proj.hit(proj.ray(sx, sy))?;
        if face == 0 {
            if (0.0..8.0).contains(&p.0) && (0.0..8.0).contains(&p.2) {
                let sq = Square::new((p.2 as u32) * 8 + p.0 as u32);
                let (lx, lz) = (p.0.fract() - 0.5, p.2.fract() - 0.5);
                return Some((square_color(sq, lx, lz, scene.board, scene.marks, scene.theme, scene.accent), 0, Some((sq, lx, lz))));
            }
            return Some((wood, 0, None));
        }
        Some((shade(wood, face), face, None))
    };
    match scene.look {
        Look3::Color => {
            // two rays per pixel, one above the other, averaged: edges across the screen blend instead of stepping.
            // Not across: a cell is narrow and tall, and blending there leaves a seam down every file
            const OFFSETS: [(f64, f64); 2] = [(0.5, 0.25), (0.5, 0.75)];
            for y in 0..h2 {
                for x in 0..w {
                    let hits: Vec<Rgb> = OFFSETS.iter().filter_map(|(dx, dy)| surface(x as f64 + dx, y as f64 + dy).map(|s| s.0)).collect();
                    px[y * w + x] = (!hits.is_empty()).then(|| {
                        let n = hits.len() as u32;
                        std::array::from_fn(|i| (hits.iter().map(|c| c[i] as u32).sum::<u32>() / n) as u8)
                    });
                }
            }
        }
        Look3::Ascii => {
            for y in 0..h {
                for x in 0..w {
                    text[y * w + x] = surface(x as f64 + 0.5, 2.0 * y as f64 + 1.0).map(|(c, face, sq)| match (face, sq) {
                        (0, Some((s, lx, lz))) => {
                            let light = (s.file() as usize + s.rank() as usize) % 2 == 1;
                            let target = scene.marks.targets.contains(&s) && (lx * lx + lz * lz).sqrt() < 0.2;
                            let ch = if target { 'o' } else if scene.marks.cursor == Some(s) && lx.abs().max(lz.abs()) > 0.3 { '+' } else if light { '.' } else { ':' };
                            let base = if light { scene.theme.light } else { scene.theme.dark };
                            // what is marked shows in the colour of the characters
                            let marked = c != square_color(s, 0.0, 0.0, &Board::empty(), &Marks::default(), scene.theme, scene.accent);
                            (ch, if target { scene.accent } else if marked { c } else { base }, None)
                        }
                        (0, None) => ('=', mix(wood, [255, 255, 255], 0.25), None),
                        _ => ('#', c, None),
                    });
                }
            }
        }
    }

    // the coordinates, on the frame
    let put = |x: f64, y: f64, c: char, fg: Rgb, text: &mut Vec<Cell>| {
        let (cx, cy) = (x.floor(), (y / 2.0).floor());
        if cx >= 0.0 && cy >= 0.0 && (cx as usize) < w && (cy as usize) < h {
            text[cy as usize * w + cx as usize] = Some((c, fg, None));
        }
    };
    for i in 0..8 {
        let f = i as f64 + 0.5;
        for (p, c) in [(V3(f, 0.0, -RIM / 2.0), (b'a' + i) as char), (V3(f, 0.0, 8.0 + RIM / 2.0), (b'a' + i) as char), (V3(-RIM / 2.0, 0.0, f), (b'1' + i) as char), (V3(8.0 + RIM / 2.0, 0.0, f), (b'1' + i) as char)] {
            if let Some((x, y, z)) = proj.project(p) {
                if proj.k * RIM / z >= 1.4 {
                    put(x, y, c, scene.label, &mut text);
                }
            }
        }
    }

    // the pieces, far to near
    let mut pieces = placed(scene);
    let depth = |p: V3| p.sub(proj.c).dot(proj.fwd);
    pieces.sort_by(|a, b| depth(b.0).total_cmp(&depth(a.0)));
    for (at, piece) in pieces {
        let Some((sx, sy, z)) = proj.project(at) else { continue };
        let floor_y = proj.project(V3(at.0, 0.0, at.2)).map_or(sy, |p| p.1);
        let size = proj.k / z; // one square, in half cells, at that depth
        let (body, line) = piece_colors(piece.color);
        match scene.look {
            Look3::Color => {
                // a shadow on the board, flattened by the angle
                let (rx, ry) = (size * 0.34, size * 0.34 * proj.pitch.to_radians().sin());
                for y in (floor_y - ry).floor() as i64..=(floor_y + ry).ceil() as i64 {
                    for x in (sx - rx).floor() as i64..=(sx + rx).ceil() as i64 {
                        let (dx, dy) = ((x as f64 + 0.5 - sx) / rx, (y as f64 + 0.5 - floor_y) / ry.max(0.5));
                        if dx * dx + dy * dy <= 1.0 && x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h2 {
                            if let Some(c) = &mut px[y as usize * w + x as usize] {
                                *c = mix(*c, [0, 0, 0], 0.35);
                            }
                        }
                    }
                }
                let n = (size * 0.86).round() as usize;
                if n < 6 {
                    put(sx, sy - 1.0, (scene.letter)(piece.role), line, &mut text);
                    let i = ((sy - 1.0) / 2.0).floor() as usize * w + sx.floor() as usize;
                    if let Some(Some(c)) = text.get_mut(i) {
                        c.2 = Some(body);
                    }
                    continue;
                }
                let shape = crate::pieces::raster(piece.role, n);
                let white = piece.color == Color::White;
                let left = (sx - n as f64 / 2.0).round() as i64;
                let top = (sy + n as f64 * 0.12).round() as i64 - n as i64;
                for v in 0..n {
                    for u in 0..n {
                        let (x, y) = (left + u as i64, top + v as i64);
                        if x < 0 || y < 0 || x as usize >= w || y as usize >= h2 {
                            continue;
                        }
                        if let Some(c) = crate::pieces::shade(shape[v * n + u], white) {
                            px[y as usize * w + x as usize] = Some(c);
                        }
                    }
                }
            }
            Look3::Ascii => {
                let rows_tall = size / 2.0;
                // filled with the piece's colour, the lines in a contrasting ink
                let (ink, fill): (Rgb, Rgb) = match piece.color {
                    Color::White => ([30, 30, 30], body),
                    Color::Black => ([205, 205, 210], body),
                };
                let art: Vec<String> = if rows_tall >= 3.6 {
                    figure(piece.role).iter().map(|s| s.to_string()).collect()
                } else if rows_tall >= 1.6 {
                    vec![format!(" {} ", (scene.letter)(piece.role)), "/_\\".into()]
                } else {
                    vec![(scene.letter)(piece.role).to_string()]
                };
                let bottom_row = ((sy + size * 0.12) / 2.0).floor() as i64;
                let top_row = bottom_row - art.len() as i64 + 1;
                for (i, row) in art.iter().enumerate() {
                    let chars: Vec<char> = row.chars().collect();
                    let first = chars.iter().position(|c| *c != ' ');
                    let last = chars.iter().rposition(|c| *c != ' ');
                    let (Some(first), Some(last)) = (first, last) else { continue };
                    let left = (sx - chars.len() as f64 / 2.0).round() as i64;
                    let y = top_row + i as i64;
                    for (j, ch) in chars.iter().enumerate().take(last + 1).skip(first) {
                        let x = left + j as i64;
                        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                            text[y as usize * w + x as usize] = Some((*ch, ink, Some(fill)));
                        }
                    }
                }
            }
        }
    }

    // every cell: text over the pixels, or two pixels as a half block
    let mut rows = Vec::with_capacity(h);
    for y in 0..h {
        let mut out = String::new();
        let (mut fg, mut bg): (Option<Rgb>, Option<Option<Rgb>>) = (None, None);
        let set = |out: &mut String, f: Option<Rgb>, b: Option<Rgb>, fg: &mut Option<Rgb>, bg: &mut Option<Option<Rgb>>| {
            if *bg != Some(b) {
                match b {
                    Some(c) => *out += &bgc(c),
                    None => *out += "\x1b[49m",
                }
                *bg = Some(b);
            }
            if let Some(f) = f {
                if *fg != Some(f) {
                    *out += &fgc(f);
                    *fg = Some(f);
                }
            }
        };
        for x in 0..w {
            let (top, bottom) = match scene.look {
                Look3::Color => (px[2 * y * w + x], px[(2 * y + 1) * w + x]),
                Look3::Ascii => (None, None),
            };
            if let Some((ch, f, b)) = text[y * w + x] {
                set(&mut out, Some(f), b.or(bottom).or(top), &mut fg, &mut bg);
                out.push(ch);
                continue;
            }
            match (top, bottom) {
                (None, None) => {
                    set(&mut out, None, None, &mut fg, &mut bg);
                    out.push(' ');
                }
                (Some(t), Some(b)) if t == b => {
                    set(&mut out, None, Some(b), &mut fg, &mut bg);
                    out.push(' ');
                }
                (Some(t), b) => {
                    set(&mut out, Some(t), b, &mut fg, &mut bg);
                    out.push('▀');
                }
                (None, Some(b)) => {
                    set(&mut out, Some(b), None, &mut fg, &mut bg);
                    out.push('▄');
                }
            }
        }
        out += RESET;
        rows.push(out);
    }
    rows
}

// The same scene as a small image, w×h pixels, to be scaled up in blocks: one ray per pixel, the far end a little
// darker, the pieces as their sprites with a shadow of whole pixels.
pub fn draw_image(scene: &Scene, proj: &Proj, w: usize, h: usize) -> crate::image::Img {
    let mut img = crate::image::Img::new(w, h);
    let wood = wood(scene.theme);
    for y in 0..h {
        for x in 0..w {
            let Some((p, face)) = proj.hit(proj.ray(x as f64 + 0.5, y as f64 + 0.5)) else { continue };
            let mut c = if face == 0 {
                if (0.0..8.0).contains(&p.0) && (0.0..8.0).contains(&p.2) {
                    let sq = Square::new((p.2 as u32) * 8 + p.0 as u32);
                    square_color(sq, p.0.fract() - 0.5, p.2.fract() - 0.5, scene.board, scene.marks, scene.theme, scene.accent)
                } else {
                    wood
                }
            } else {
                shade(wood, face)
            };
            // further is a little darker, in steps
            let depth = ((p.sub(proj.c).dot(proj.fwd) - (DIST - 6.0)) / 12.0).clamp(0.0, 1.0);
            c = mix(c, [0, 0, 0], (depth * 4.0).round() / 4.0 * 0.22);
            img.set(x as i64, y as i64, c);
        }
    }
    let mut pieces = placed(scene);
    let depth = |p: V3| p.sub(proj.c).dot(proj.fwd);
    pieces.sort_by(|a, b| depth(b.0).total_cmp(&depth(a.0)));
    for (at, piece) in pieces {
        let Some((sx, sy, z)) = proj.project(at) else { continue };
        let floor_y = proj.project(V3(at.0, 0.0, at.2)).map_or(sy, |p| p.1);
        let n = (proj.k / z * 0.92).round().max(4.0) as usize;
        // a shadow of whole pixels, flattened by the angle
        let rx = n as f64 * 0.34;
        let ry = (rx * proj.pitch.to_radians().sin()).max(1.0);
        for y in (floor_y - ry).floor() as i64..=(floor_y + ry).ceil() as i64 {
            for x in (sx - rx).floor() as i64..=(sx + rx).ceil() as i64 {
                let (dx, dy) = ((x as f64 + 0.5 - sx) / rx, (y as f64 + 0.5 - floor_y) / ry);
                if dx * dx + dy * dy <= 1.0 {
                    img.tint(x, y, [0, 0, 0], 0.3);
                }
            }
        }
        let left = (sx - n as f64 / 2.0).round() as i64;
        let top = (sy + n as f64 * 0.1).round() as i64 - n as i64;
        img.piece(piece.role, piece.color == Color::White, left, top, n);
    }
    img
}

// The pieces of a move in flight, where the picture would draw them: placement id, piece, top-left and side, in the
// picture's pixels. Lifted along the way as `placed` does.
pub fn flying(board: &Board, a: Anim, proj: &Proj) -> Vec<(u32, Piece, f64, f64, usize)> {
    let along = |from: Square, to: Square, e: f64| center_of(from).add(center_of(to).sub(center_of(from)).mul(e));
    let mut out = vec![];
    let mut put = |pid: u32, p: Piece, at: V3| {
        if let Some((sx, sy, z)) = proj.project(at) {
            let n = (proj.k / z * 0.92).round().max(4.0) as usize;
            out.push((pid, p, sx - n as f64 / 2.0, sy + n as f64 * 0.1 - n as f64, n));
        }
    };
    if let Some(p) = board.piece_at(a.m.to) {
        let mut at = along(a.m.from, a.m.to, a.ease());
        at.1 = a.lift() * if p.role == Role::Knight { 0.7 } else { 0.35 };
        put(1, p, at);
    }
    if let Some((rf, rt)) = a.m.rook {
        if let Some(p) = board.piece_at(rt) {
            let mut at = along(rf, rt, a.ease());
            at.1 = a.lift() * 0.15;
            put(2, p, at);
        }
    }
    out
}

// Where the frame's letters and numbers fall, in cells of a view cols×rows over an image w×h pixels; only where the
// frame is wide enough to hold them.
pub fn labels(proj: &Proj, w: usize, h: usize, cols: usize, rows: usize) -> Vec<(usize, usize, char)> {
    let (cw, ch) = (w as f64 / cols as f64, h as f64 / rows as f64);
    let mut out = vec![];
    for i in 0..8u8 {
        let f = i as f64 + 0.5;
        for (p, c) in [(V3(f, 0.0, -RIM / 2.0), (b'a' + i) as char), (V3(f, 0.0, 8.0 + RIM / 2.0), (b'a' + i) as char), (V3(-RIM / 2.0, 0.0, f), (b'1' + i) as char), (V3(8.0 + RIM / 2.0, 0.0, f), (b'1' + i) as char)] {
            if let Some((x, y, z)) = proj.project(p) {
                let (cx, cy) = ((x / cw).floor(), (y / ch).floor());
                if proj.k * RIM / z >= ch * 0.8 && cx >= 0.0 && cy >= 0.0 && (cx as usize) < cols && (cy as usize) < rows {
                    out.push((cx as usize, cy as usize, c));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::theme;
    use crate::ui::{plain, width};

    #[test]
    fn every_angle_fills_its_area_exactly() {
        let board = Board::default();
        let marks = Marks { cursor: Some(Square::E2), targets: vec![Square::E3, Square::E4], ..Default::default() };
        let t = theme("verde");
        let letter = |r: Role| r.upper_char();
        for look in [Look3::Color, Look3::Ascii] {
            for yaw in [0.0, 37.0, 90.0, 180.0, 300.0] {
                for (w, h) in [(80, 30), (40, 14), (150, 50)] {
                    let scene = Scene { board: &board, marks: &marks, theme: &t, accent: [200, 100, 50], look, slide: Some(Anim { m: crate::board::Motion { from: Square::G1, to: Square::F3, rook: None, taken: None }, t: 0.5 }), hide: None, letter: &letter, label: [128; 3] };
                    let proj = Proj::new(Camera { yaw, pitch: 50.0, zoom: 1.0 }, w, h * 2);
                    let rows = draw(&scene, &proj, w, h);
                    assert_eq!(rows.len(), h);
                    assert!(rows.iter().all(|r| width(&plain(r)) == w), "{look:?} {yaw} {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn clicks_and_arrows_follow_the_camera() {
        let proj = Proj::new(Camera { yaw: 0.0, pitch: 60.0, zoom: 1.0 }, 100, 80);
        // higher on the screen is further up the board; the middle of the view is on it
        let rank = |y| proj.pick(50, y).map(|s| s.rank() as u32);
        assert!(rank(20).is_some());
        assert!(rank(10).unwrap() > rank(26).unwrap(), "{:?} {:?}", rank(10), rank(26));
        // from white's side up is towards rank 8; from black's, towards rank 1
        assert_eq!(Proj::arrows(Camera { yaw: 0.0, pitch: 50.0, zoom: 1.0 }), ((0, 1), (1, 0)));
        assert_eq!(Proj::arrows(Camera { yaw: 180.0, pitch: 50.0, zoom: 1.0 }), ((0, -1), (-1, 0)));
    }
}
