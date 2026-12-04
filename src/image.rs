// The board as a real image, through the kitty graphics protocol (Ghostty, kitty, WezTerm), in pixel art: drawn at
// its own small resolution (16 pixels a square), then every pixel made a square block by a whole factor, so it is
// crisp at any size. Encoded as PNG and placed under the text, below the cells' backgrounds, so modals and help
// still cover it. Other terminals keep the board in text.
use crate::board::{Anim, Marks, Motion, Theme};
use crate::ui::{mix, Rgb, PREMOVE, RED, YELLOW};
use base64::Engine;
use shakmaty::{Board, Color, Piece, Role, Square};
use std::io::Write;

pub fn supported() -> bool {
    let var = |k| std::env::var(k).unwrap_or_default().to_lowercase();
    let (program, term) = (var("TERM_PROGRAM"), var("TERM"));
    std::env::var_os("KITTY_WINDOW_ID").is_some_and(|v| !v.is_empty()) || program.contains("ghostty") || program.contains("wezterm") || term.contains("kitty") || term.contains("ghostty")
}

pub const CLEAR: &str = "\x1b_Ga=d,d=A,q=2\x1b\\";
pub fn delete(id: u32) -> String {
    format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\")
}
// A new picture of the board goes in two steps, a frame apart: first its data, not shown, so the terminal can decode
// it at its own pace; then, once it surely has, it is put on screen in the same instant the old one goes. Never two
// pictures at once (no ghost of the last frame through the new one's transparent corners), never none (no blink).
pub fn transmit(png: &[u8], id: u32) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let mut s = String::new();
    let chunks: Vec<&[u8]> = b64.as_bytes().chunks(4096).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let head = if i == 0 { format!("a=t,f=100,i={id},") } else { String::new() };
        let more = u8::from(i + 1 < chunks.len());
        s.push_str(&format!("\x1b_G{head}q=2,m={more};{}\x1b\\", String::from_utf8_lossy(chunk)));
    }
    s
}
// Shows an image already sent at 1-indexed row/col over cols×rows cells, under the cells' backgrounds, so text and
// modals stay on top.
// A newer picture goes above the one before it (z rises with the id, all of them under the cells' backgrounds).
pub fn show(id: u32, row: usize, col: usize, cols: usize, rows: usize) -> String {
    let z = -1_073_742_826 + (id % 1000) as i64;
    format!("\x1b[{row};{col}H\x1b_Ga=p,i={id},c={cols},r={rows},C=1,z={z},q=2\x1b\\")
}

// A picture sent and waiting to be shown on the next frame.
#[derive(Clone, Copy, Debug)]
pub struct Pending {
    pub key: u64,
    pub opaque: bool, // covers all its cells: the one before it can stay under it a moment
    pub still: bool,  // the board under a move in flight: the sprites stay while it is shown
    pub id: u32,
    pub row: usize,
    pub col: usize,
    pub cols: usize,
    pub rows: usize,
}

// RGBA, transparent where nothing is drawn.
pub struct Img {
    pub w: usize,
    pub h: usize,
    px: Vec<[u8; 4]>,
}

