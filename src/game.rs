// One game as Lichess streams it: who plays, the moves (UCI from Lichess, SAN to show), every position along the
// way, the clocks, how it ended. A move you make shows at once, before Lichess confirms it, as `pending`.
use crate::lichess::str_of;
use serde_json::Value;
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{attacks, Bitboard, Board, CastlingMode, Chess, Color, Move, Position, Rank, Role, Square};
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct Player {
    pub id: String,
    pub name: String,
    pub title: Option<String>,
    pub rating: Option<i64>,
    pub provisional: bool,
    pub ai: Option<i64>,
}
impl Player {
    fn from(v: &Value) -> Player {
        let ai = v["aiLevel"].as_i64();
        Player {
            id: str_of(&v["id"]).to_lowercase(),
            name: match ai {
                Some(level) => format!("Stockfish nivel {level}"),
                None => v["name"].as_str().unwrap_or("Anónimo").to_string(),
            },
            title: v["title"].as_str().map(String::from),
            rating: v["rating"].as_i64(),
            provisional: v["provisional"].as_bool().unwrap_or(false),
            ai,
        }
    }
    // "GM nombre 2500?" as shown beside a clock.
    pub fn label(&self) -> String {
        let mut s = self.title.as_ref().map_or(String::new(), |t| format!("{t} "));
        s += &self.name;
        if let Some(r) = self.rating {
            s += &format!(" {r}{}", if self.provisional { "?" } else { "" });
        }
        s
    }
}

pub struct Pending {
    pub uci: String,
    pub san: String,
    pub after: Chess,
}

pub struct Game {
    pub id: String,
    pub me: Color,
    pub white: Player,
    pub black: Player,
    pub moves: Vec<String>,   // UCI, as Lichess sends them
    pub sans: Vec<String>,    // the same moves as SAN
    pub positions: Vec<Chess>, // before the first move, and after each one
    pub pending: Option<Pending>,
    pub clock: Option<(i64, i64)>, // initial and increment, in ms; None without a clock
    pub wtime: i64,
    pub btime: i64,
    clock_at: Instant,
    pub status: String,
    pub winner: Option<Color>,
    pub draw_offer: Option<Color>,
    pub takeback_offer: Option<Color>,
    pub gone: Option<(Option<i64>, Instant)>, // the opponent left: seconds until you can claim, from when
    pub speed: String,
    pub rated: bool,
    pub variant: String,
    pub view: Option<usize>, // a position from the past, while going through the moves
}

fn color_of(v: &Value) -> Option<Color> {
    match v.as_str()? {
        "white" => Some(Color::White),
        "black" => Some(Color::Black),
        _ => None,
    }
}

impl Game {
    pub fn from_full(v: &Value, my_id: &str) -> Option<Game> {
        let white = Player::from(&v["white"]);
        let black = Player::from(&v["black"]);
        let me = if black.id == my_id.to_lowercase() && !black.id.is_empty() { Color::Black } else { Color::White };
        let start: Chess = match v["initialFen"].as_str() {
            Some(fen) if fen != "startpos" => Fen::from_ascii(fen.as_bytes()).ok()?.into_position(CastlingMode::Standard).ok()?,
            _ => Chess::default(),
        };
        let clock = v["clock"]["initial"].as_i64().map(|i| (i, v["clock"]["increment"].as_i64().unwrap_or(0)));
        let mut game = Game {
            id: str_of(&v["id"]),
            me,
            white,
            black,
            moves: vec![],
            sans: vec![],
            positions: vec![start],
            pending: None,
            clock,
            wtime: 0,
            btime: 0,
            clock_at: Instant::now(),
            status: "started".into(),
            winner: None,
            draw_offer: None,
            takeback_offer: None,
            gone: None,
            speed: str_of(&v["speed"]),
            rated: v["rated"].as_bool().unwrap_or(false),
            variant: v["variant"]["key"].as_str().unwrap_or("standard").to_string(),
            view: None,
        };
        game.apply_state(&v["state"]);
        Some(game)
    }

