// The pieces as pixel art: silhouettes drawn by hand (8×8 for small squares, 16×16), shaded here as turned wood under
// a light from the upper left: each row a cylinder (a glint, light, body, shade, deep shade, and a little light
// bounced back at the far edge), each part's top edge lit and its bottom edge darker. Larger sizes repeat each pixel
// (nearest neighbour), so they stay crisp blocks at any scale: in text (half blocks) and in images alike.
use shakmaty::Role;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

// '.' nothing, 'o' outline, '#' body, '-' its shade, '+' its highlight.
fn small(role: Role) -> [&'static str; 8] {
    match role {
        Role::Pawn => ["........", "...oo...", "..o+#o..", "..o#-o..", "...oo...", "..o+-o..", ".o+##-o.", ".oooooo."],
        Role::Knight => ["...o.o..", "..o+o#o.", ".o+####o", "o#+o##-o", ".oo.o#-o", "...o+#-o", "..o+##-o", "..oooooo"],
        Role::Bishop => ["...oo...", "..o+#o..", ".o+o#-o.", ".o#+o-o.", "..o#-o..", "..o+-o..", ".o+##-o.", ".oooooo."],
        Role::Rook => ["........", ".o#oo#o.", ".o+##-o.", "..o#-o..", "..o#-o..", "..o#-o..", ".o+##-o.", ".oooooo."],
        Role::Queen => ["o..oo..o", "o#o##o#o", ".o+##-o.", ".o+##-o.", "..o#-o..", "..o#-o..", ".o+##-o.", ".oooooo."],
        Role::King => ["...+#...", "..++##..", ".o.#-.o.", "o+o#-o-o", "o+####-o", ".o+##-o.", ".o+##-o.", ".oooooo."],
    }
}

fn large(role: Role) -> [&'static str; 16] {
    match role {
        Role::Pawn => [
            "................",
            "................",
            "......oooo......",
            ".....o+###o.....",
            "....o+#####o....",
            "....o####--o....",
            ".....o###-o.....",
            "......o#-o......",
            ".....o+##-o.....",
            "....o+####-o....",
            "....o#####-o....",
            "...o+######-o...",
            "..o+########-o..",
            "..o----------o..",
            "..oooooooooooo..",
            "................",
        ],
        Role::Rook => [
            "................",
            "...oo.oooo.oo...",
            "...o+oo##oo-o...",
            "...o+######-o...",
            "...oooooooooo...",
            "....o+####-o....",
            "....o+####-o....",
            "....o+####-o....",
            "....o+####-o....",
            "....o+####-o....",
            "...oooooooooo...",
            "...o+######-o...",
            "..o+########-o..",
            "..o----------o..",
            "..oooooooooooo..",
            "................",
        ],
        Role::Bishop => [
            ".......oo.......",
            "......o+-o......",
            "......o##o......",
            ".....o+##-o.....",
            "....o+##o#-o....",
            "....o+#o##-o....",
            "....o+####-o....",
            ".....o###-o.....",
            "......oooo......",
            ".....o+##-o.....",
            "......o#-o......",
            "....oo+##-oo....",
            "..o+########-o..",
            "..o----------o..",
            "..oooooooooooo..",
            "................",
        ],
        Role::Knight => [
            "................",
            ".......o.o......",
            "......o+o#o.....",
            ".....o+####o....",
            "....o+#o###-o...",
            "...o+######-o...",
            "..o+#######-o...",
            "..o##oo####-o...",
            "...oo.o####-o...",
            ".....o+####-o...",
            "....o+#####-o...",
            "...o+######-o...",
            "..o+########-o..",
            "..o----------o..",
            "..oooooooooooo..",
            "................",
        ],
        Role::Queen => [
            "..o....oo....o..",
            ".o+o..o+#o..o-o.",
            "..o#o.o##o.o#o..",
            "..o#oo+##-oo#o..",
            "..o+########-o..",
            "...o+######-o...",
            "....oooooooo....",
            ".....o+##-o.....",
            ".....o+##-o.....",
            "....o+####-o....",
            "....o+####-o....",
            "...o+######-o...",
            "..o+########-o..",
            "..o----------o..",
            "..oooooooooooo..",
            "................",
        ],
        Role::King => [
            ".......oo.......",
            ".....oo+-oo.....",
            ".....o++--o.....",
            ".....oo+-oo.....",
            "..ooo.o+-o.ooo..",
            ".o+##oo##-oo#-o.",
            ".o+###o##-o##-o.",
            ".o+##########-o.",
            "..o+########-o..",
            "...oooooooooo...",
            "....o+####-o....",
            "...o+######-o...",
            "..o+########-o..",
            "..o----------o..",
            "..oooooooooooo..",
            "................",
        ],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Px {
    Empty,
    Line,
    Glint,
    Light,
    Body,
    Dark,
    Deep,
}

const TONES: [Px; 5] = [Px::Glint, Px::Light, Px::Body, Px::Dark, Px::Deep];

// Shades a silhouette (rows of '.', 'o' and anything else for the body) as described at the top.
fn shaded(rows: &[&str]) -> Vec<Px> {
    let n = rows.len();
    let grid: Vec<Vec<u8>> = rows.iter().map(|r| r.bytes().collect()).collect();
    let body = |x: i64, y: i64| x >= 0 && y >= 0 && (y as usize) < n && (x as usize) < n && !matches!(grid[y as usize][x as usize], b'.' | b'o');
    let mut out = vec![Px::Empty; n * n];
    for y in 0..n {
        for x in 0..n {
            let c = grid[y][x];
            if c == b'o' {
                out[y * n + x] = Px::Line;
                continue;
            }
            if c == b'.' {
                continue;
            }
            // the run of body this pixel is in, along its row
            let (mut l, mut r) = (x as i64, x as i64);
            while body(l - 1, y as i64) {
                l -= 1;
            }
            while body(r + 1, y as i64) {
                r += 1;
            }
            let span = (r - l).max(1) as f64;
            let t = (x as i64 - l) as f64 / span;
            // across: a turned cylinder lit from the left, the light bounced back at the far edge
            let mut tone: i64 = if span < 2.0 {
                2
            } else if t < 0.12 {
                1
            } else if t < 0.3 {
                0
            } else if t < 0.55 {
                1
            } else if t < 0.78 {
                2
            } else if t < 0.93 {
                3
            } else {
                4
            };
            if span >= 4.0 && x as i64 == r && tone == 4 {
                tone = 3; // reflected light at the rim
            }
            // down: a part's top edge catches the light, its bottom edge is in shadow
            if !body(x as i64, y as i64 - 1) {
                tone -= 1;
            }
            if !body(x as i64, y as i64 + 1) {
                tone += 1;
            }
            out[y * n + x] = TONES[tone.clamp(0, 4) as usize];
        }
    }
    out
}

// The sprite that suits a size: 8×8 below 12 pixels, 16×16 from there on. Returns its side and its pixels.
pub fn sprite(role: Role, n: usize) -> (usize, Vec<Px>) {
    if n < 12 { (8, shaded(&small(role))) } else { (16, shaded(&large(role))) }
}

thread_local!(static CACHE: RefCell<HashMap<(Role, usize), Rc<Vec<Px>>>> = RefCell::new(HashMap::new()));

// The piece as n×n pixels, row by row, each sprite pixel repeated to fill them (nearest neighbour).
pub fn raster(role: Role, n: usize) -> Rc<Vec<Px>> {
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&(role, n)).cloned()) {
        return hit;
    }
    let (side, src) = sprite(role, n);
    let out: Vec<Px> = (0..n * n).map(|i| src[(i / n) * side / n * side + (i % n) * side / n]).collect();
    let out = Rc::new(out);
    CACHE.with(|c| c.borrow_mut().insert((role, n), out.clone()));
    out
}

