// The analysis board: a line of moves you walk through and change. A game from the history (or one just finished)
// comes in as its moves; a move of your own from any point starts your own line there, and `r` brings the game back.
// The evaluation is Stockfish's on this computer, or Lichess's cloud one, always from white's side.
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Move, Position, Square};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub enum Score {
    Cp(i64),   // centipawns, for white
    Mate(i64), // moves to mate: positive, white mates
}
impl Score {
    // "+0.35", "-1.20", "#3", "#-2"
    pub fn text(&self) -> String {
        match self {
            Score::Cp(cp) if cp.abs() >= crate::review::MATED => (if *cp > 0 { "1-0" } else { "0-1" }).to_string(),
            Score::Cp(cp) => format!("{}{:.2}", if *cp >= 0 { "+" } else { "-" }, cp.abs() as f64 / 100.0),
            Score::Mate(m) => format!("#{m}"),
        }
    }
    // White's share of the bar, as Lichess draws it: 0 lost, 0.5 equal, 1 won.
    pub fn white_share(&self) -> f64 {
        match self {
            Score::Cp(cp) => (1.0 + (2.0 / (1.0 + (-0.003_682_08 * *cp as f64).exp()) - 1.0)) / 2.0,
            Score::Mate(m) => if *m > 0 { 1.0 } else { 0.0 },
        }
    }
}

#[derive(Clone, Debug)]
pub struct Line {
    pub score: Score,
    pub sans: Vec<String>,
    pub first: Option<(Square, Square)>,
}

pub struct Analysis {
    pub title: String,
    pub sub: String,
    pub game_id: Option<String>,
    pub white_bottom: bool,
    start: Chess,
    pub moves: Vec<Move>,
    pub sans: Vec<String>,
    positions: Vec<Chess>,
    pub ply: usize,
    original: Option<Vec<Move>>,
    pub lines: Vec<Line>,
    pub depth: u32,
    pub source: String,
    pub engine_on: bool,
    pub due: Option<Instant>, // when to ask for an evaluation of where it is now
    pub puzzle: Option<crate::puzzle::Run>,
    pub review: Option<crate::review::Review>, // the computer's analysis, when asked for
}

impl Analysis {
    pub fn new(start: Chess, title: String, sub: String) -> Analysis {
        Analysis { title, sub, game_id: None, white_bottom: true, positions: vec![start.clone()], start, moves: vec![], sans: vec![], ply: 0, original: None, lines: vec![], depth: 0, source: String::new(), engine_on: false, due: None, puzzle: None, review: None }
    }
    // A game, from its SAN moves (as the history gives them), ending on its last position.
    pub fn from_sans(start: Chess, sans: &[String], title: String, sub: String) -> Analysis {
        let mut a = Analysis::new(start, title, sub);
        for san in sans {
            let pos = a.positions.last().expect("a position").clone();
            let Some(m) = san.parse::<SanPlus>().ok().and_then(|s| s.san.to_move(&pos).ok()) else { break };
            a.push(m);
        }
        a.original = Some(a.moves.clone());
        a.ply = a.moves.len();
        a
    }
    pub fn from_fen(fen: &str) -> Option<Chess> {
        Fen::from_ascii(fen.trim().as_bytes()).ok()?.into_position(CastlingMode::Standard).ok()
    }

    fn push(&mut self, m: Move) {
        let mut pos = self.positions.last().expect("a position").clone();
        let san = SanPlus::from_move_and_play_unchecked(&mut pos, &m).to_string();
        self.moves.push(m);
        self.sans.push(san);
        self.positions.push(pos);
    }
    // How to write it down and read it back (for a restart): the first position, the moves, where it is.
    pub fn start_fen(&self) -> String {
        Fen::from_position(self.start.clone(), EnPassantMode::Legal).to_string()
    }
    pub fn ucis(&self) -> Vec<String> {
        self.moves.iter().map(|m| UciMove::from_move(m, CastlingMode::Standard).to_string()).collect()
    }
    pub fn from_ucis(start: Chess, ucis: &[String], title: String, sub: String) -> Analysis {
        let mut a = Analysis::new(start, title, sub);
        for u in ucis {
            let pos = a.positions.last().expect("a position").clone();
            let Some(m) = UciMove::from_ascii(u.as_bytes()).ok().and_then(|x| x.to_move(&pos).ok()) else { break };
            a.push(m);
        }
        a.original = Some(a.moves.clone());
        a.ply = a.moves.len();
        a
    }