    // A gameState: the whole list of moves again, the clocks, the offers. Returns how many moves are new.
    pub fn apply_state(&mut self, s: &Value) -> usize {
        let moves: Vec<String> = s["moves"].as_str().unwrap_or("").split_whitespace().map(String::from).collect();
        let before = self.moves.len();
        let takeback = moves.len() < before || moves[..before] != self.moves[..];
        if takeback {
            // a takeback: start again from the first position
            self.positions.truncate(1);
            self.moves.clear();
            self.sans.clear();
        }
        let known = self.moves.len();
        for uci in &moves[known..] {
            let mut pos = self.positions.last().expect("a first position").clone();
            let Some(m) = parse_uci(&pos, uci) else { break };
            let san = SanPlus::from_move_and_play_unchecked(&mut pos, &m).to_string();
            self.moves.push(uci.clone());
            self.sans.push(san);
            self.positions.push(pos);
        }
        if self.pending.is_some() && moves.len() != before {
            self.pending = None; // Lichess has it now, or something else happened first
        }
        if let Some(v) = self.view {
            self.view = Some(v.min(self.moves.len()));
        }
        self.wtime = s["wtime"].as_i64().unwrap_or(self.wtime);
        self.btime = s["btime"].as_i64().unwrap_or(self.btime);
        self.clock_at = Instant::now();
        self.status = s["status"].as_str().unwrap_or("started").to_string();
        self.winner = color_of(&s["winner"]);
        self.draw_offer = if s["wdraw"] == true { Some(Color::White) } else if s["bdraw"] == true { Some(Color::Black) } else { None };
        self.takeback_offer = if s["wtakeback"] == true { Some(Color::White) } else if s["btakeback"] == true { Some(Color::Black) } else { None };
        if moves.len() != before {
            self.gone = None;
        }
        if takeback { 0 } else { self.moves.len() - before }
    }

    pub fn opponent_gone(&mut self, v: &Value) {
        self.gone = if v["gone"] == true { Some((v["claimWinInSeconds"].as_i64(), Instant::now())) } else { None };
    }

    // The position as it is now, with your move in it before Lichess confirms it.
    pub fn live(&self) -> &Chess {
        self.pending.as_ref().map_or_else(|| self.positions.last().expect("a first position"), |p| &p.after)
    }
    // What the board shows: the live position, or one from the past while going through the moves.
    pub fn shown(&self) -> &Chess {
        match self.view {
            Some(i) => &self.positions[i.min(self.positions.len() - 1)],
            None => self.live(),
        }
    }
    // How many moves lead to what the board shows.
    pub fn shown_ply(&self) -> usize {
        self.view.unwrap_or(self.moves.len() + usize::from(self.pending.is_some()))
    }
    // The squares of the move that led to what the board shows.
    pub fn last_move(&self) -> Option<(Square, Square)> {
        let ply = self.shown_ply();
        let uci = if ply > self.moves.len() { self.pending.as_ref().map(|p| p.uci.as_str())? } else { self.moves.get(ply.checked_sub(1)?)?.as_str() };
        let sq = |s: &str| Square::from_ascii(s.as_bytes()).ok();
        Some((sq(uci.get(0..2)?)?, sq(uci.get(2..4)?)?))
    }
    // The last move Lichess confirmed, to show it moving.
    pub fn last_motion(&self) -> Option<crate::board::Motion> {
        let n = self.moves.len();
        let before = self.positions.get(n.checked_sub(1)?)?;
        crate::board::Motion::of(before, &parse_uci(before, &self.moves[n - 1])?)
    }

    pub fn finished(&self) -> bool {
        !matches!(self.status.as_str(), "created" | "started")
    }
    pub fn my_turn(&self) -> bool {
        !self.finished() && self.live().turn() == self.me
    }
    pub fn player(&self, c: Color) -> &Player {
        if c == Color::White { &self.white } else { &self.black }
    }
    pub fn opponent(&self) -> &Player {
        self.player(!self.me)
    }
    // A side's clock in ms, ticking while it is that side's turn (after both sides made a first move).
    pub fn clock_ms(&self, c: Color) -> Option<i64> {
        self.clock?;
        let base = if c == Color::White { self.wtime } else { self.btime };
        let running = self.status == "started" && self.moves.len() >= 2 && self.positions.last().map(|p| p.turn()) == Some(c);
        Some(if running { (base - self.clock_at.elapsed().as_millis() as i64).max(0) } else { base })
    }
    pub fn clock_running(&self, c: Color) -> bool {
        self.clock.is_some() && self.status == "started" && self.moves.len() >= 2 && self.positions.last().map(|p| p.turn()) == Some(c)
    }

