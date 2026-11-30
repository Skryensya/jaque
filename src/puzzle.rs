// Lichess's puzzles: the one of the day (/api/puzzle/daily) and a random one (/api/puzzle/next), both public. A puzzle
// is a position from a real game, reached by the game's moves; its solution alternates your moves and the replies.
// It opens on the analysis board: you play, a right move brings the reply, a wrong one is taken back. Any move that
// mates is right, as on Lichess. The engine stays off until it is over.
use crate::analysis::Analysis;
use serde_json::Value;
use shakmaty::uci::UciMove;
use shakmaty::{Chess, Color, Move, Position, Square};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Puzzle {
    pub id: String,
    pub rating: i64,
    pub plays: i64,
    pub themes: Vec<String>,
    pub solution: Vec<String>, // UCI: yours, the reply, yours…
    pub daily: bool,
    pub players: String, // "darkhorse3000 (2186) vs NIFTY50 (2338)"
    pub speed: String,   // "Blitz 3+2"
    pub fen: String,
    pub sans: Vec<String>, // the game up to the puzzle
}

impl Puzzle {
    pub fn from(v: &Value, daily: bool) -> Option<Puzzle> {
        let p = &v["puzzle"];
        let g = &v["game"];
        let solution: Vec<String> = p["solution"].as_array()?.iter().filter_map(|s| s.as_str().map(String::from)).collect();
        if solution.is_empty() {
            return None;
        }
        let player = |c: &str| {
            g["players"].as_array().and_then(|ps| ps.iter().find(|x| x["color"] == c)).map_or("?".to_string(), |x| {
                let name = x["name"].as_str().unwrap_or("?");
                match x["rating"].as_i64() {
                    Some(r) => format!("{name} ({r})"),
                    None => name.to_string(),
                }
            })
        };
        Some(Puzzle {
            id: p["id"].as_str()?.to_string(),
            rating: p["rating"].as_i64().unwrap_or(0),
            plays: p["plays"].as_i64().unwrap_or(0),
            themes: p["themes"].as_array().map_or(vec![], |t| t.iter().filter_map(|s| s.as_str().map(String::from)).collect()),
            solution,
            daily,
            players: format!("{} vs {}", player("white"), player("black")),
            speed: format!("{} {}", crate::lichess::speed_name(g["perf"]["key"].as_str().unwrap_or("")), g["clock"].as_str().unwrap_or("")).trim().to_string(),
            fen: p["fen"].as_str().unwrap_or("").to_string(),
            sans: g["pgn"].as_str().unwrap_or("").split_whitespace().map(String::from).collect(),
        })
    }