// A piece's colours: glint, light, body, shade, deep shade, outline. Warm ivory and cool ebony.
pub fn palette(white: bool) -> [[u8; 3]; 6] {
    if white {
        [[255, 255, 252], [248, 242, 228], [228, 216, 194], [194, 176, 150], [150, 132, 110], [44, 34, 40]]
    } else {
        [[150, 146, 170], [104, 100, 122], [72, 68, 86], [48, 44, 60], [30, 27, 40], [8, 6, 12]]
    }
}
pub fn shade(p: Px, white: bool) -> Option<[u8; 3]> {
    let [glint, light, body, dark, deep, line] = palette(white);
    match p {
        Px::Empty => None,
        Px::Line => Some(line),
        Px::Glint => Some(glint),
        Px::Light => Some(light),
        Px::Body => Some(body),
        Px::Dark => Some(dark),
        Px::Deep => Some(deep),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprites_are_square_and_scale_crisply() {
        for role in [Role::Pawn, Role::Knight, Role::Bishop, Role::Rook, Role::Queen, Role::King] {
            assert!(small(role).iter().all(|r| r.len() == 8), "{role:?} small");
            assert!(large(role).iter().all(|r| r.len() == 16), "{role:?} large: {:?}", large(role).iter().map(|r| r.len()).collect::<Vec<_>>());
            for n in [6, 8, 12, 16, 32, 48] {
                let r = raster(role, n);
                assert_eq!(r.len(), n * n);
                assert!(r.contains(&Px::Line));
            }
            // shaded: light on the left, shadow on the right
            let r = raster(role, 16);
            assert!(r.contains(&Px::Glint) && r.contains(&Px::Dark), "{role:?}");
            // at twice the size each pixel is a 2×2 block
            let (one, two) = (raster(role, 16), raster(role, 32));
            assert!((0..16 * 16).all(|i| two[(i / 16) * 2 * 32 + (i % 16) * 2] == one[i]));
        }
    }
}