    // A move you make: shown at once; returns its UCI to send to Lichess.
    pub fn play(&mut self, m: &Move) -> String {
        let mut after = self.live().clone();
        let uci = UciMove::from_move(m, CastlingMode::Standard).to_string();
        let san = SanPlus::from_move_and_play_unchecked(&mut after, m).to_string();
        self.pending = Some(Pending { uci: uci.clone(), san, after });
        self.view = None;
        uci
    }

    // "Ganaste" / "Perdiste" / "Tablas" and why, once it is over.
    pub fn result(&self) -> Option<(String, String, Option<bool>)> {
        if !self.finished() {
            return None;
        }
        let opp = self.opponent().name.clone();
        let won = self.winner.map(|w| w == self.me);
        let head = match (self.status.as_str(), won) {
            ("aborted" | "noStart", _) => "Partida anulada",
            (_, Some(true)) => "Ganaste",
            (_, Some(false)) => "Perdiste",
            (_, None) => "Tablas",
        };
        let why = match (self.status.as_str(), won) {
            ("mate", _) => "jaque mate".to_string(),
            ("resign", Some(true)) => format!("{opp} se rindió"),
            ("resign", _) => "te rendiste".to_string(),
            ("outoftime", Some(true)) => format!("a {opp} se le acabó el tiempo"),
            ("outoftime", Some(false)) => "se te acabó el tiempo".to_string(),
            ("outoftime", None) => "se acabó el tiempo sin material para ganar".to_string(),
            ("timeout", Some(true)) => format!("{opp} abandonó la partida"),
            ("timeout", _) => "abandonaste la partida".to_string(),
            ("stalemate", _) => "rey ahogado".to_string(),
            ("draw", _) => "por acuerdo, repetición o falta de material".to_string(),
            ("aborted", _) => "se abortó antes de empezar".to_string(),
            ("noStart", _) => "nadie movió a tiempo".to_string(),
            ("cheat", _) => "se detectaron trampas".to_string(),
            (other, _) => other.to_string(),
        };
        Some((head.to_string(), why, won))
    }

    // What each side has taken, and who is ahead in material (positive: white).
    pub fn material(&self) -> ([Vec<Role>; 2], i32) {
        let board = self.shown().board();
        let start = [(Role::Queen, 1), (Role::Rook, 2), (Role::Bishop, 2), (Role::Knight, 2), (Role::Pawn, 8)];
        let value = |r: Role| match r {
            Role::Pawn => 1,
            Role::Knight | Role::Bishop => 3,
            Role::Rook => 5,
            Role::Queen => 9,
            Role::King => 0,
        };
        let mut taken: [Vec<Role>; 2] = [vec![], vec![]]; // [by white, by black]
        let mut score = 0;
        for (i, color) in [Color::Black, Color::White].into_iter().enumerate() {
            for (role, n) in start {
                let left = (board.by_color(color) & board.by_role(role)).count() as i32;
                score += value(role) * left * if color == Color::White { 1 } else { -1 };
                for _ in left..n {
                    taken[i].push(role);
                }
            }
        }
        (taken, score)
    }
}

// Where a piece could go for a premove, as Lichess allows them: by how it moves alone, as if the board were empty
// (what is in the way may be gone by then), pawns forward and to both diagonals, the king to its castling squares.
pub fn premove_dests(board: &Board, from: Square) -> Vec<Square> {
    let Some(p) = board.piece_at(from) else { return vec![] };
    let empty = Bitboard::EMPTY;
    let mut to = match p.role {
        Role::Knight => attacks::knight_attacks(from),
        Role::Bishop => attacks::bishop_attacks(from, empty),
        Role::Rook => attacks::rook_attacks(from, empty),
        Role::Queen => attacks::bishop_attacks(from, empty) | attacks::rook_attacks(from, empty),
        Role::King => attacks::king_attacks(from),
        Role::Pawn => attacks::pawn_attacks(p.color, from),
    };
    let rank = |r: u32| Rank::new(r);
    match p.role {
        Role::Pawn => {
            let (step, start): (i32, u32) = if p.color == Color::White { (1, 1) } else { (-1, 6) };
            let r = from.rank() as i32;
            for n in 1..=(if from.rank() as u32 == start { 2 } else { 1 }) {
                let r2 = r + step * n;
                if (0..8).contains(&r2) {
                    to.add(Square::from_coords(from.file(), rank(r2 as u32)));
                }
            }
        }
        Role::King => {
            let home = if p.color == Color::White { Square::E1 } else { Square::E8 };
            if from == home {
                to.add(Square::from_coords(shakmaty::File::G, home.rank()));
                to.add(Square::from_coords(shakmaty::File::C, home.rank()));
            }
        }
        _ => {}
    }
    to.into_iter().collect()
}