    // The board it opens on: the game's moves, one short of the puzzle so the last one can be seen played. Falls
    // back to the position alone when the moves do not lead to it.
    pub fn board(&self) -> Analysis {
        let title = if self.daily { "Reto del día".to_string() } else { "Reto".to_string() };
        let sub = format!("#{} · de una partida real en Lichess", self.id);
        let a = Analysis::from_sans(Chess::default(), &self.sans, title.clone(), sub.clone());
        let same = |f: &str| f.split(' ').take(2).collect::<Vec<_>>() == self.fen.split(' ').take(2).collect::<Vec<_>>();
        let mut a = if a.moves.len() == self.sans.len() && !a.moves.is_empty() && same(&a.fen()) {
            a
        } else {
            Analysis::new(Analysis::from_fen(&self.fen).unwrap_or_default(), title, sub)
        };
        let color = a.current().turn();
        a.white_bottom = color == Color::White;
        a.engine_on = false;
        a.due = None;
        let start = a.moves.len();
        if start > 0 {
            a.go(start - 1);
            a.due = None;
        }
        a.puzzle = Some(Run { p: self.clone(), color, step: 0, mistakes: 0, hint: 0, hints: 0, gave_up: false, done: false, next: Some((Instant::now() + std::time::Duration::from_millis(450), Next::Intro)) });
        a
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Next {
    Intro,  // the move that set the puzzle, played
    Reply,  // the answer to your right move
    Undo,   // your wrong move, taken back
    Show,   // the solution, one move at a time
}

#[derive(Clone, Debug)]
pub struct Run {
    pub p: Puzzle,
    pub color: Color, // yours
    pub step: usize,  // how far into the solution
    pub mistakes: u32,
    pub hint: u8, // for this move: 1 the piece, 2 the move too
    pub hints: u32,
    pub gave_up: bool,
    pub done: bool,
    pub next: Option<(Instant, Next)>,
}

impl Run {
    pub fn expected(&self, pos: &Chess) -> Option<Move> {
        let u = self.p.solution.get(self.step)?;
        UciMove::from_ascii(u.as_bytes()).ok()?.to_move(pos).ok()
    }
    // Whether a move of yours is the one: the solution's, or any mate.
    pub fn right(&self, pos: &Chess, m: &Move) -> bool {
        if self.expected(pos).as_ref() == Some(m) {
            return true;
        }
        let mut after = pos.clone();
        after.play_unchecked(m);
        after.is_checkmate()
    }
    pub fn hint_squares(&self, pos: &Chess) -> Option<(Square, Square)> {
        let m = self.expected(pos)?;
        Some((m.from()?, crate::app::App::dest(&m)))
    }
    // Your moves in the solution, and how many are done.
    pub fn progress(&self) -> (usize, usize) {
        (self.p.solution.len().div_ceil(2), self.step.div_ceil(2))
    }
    pub fn clean(&self) -> bool {
        self.done && !self.gave_up && self.mistakes == 0 && self.hints == 0
    }
    pub fn result(&self) -> &'static str {
        match (self.done, self.gave_up, self.mistakes + self.hints) {
            (false, _, _) => "a medias",
            (true, true, _) => "visto",
            (true, false, 0) => "resuelto",
            _ => "con ayuda",
        }
    }
    #[cfg(test)]
    pub fn uci(m: &Move) -> String {
        UciMove::from_move(m, shakmaty::CastlingMode::Standard).to_string()
    }
}

// Lichess's theme keys, in Spanish.
pub fn theme(key: &str) -> String {
    let t = match key {
        "mate" => "mate",
        "mateIn1" => "mate en 1",
        "mateIn2" => "mate en 2",
        "mateIn3" => "mate en 3",
        "mateIn4" => "mate en 4",
        "mateIn5" => "mate en 5 o más",
        "oneMove" => "una jugada",
        "short" => "corto",
        "long" => "largo",
        "veryLong" => "muy largo",
        "opening" => "apertura",
        "middlegame" => "medio juego",
        "endgame" => "final",
        "rookEndgame" => "final de torres",
        "bishopEndgame" => "final de alfiles",
        "pawnEndgame" => "final de peones",
        "knightEndgame" => "final de caballos",
        "queenEndgame" => "final de damas",
        "queenRookEndgame" => "final de dama y torre",
        "advantage" => "ventaja",
        "crushing" => "aplastante",
        "equality" => "igualar",
        "fork" => "ataque doble",
        "pin" => "clavada",
        "skewer" => "enfilada",
        "sacrifice" => "sacrificio",
        "deflection" => "desviación",
        "decoy" | "attraction" => "atracción",
        "clearance" => "despeje",
        "discoveredAttack" => "ataque descubierto",
        "doubleCheck" => "jaque doble",
        "hangingPiece" => "pieza colgada",
        "trappedPiece" => "pieza atrapada",
        "interference" => "interferencia",
        "intermezzo" => "jugada intermedia",
        "quietMove" => "jugada tranquila",
        "defensiveMove" => "defensa",
        "xRayAttack" => "rayos X",
        "zugzwang" => "zugzwang",
        "promotion" => "promoción",
        "underPromotion" => "subpromoción",
        "advancedPawn" => "peón avanzado",
        "kingsideAttack" => "ataque al enroque",
        "queensideAttack" => "ataque en el flanco de dama",
        "exposedKing" => "rey expuesto",
        "capturingDefender" => "eliminar al defensor",
        "backRankMate" => "mate del pasillo",
        "smotheredMate" => "mate de la coz",
        "anastasiaMate" => "mate de Anastasia",
        "arabianMate" => "mate árabe",
        "bodenMate" => "mate de Boden",
        "hookMate" => "mate del gancho",
        "doubleBishopMate" => "mate de dos alfiles",
        "dovetailMate" => "mate de la cola de paloma",
        "enPassant" => "al paso",
        "castling" => "enroque",
        "master" => "partida de maestro",
        "masterVsMaster" => "entre maestros",
        "superGM" => "súper GM",
        other => other,
    };
    t.to_string()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn daily() -> Value {
        serde_json::json!({"game":{"id":"Dp4FQ8tp","perf":{"key":"rapid","name":"Rapid"},"rated":true,
            "players":[{"name":"A","id":"a","color":"white","rating":1891},{"name":"B","id":"b","color":"black","rating":1992}],
            "pgn":"e4 e5 Nf3 Nc6 d4 exd4 Nxd4 Qf6 Nxc6 Bc5 Qe2 dxc6 Nc3 Ne7 Bd2 Bd7 O-O-O O-O-O Na4 Bb6 Nxb6+ axb6 Bc3 Qg6 f4","clock":"10+0"},
            "puzzle":{"id":"fbwGb","rating":1392,"plays":2115,"solution":["d7g4","d1d8","h8d8"],"themes":["short","advantage","middlegame"],
            "fen":"2kr3r/1ppbnppp/1pp3q1/8/4PP2/2B5/PPP1Q1PP/2KR1B1R b - - 0 1","lastMove":"f2f4","initialPly":24}})
    }

    #[test]
    fn a_puzzle_opens_on_its_position_and_checks_moves() {
        let p = Puzzle::from(&daily(), true).unwrap();
        assert_eq!(p.players, "A (1891) vs B (1992)");
        let mut a = p.board();
        // one short: f4 still to be seen
        assert_eq!(a.ply + 1, a.moves.len());
        a.go(a.moves.len());
        let run = a.puzzle.clone().unwrap();
        assert_eq!(run.color, Color::Black);
        assert!(!a.white_bottom);
        let pos = a.current().clone();
        let right = run.expected(&pos).unwrap();
        assert_eq!(Run::uci(&right), "d7g4");
        assert!(run.right(&pos, &right));
        let wrong = pos.legal_moves().iter().find(|m| Run::uci(m) == "g6g4").cloned().unwrap();
        assert!(!run.right(&pos, &wrong));
        assert_eq!(run.progress(), (2, 0));
        assert_eq!(theme("middlegame"), "medio juego");
    }
}

#[cfg(test)]
mod live {
    // cargo test live_puzzles -- --ignored: Lichess's real puzzles open on their own position
    #[test]
    #[ignore]
    fn live_puzzles() {
        for (path, daily) in [("/api/puzzle/daily", true), ("/api/puzzle/next", false), ("/api/puzzle/next", false), ("/api/puzzle/next", false)] {
            let v = crate::lichess::public(path).unwrap();
            let p = super::Puzzle::from(&v, daily).unwrap();
            let mut a = p.board();
            assert!(!a.moves.is_empty(), "{} fell back to the FEN", p.id);
            a.go(a.moves.len());
            let r = a.puzzle.clone().unwrap();
            assert!(r.expected(a.current()).is_some(), "{}: first move", p.id);
            println!("{} {} {:?} ok", p.id, p.rating, p.themes);
        }
    }
}