    pub fn positions(&self) -> &[Chess] {
        &self.positions
    }
    pub fn current(&self) -> &Chess {
        &self.positions[self.ply]
    }
    pub fn fen(&self) -> String {
        Fen::from_position(self.current().clone(), EnPassantMode::Legal).to_string()
    }
    pub fn start_turn(&self) -> Color {
        self.start.turn()
    }
    pub fn first_number(&self) -> usize {
        self.start.fullmoves().get() as usize
    }
    // A move from where it is now: the next one if it is the same, else a line of your own from here.
    pub fn play(&mut self, m: Move) {
        if self.moves.get(self.ply) == Some(&m) {
            self.ply += 1;
        } else {
            self.moves.truncate(self.ply);
            self.sans.truncate(self.ply);
            self.positions.truncate(self.ply + 1);
            self.push(m);
            self.ply += 1;
        }
        self.moved();
    }
    pub fn go(&mut self, to: usize) {
        let to = to.min(self.moves.len());
        if to != self.ply {
            self.ply = to;
            self.moved();
        }
    }
    fn moved(&mut self) {
        self.lines.clear();
        self.depth = 0;
        self.due = Some(Instant::now() + std::time::Duration::from_millis(180));
    }
    // The last move gone, when it is the one on the board (a puzzle's wrong move).
    pub fn take_back(&mut self) {
        if self.ply > 0 && self.ply == self.moves.len() {
            self.moves.pop();
            self.sans.pop();
            self.positions.pop();
            self.ply -= 1;
            self.moved();
        }
    }
    // Whether the moves are no longer the game's.
    pub fn exploring(&self) -> bool {
        self.original.as_ref().is_some_and(|o| !o.starts_with(&self.moves) || self.moves.len() > o.len())
    }
    // Back to the game's moves, at the same point if it is in them.
    pub fn restore(&mut self) {
        let Some(original) = self.original.clone() else { return };
        let keep = self.moves.iter().zip(&original).take_while(|(a, b)| a == b).count();
        let ply = self.ply.min(keep);
        self.moves.truncate(keep);
        self.sans.truncate(keep);
        self.positions.truncate(keep + 1);
        for m in &original[keep..] {
            self.push(m.clone());
        }
        self.ply = ply;
        self.moved();
    }
    // The move that led here, for the board to mark it.
    pub fn last_move(&self) -> Option<(Square, Square)> {
        let m = self.moves.get(self.ply.checked_sub(1)?)?;
        Some((m.from()?, crate::app::App::dest(m)))
    }

    // A line from the engine (from the side to move) or the cloud (from white): kept if it fits the position.
    pub fn take_line(&mut self, multipv: usize, depth: u32, cp: Option<i64>, mate: Option<i64>, pv: &[String], white_view: bool) {
        let pos = self.current().clone();
        let flip = if white_view || pos.turn() == Color::White { 1 } else { -1 };
        let score = match (mate, cp) {
            (Some(m), _) => Score::Mate(m * flip),
            (None, Some(c)) => Score::Cp(c * flip),
            _ => return,
        };
        let mut p = pos;
        let mut sans = vec![];
        let mut first = None;
        for uci in pv.iter().take(12) {
            let Some(m) = UciMove::from_ascii(uci.as_bytes()).ok().and_then(|u| u.to_move(&p).ok()) else { break };
            if first.is_none() {
                first = Some((m.from().unwrap_or(m.to()), m.to()));
            }
            sans.push(SanPlus::from_move_and_play_unchecked(&mut p, &m).to_string());
        }
        if sans.is_empty() {
            return; // a line about another position, from before the last move
        }
        let i = multipv.saturating_sub(1).min(4);
        if self.lines.len() <= i {
            self.lines.resize(i + 1, Line { score: Score::Cp(0), sans: vec![], first: None });
        }
        self.lines[i] = Line { score, sans, first };
        if i == 0 {
            self.depth = depth;
        }
        self.lines.retain(|l| !l.sans.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_branches_and_comes_back() {
        let sans: Vec<String> = ["e4", "e5", "Nf3", "Nc6"].map(String::from).to_vec();
        let mut a = Analysis::from_sans(Chess::default(), &sans, "t".into(), "s".into());
        assert_eq!((a.ply, a.moves.len()), (4, 4));
        a.go(2);
        let d4 = a.current().legal_moves().iter().find(|m| m.to() == Square::D4).cloned().unwrap();
        a.play(d4);
        assert!(a.exploring());
        assert_eq!(a.sans, ["e4", "e5", "d4"]);
        a.restore();
        assert_eq!(a.sans.len(), 4);
        assert_eq!(a.ply, 2);
        assert!(!a.exploring());
    }

    #[test]
    fn evaluations_are_told_from_white() {
        let mut a = Analysis::from_sans(Chess::default(), &["e4".to_string()], "t".into(), "s".into());
        // black to move, Stockfish says -27 for black: +0.27 for white
        a.take_line(1, 10, Some(-27), None, &["c7c5".into(), "g1f3".into()], false);
        assert_eq!(a.lines[0].score, Score::Cp(27));
        assert_eq!(a.lines[0].sans, ["c5", "Nf3"]);
        assert_eq!(a.lines[0].score.text(), "+0.27");
        assert!(Score::Cp(300).white_share() > 0.7);
        a.take_line(2, 10, Some(0), None, &["e2e4".into()], false); // not a move here: dropped
        assert_eq!(a.lines.len(), 1);
    }
}
