// The pieces as pixel art, drawn by hand: 8×8 for small squares, 16×16 with an outline, a body, its shade and a
// highlight. Larger sizes repeat each pixel (nearest neighbour), so they stay crisp blocks at any scale: in text
// (half blocks) and in images alike.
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
    Light,
    Body,
    Dark,
}

fn px(c: u8) -> Px {
    match c {
        b'o' => Px::Line,
        b'+' => Px::Light,
        b'#' => Px::Body,
        b'-' => Px::Dark,
        _ => Px::Empty,
    }
}

// The sprite that suits a size: 8×8 below 12 pixels, 16×16 from there on. Returns its side and its pixels.
pub fn sprite(role: Role, n: usize) -> (usize, Vec<Px>) {
    if n < 12 {
        (8, small(role).iter().flat_map(|r| r.bytes().map(px)).collect())
    } else {
        (16, large(role).iter().flat_map(|r| r.bytes().map(px)).collect())
    }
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

// A piece's colours: highlight, body, shade, outline.
pub fn palette(white: bool) -> [[u8; 3]; 4] {
    if white { [[255, 253, 246], [238, 230, 212], [190, 176, 154], [36, 30, 38]] } else { [[124, 118, 136], [72, 68, 82], [42, 38, 50], [10, 8, 14]] }
}
pub fn shade(p: Px, white: bool) -> Option<[u8; 3]> {
    let [light, body, dark, line] = palette(white);
    match p {
        Px::Empty => None,
        Px::Line => Some(line),
        Px::Light => Some(light),
        Px::Body => Some(body),
        Px::Dark => Some(dark),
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
            // at twice the size each pixel is a 2×2 block
            let (one, two) = (raster(role, 16), raster(role, 32));
            assert!((0..16 * 16).all(|i| two[(i / 16) * 2 * 32 + (i % 16) * 2] == one[i]));
        }
    }
}