pub fn parse_uci(pos: &Chess, uci: &str) -> Option<Move> {
    UciMove::from_ascii(uci.as_bytes()).ok()?.to_move(pos).ok()
}

// How moves are written: Nf3 (English, what Lichess uses), Cf3 (Spanish: Rey Dama Torre Alfil Caballo) or ♞f3.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Notation {
    English,
    Spanish,
    Figurine,
}

fn piece_letter(c: char, n: Notation) -> char {
    let roles = ['K', 'Q', 'R', 'B', 'N'];
    let Some(i) = roles.iter().position(|r| *r == c) else { return c };
    match n {
        Notation::English => c,
        Notation::Spanish => ['R', 'D', 'T', 'A', 'C'][i],
        Notation::Figurine => ['♚', '♛', '♜', '♝', '♞'][i],
    }
}
// A SAN (English) as the chosen notation writes it.
pub fn show(san: &str, n: Notation) -> String {
    let mut out = String::new();
    let mut after_equals = false;
    for (i, c) in san.chars().enumerate() {
        out.push(if i == 0 || after_equals { piece_letter(c, n) } else { c });
        after_equals = c == '=';
    }
    out
}
// The letter that stands for a piece, in the chosen notation (figurines use the English letters).
pub fn letter(role: Role, n: Notation) -> char {
    let c = role.upper_char();
    if n == Notation::Spanish { piece_letter(c, n) } else { c }
}

// What was typed, as English SAN or UCI: lenient with capitals ("nf3" is Nf3, but a lone "b" is a pawn on the b
// file, so bishops need a capital B), with Spanish letters when that is the notation, 0-0 for O-O, e2-e4 for e2e4.
pub fn to_english(text: &str, n: Notation) -> String {
    let t: String = text.trim().chars().filter(|c| !matches!(c, '+' | '#' | '!' | '?')).collect();
    let t = t.replace('0', "O").replace(':', "x");
    let spanish = |c: char| match c {
        'R' | 'r' => Some('K'),
        'D' => Some('Q'),
        'T' | 't' => Some('R'),
        'A' => Some('B'),
        'C' => Some('N'),
        _ => None,
    };
    let english = |c: char| match c {
        'n' | 'q' | 'r' | 'k' => Some(c.to_ascii_uppercase()),
        _ => None,
    };
    let mut out = String::new();
    let mut after_equals = false;
    for (i, c) in t.chars().enumerate() {
        let piece = i == 0 || after_equals;
        let mapped = if !piece {
            None
        } else if n == Notation::Spanish {
            spanish(c)
        } else {
            english(c)
        };
        let c = mapped.unwrap_or(if after_equals { c.to_ascii_uppercase() } else { c });
        out.push(c);
        after_equals = c == '=';
    }
    if out.starts_with('o') {
        out = out.to_uppercase();
    }
    // a promotion without "=": e8q, e8Q
    if out.len() == 3 && out.as_bytes()[1].is_ascii_digit() && matches!(out.as_bytes()[2], b'Q' | b'R' | b'B' | b'N' | b'q' | b'r' | b'b' | b'n') && out.as_bytes()[0].is_ascii_lowercase() {
        out = format!("{}={}", &out[..2], out[2..].to_uppercase());
    }
    out
}
fn as_uci(text: &str) -> String {
    text.trim().to_lowercase().chars().filter(|c| !matches!(c, '-' | ' ' | 'x')).collect()
}
fn looks_like_square(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() >= 2 && (b'a'..=b'h').contains(&b[0]) && (b'1'..=b'8').contains(&b[1])
}

pub fn parse_typed(pos: &Chess, text: &str, n: Notation) -> Option<Move> {
    let t = to_english(text, n);
    if let Ok(san) = t.parse::<SanPlus>() {
        if let Ok(m) = san.san.to_move(pos) {
            return Some(m);
        }
    }
    parse_uci(pos, &as_uci(text))
}