impl Img {
    pub fn new(w: usize, h: usize) -> Img {
        Img { w, h, px: vec![[0; 4]; w * h] }
    }
    pub fn set(&mut self, x: i64, y: i64, c: Rgb) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            self.px[y as usize * self.w + x as usize] = [c[0], c[1], c[2], 255];
        }
    }
    pub fn get(&self, x: i64, y: i64) -> Option<Rgb> {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return None;
        }
        let p = self.px[y as usize * self.w + x as usize];
        (p[3] > 0).then_some([p[0], p[1], p[2]])
    }
    // Darkens (or tints) a pixel already drawn; nothing where there is nothing.
    pub fn tint(&mut self, x: i64, y: i64, c: Rgb, t: f64) {
        if let Some(old) = self.get(x, y) {
            self.set(x, y, mix(old, c, t));
        }
    }
    // A piece n pixels square, its top-left at (x, y): the sprite with each pixel repeated to fill it.
    pub fn piece(&mut self, role: Role, white: bool, x: i64, y: i64, n: usize) {
        self.piece_dither(role, white, x, y, n, false);
    }
    // The same, every other pixel only when it is fading out.
    pub fn piece_dither(&mut self, role: Role, white: bool, x: i64, y: i64, n: usize, fading: bool) {
        let px = crate::pieces::raster(role, n);
        for (i, p) in px.iter().enumerate() {
            let (dx, dy) = ((i % n) as i64, (i / n) as i64);
            if fading && (dx + dy) % 2 == 1 {
                continue;
            }
            if let Some(c) = crate::pieces::shade(*p, white) {
                self.set(x + dx, y + dy, c);
            }
        }
    }
    // Each pixel as an s×s block, centred in w×h.
    // Scaled up s times in blocks, centred in w×h; what is left at the edges stays empty.
    pub fn upscale(&self, s: usize, w: usize, h: usize) -> Img {
        let mut out = Img::new(w, h);
        let (ox, oy) = ((w.saturating_sub(self.w * s)) / 2, (h.saturating_sub(self.h * s)) / 2);
        for y in 0..(self.h * s).min(h) {
            for x in 0..(self.w * s).min(w) {
                out.px[(y + oy) * w + x + ox] = self.px[(y / s) * self.w + x / s];
            }
        }
        out
    }

    // Fills what is empty with a backdrop from `top` to `bottom`, in a few bands (as pixel art would), so the picture
    // covers every cell it is over and the one before it can stay under it a moment without showing through.
    pub fn backdrop(&mut self, top: Rgb, bottom: Rgb) {
        const BANDS: usize = 7;
        for y in 0..self.h {
            let band = (y * BANDS / self.h.max(1)) as f64 / (BANDS - 1) as f64;
            let c = mix(top, bottom, band);
            for x in 0..self.w {
                let p = &mut self.px[y * self.w + x];
                if p[3] == 0 {
                    *p = [c[0], c[1], c[2], 255];
                }
            }
        }
    }

    // The 8×8 board drawn small (squares of `sq` pixels) laid out over exactly w×h: square i starts where the i-th
    // eighth does, so it lines up with the cells, and inside it the pixels are whole blocks, the same size in every
    // square, centred (the square's edge pixels fill what is left).
    pub fn fit_squares(&self, sq: usize, w: usize, h: usize) -> Img {
        let mut out = Img::new(w, h);
        let (kx, ky) = (((w / 8) / sq).max(1), ((h / 8) / sq).max(1));
        let k = kx.min(ky);
        let axis = |v: usize, n: usize| -> usize {
            let i = (v * 8 / n).min(7);
            let (a, b) = ((i * n).div_ceil(8), ((i + 1) * n).div_ceil(8));
            let pad = (b - a).saturating_sub(k * sq) / 2;
            let local = (v - a).saturating_sub(pad) / k;
            i * sq + local.min(sq - 1)
        };
        let xs: Vec<usize> = (0..w).map(|x| axis(x, w)).collect();
        for y in 0..h {
            let sy = axis(y, h);
            for (x, sx) in xs.iter().enumerate() {
                out.px[y * w + x] = self.px[sy * self.w + sx];
            }
        }
        out
    }

    pub fn png(&self) -> Vec<u8> {
        let mut raw = Vec::with_capacity((self.w * 4 + 1) * self.h);
        for y in 0..self.h {
            raw.push(0);
            for p in &self.px[y * self.w..(y + 1) * self.w] {
                raw.extend(p);
            }
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let _ = z.write_all(&raw);
        let data = z.finish().unwrap_or_default();
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], body: &[u8]| {
            out.extend((body.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend(kind);
            out.extend(body);
            let crc = crc32(&out[start..]);
            out.extend(crc.to_be_bytes());
        };
        let mut head = vec![];
        head.extend((self.w as u32).to_be_bytes());
        head.extend((self.h as u32).to_be_bytes());
        head.extend([8, 6, 0, 0, 0]); // 8 bits, RGBA
        chunk(b"IHDR", &head);
        chunk(b"IDAT", &data);
        chunk(b"IEND", &[]);
        out
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

// The flat board for a box of w×h pixels: drawn at 16 pixels a square (8 when the box is small), then scaled up by
// the largest whole factor that fits.
pub fn board(board: &Board, white_bottom: bool, marks: &Marks, theme: &Theme, accent: Rgb, w: usize, h: usize, slide: Option<Anim>) -> Img {
    let side = w.min(h);
    let sq = if side >= 256 { 16 } else { 8 };
    small_board(board, white_bottom, marks, theme, accent, sq, slide, None).fit_squares(sq, w, h)
}

// The board while a move flies over it as sprites: without the pieces in flight, with what they take still there.
pub fn board_still(board: &Board, white_bottom: bool, marks: &Marks, theme: &Theme, accent: Rgb, w: usize, h: usize, m: Motion) -> Img {
    let side = w.min(h);
    let sq = if side >= 256 { 16 } else { 8 };
    small_board(board, white_bottom, marks, theme, accent, sq, None, Some(m)).fit_squares(sq, w, h)
}

// One piece as an image w×h: its n×n pixel art, each pixel k×k, at the top-left; the rest empty.
pub fn sprite_art(role: Role, white: bool, n: usize, k: usize, w: usize, h: usize) -> Img {
    let mut art = Img::new(n, n);
    art.piece(role, white, 0, 0, n);
    let mut out = Img::new(w, h);
    for y in 0..(n * k).min(h) {
        for x in 0..(n * k).min(w) {
            out.px[y * w + x] = art.px[(y / k) * n + x / k];
        }
    }
    out
}

// Puts (or moves) placement `pid` of image `id` at a cell plus a pixel offset inside it, over cols×rows cells. The
// same id and pid again moves it: nothing is sent but where. Above every board picture, under the text.
pub fn place(id: u32, pid: u32, row: usize, col: usize, x: usize, y: usize, cols: usize, rows: usize) -> String {
    format!("\x1b[{row};{col}H\x1b_Ga=p,i={id},p={pid},X={x},Y={y},c={cols},r={rows},C=1,z=-1073741825,q=2\x1b\\")
}
// Takes a placement away, keeping its image for the next time.
pub fn unplace(id: u32, pid: u32) -> String {
    format!("\x1b_Ga=d,d=i,i={id},p={pid},q=2\x1b\\")
}

fn small_board(board: &Board, white_bottom: bool, marks: &Marks, theme: &Theme, accent: Rgb, sq: usize, slide: Option<Anim>, hide: Option<Motion>) -> Img {
    let n = 8 * sq;
    let mut img = Img::new(n, n);
    let s = sq as i64;
    let at = |q: Square| -> (i64, i64) {
        let (f, r) = (q.file() as i64, q.rank() as i64);
        if white_bottom { (f * s, (7 - r) * s) } else { ((7 - f) * s, r * s) }
    };
    let mid = (s - 1) as f64 / 2.0;
    for q in Square::ALL {
        let (x0, y0) = at(q);
        let light = (q.file() as usize + q.rank() as usize) % 2 == 1;
        let mut c = if light { theme.light } else { theme.dark };
        if marks.last.is_some_and(|(a, b)| a == q || b == q) {
            c = mix(c, YELLOW, 0.42);
        }
        if marks.premove.is_some_and(|(a, b)| a == q || b == q) {
            c = mix(c, PREMOVE, 0.55);
        }
        if marks.selected == Some(q) || marks.sources.contains(&q) {
            c = mix(c, accent, 0.6);
        }
        let target = marks.targets.contains(&q);
        let occupied = board.piece_at(q).is_some();
        for y in 0..s {
            for x in 0..s {
                let mut p = c;
                let d = ((x as f64 - mid).powi(2) + (y as f64 - mid).powi(2)).sqrt() / (s as f64 / 2.0);
                // a check glows red in bands, as pixel art would draw a gradient
                if marks.check == Some(q) {
                    p = mix(p, RED, if d < 0.45 { 0.8 } else if d < 0.75 { 0.55 } else if d < 1.0 { 0.3 } else { 0.12 });
                }
                if target {
                    let corner = x.min(s - 1 - x) + y.min(s - 1 - y) < s / 4;
                    if (occupied && corner) || (!occupied && d < 0.3) {
                        p = mix(p, [0, 0, 0], 0.3);
                    }
                }
                // the cursor: a frame one pixel wide
                if marks.cursor == Some(q) && (x == 0 || y == 0 || x == s - 1 || y == s - 1) {
                    p = mix(c, accent, 0.9);
                }
                img.set(x0 + x, y0 + y, p);
            }
        }
    }
    // pieces: what the move takes until it is about to land (fading in a dither), the still ones, then the rook and the
    // moving piece, lifted along their way over their shadows
    let lerp = |a: (i64, i64), b: (i64, i64), e: f64| (a.0 + ((b.0 - a.0) as f64 * e).round() as i64, a.1 + ((b.1 - a.1) as f64 * e).round() as i64);
    let mut draw: Vec<(Piece, (i64, i64), i64, u8)> = vec![]; // piece, where it stands, how high, 0 solid · 1 fading
    if let Some(a) = slide {
        if let Some((q, p)) = a.m.taken.filter(|_| a.t < 0.8) {
            draw.push((p, at(q), 0, u8::from(a.t > 0.45)));
        }
    }
    if let Some((q, p)) = hide.and_then(|m| m.taken) {
        draw.push((p, at(q), 0, 0));
    }
    for q in Square::ALL {
        let Some(p) = board.piece_at(q) else { continue };
        if hide.is_some_and(|m| m.to == q || m.rook.is_some_and(|r| r.1 == q)) {
            continue; // in flight, as a sprite
        }
        let (mut xy, mut up) = (at(q), 0);
        if let Some(a) = slide {
            if a.m.to == q {
                xy = lerp(at(a.m.from), at(a.m.to), a.ease());
                up = (a.lift() * s as f64 * if p.role == Role::Knight { 0.32 } else { 0.2 }).round() as i64;
            } else if let Some((rf, rt)) = a.m.rook.filter(|r| r.1 == q) {
                xy = lerp(at(rf), at(rt), a.ease());
                up = (a.lift() * s as f64 * 0.08).round() as i64;
            }
        }
        draw.push((p, xy, up, 0));
    }
    // the ones in flight last, on top
    draw.sort_by_key(|(_, _, up, _)| *up > 0);
    for (p, (x, y), up, fade) in draw {
        // a soft shadow below and to the right, smaller the higher the piece is
        let narrow = up / 2;
        for dx in (s * 4 / 16 + narrow)..=(s * 13 / 16 - narrow) {
            img.tint(x + dx + 1, y + s - 1, [0, 0, 0], 0.3);
        }
        for dx in (s * 6 / 16 + narrow)..=(s * 11 / 16 - narrow) {
            img.tint(x + dx + 1, y + s - 2, [0, 0, 0], 0.14);
        }
        img.piece_dither(p.role, p.color == Color::White, x, y - up, sq, fade == 1);
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_becomes_crisp_pixels() {
        let marks = Marks { cursor: Some(Square::E2), targets: vec![Square::E3, Square::D7], check: Some(Square::E8), ..Default::default() };
        let img = board(&Board::default(), true, &marks, &crate::board::theme("verde"), [200, 100, 50], 700, 700, Some(Anim { m: crate::board::Motion { from: Square::G1, to: Square::F3, rook: None, taken: None }, t: 0.5 }));
        assert_eq!((img.w, img.h), (700, 700));
        // squares of 87 or 88 pixels, each starting at an eighth; inside, the 16 pixels of a square in 5×5 blocks
        for (lx, ly) in [(3usize, 7usize), (8, 8), (12, 3)] {
            let (x0, y0) = (4 + lx * 5, 4 + ly * 5);
            let first = img.get(x0 as i64, y0 as i64);
            assert!((y0..y0 + 5).all(|y| (x0..x0 + 5).all(|x| img.get(x as i64, y as i64) == first)), "block {lx},{ly}");
        }
        assert!(img.get(0, 0).is_some() && img.get(699, 699).is_some(), "no margin");
        assert_ne!(img.get(87, 2), img.get(88, 2), "a8 ends where b8 starts");
        let png = img.png();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
        let sent = transmit(&png, 2);
        assert!(sent.starts_with("\x1b_Ga=t,f=100,i=2,") && !sent.contains("a=p"), "sent, not shown");
        assert_eq!(show(2, 3, 5, 40, 20), "\x1b[3;5H\x1b_Ga=p,i=2,c=40,r=20,C=1,z=-1073742824,q=2\x1b\\");
    }
}