// The legal moves that start like what is typed, with their SAN: by SAN first, by squares (e2, e2e) otherwise.
pub fn candidates(pos: &Chess, text: &str, n: Notation) -> Vec<(Move, String)> {
    let typed = to_english(text, n);
    if typed.is_empty() {
        return vec![];
    }
    let mut all: Vec<(Move, String)> = pos.legal_moves().iter().map(|m| (m.clone(), SanPlus::from_move(pos.clone(), m).to_string())).collect();
    all.sort_by_key(|(_, s)| (s.len(), s.clone()));
    let bare = |s: &str| s.replace(['+', '#'], "");
    let by_san: Vec<(Move, String)> = all.iter().filter(|(_, s)| bare(s).starts_with(&typed)).cloned().collect();
    if !by_san.is_empty() {
        return by_san;
    }
    let uci = as_uci(text);
    if looks_like_square(&uci) {
        return all.into_iter().filter(|(m, _)| UciMove::from_move(m, CastlingMode::Standard).to_string().starts_with(&uci)).collect();
    }
    vec![]
}

#[cfg(test)]
pub fn sample(moves: &str, status: &str) -> Game {
    let v = serde_json::json!({
        "type": "gameFull", "id": "abcd1234", "rated": true, "speed": "rapid", "variant": {"key": "standard"},
        "clock": {"initial": 600000, "increment": 0}, "initialFen": "startpos",
        "white": {"id": "yo", "name": "Yo", "rating": 1500},
        "black": {"id": "rival", "name": "Rival", "rating": 1620, "title": "FM"},
        "state": {"type": "gameState", "moves": moves, "wtime": 600000, "btime": 598000, "winc": 0, "binc": 0, "status": status}
    });
    Game::from_full(&v, "yo").unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_moves_and_takebacks() {
        let mut g = sample("e2e4 e7e5 g1f3", "started");
        assert_eq!(g.sans, ["e4", "e5", "Nf3"]);
        assert_eq!(g.me, Color::White);
        assert!(!g.my_turn());
        assert_eq!(g.apply_state(&serde_json::json!({"moves": "e2e4 e7e5 g1f3 b8c6", "status": "started"})), 1);
        assert!(g.my_turn());
        g.apply_state(&serde_json::json!({"moves": "e2e4 e7e5", "status": "started"}));
        assert_eq!(g.sans, ["e4", "e5"]);
        let castle = sample("e2e4 e7e5 g1f3 b8c6 f1c4 g8f6 e1g1", "started");
        assert_eq!(castle.sans.last().unwrap(), "O-O");
    }

    #[test]
    fn typed_moves() {
        let pos = Chess::default();
        for t in ["Nf3", "nf3", "g1f3", " Nf3 ", "g1-f3", "Ng1f3"] {
            assert!(parse_typed(&pos, t, Notation::English).is_some(), "{t}");
        }
        assert!(parse_typed(&pos, "Nf4", Notation::English).is_none());
        assert!(parse_typed(&pos, "Cf3", Notation::Spanish).is_some());
        assert_eq!(candidates(&pos, "N", Notation::English).len(), 4);
        assert_eq!(candidates(&pos, "e2", Notation::English).len(), 2);
        assert_eq!(candidates(&pos, "C", Notation::Spanish).len(), 4);
        assert_eq!(show("Nxe5+", Notation::Spanish), "Cxe5+");
        let b = Board::default();
        assert_eq!(premove_dests(&b, Square::E2).len(), 4); // e3 e4 d3 f3
        assert_eq!(premove_dests(&b, Square::F1).len(), 7); // through its own pawns
        assert!(premove_dests(&b, Square::E1).contains(&Square::G1));
        assert_eq!(show("e8=Q", Notation::Figurine), "e8=♛");
        assert_eq!(to_english("0-0", Notation::English), "O-O");
        assert_eq!(to_english("e8q", Notation::English), "e8=Q");
        let castled = sample("e2e4 e7e5 g1f3 b8c6 f1c4 g8f6", "started");
        assert!(parse_typed(castled.live(), "o-o", Notation::English).is_some());
        assert!(parse_typed(castled.live(), "0-0", Notation::Spanish).is_some());
    }

    #[test]
    fn results_are_told_from_your_side() {
        let mut g = sample("f2f3 e7e5 g2g4 d8h4", "mate");
        g.winner = Some(Color::Black);
        let (head, why, won) = g.result().unwrap();
        assert_eq!((head.as_str(), why.as_str(), won), ("Perdiste", "jaque mate", Some(false)));
        let ([by_white, by_black], score) = sample("e2e4 d7d5 e4d5", "started").material();
        assert_eq!((by_white, by_black, score), (vec![Role::Pawn], vec![], 1));
    }
}
