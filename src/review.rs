// The computer's analysis of a whole game, as Lichess gives it: an evaluation for every position, each move judged
// (inaccuracy ?!, mistake ?, blunder ??) by how much it lowered the mover's winning chances, the better move, and each
// player's accuracy and average centipawn loss. It comes from Lichess when the game was analysed there, or from
// Stockfish here, one position after another, on request: the engine never runs by itself.
use crate::analysis::Score;
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{Chess, Color, Move, Position};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const DEPTH: u32 = 14;
// A mated position, in centipawns: shown as the result.
pub const MATED: i64 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judgment {
    Inaccuracy,
    Mistake,
    Blunder,
}
impl Judgment {
    pub fn glyph(self) -> &'static str {
        match self {
            Judgment::Inaccuracy => "?!",
            Judgment::Mistake => "?",
            Judgment::Blunder => "??",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Judgment::Inaccuracy => "Imprecisión",
            Judgment::Mistake => "Error",
            Judgment::Blunder => "Error grave",
        }
    }
    // Lichess's colours for them
    pub fn color(self) -> [u8; 3] {
        match self {
            Judgment::Inaccuracy => [86, 180, 233],
            Judgment::Mistake => [230, 159, 0],
            Judgment::Blunder => [223, 83, 83],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Side {
    pub inaccuracies: usize,
    pub mistakes: usize,
    pub blunders: usize,
    pub acpl: Option<i64>,
    pub accuracy: Option<i64>,
}

pub struct Review {
    pub moves: Vec<Move>,         // the line it is about
    pub sans: Vec<String>,
    pub evals: Vec<Option<Score>>, // for every position, from white: [0] the start, [i] after move i
    pub best: Vec<Option<String>>, // the best move (SAN) in each position
    pub judgments: Vec<Option<Judgment>>, // for every move
    pub white: Side,
    pub black: Side,
    pub source: String,
    pub start_turn: Color,
    pub alive: Arc<AtomicBool>, // while Stockfish goes through it; gone with the review
    lichess_accuracy: (Option<i64>, Option<i64>),
}

impl Drop for Review {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

// Lichess's winning chances, -1 to 1, from white: mate counts as a large advantage, centipawns are capped at 1000.
pub fn chances(s: &Score) -> f64 {
    let cp = match s {
        Score::Cp(c) => (*c).clamp(-1000, 1000),
        Score::Mate(m) => (21 - m.abs().min(10)) * 100 * if *m > 0 { 1 } else { -1 },
    };
    2.0 / (1.0 + (-0.003_682_08 * cp as f64).exp()) - 1.0
}
fn cp_capped(s: &Score) -> i64 {
    match s {
        Score::Cp(c) => (*c).clamp(-1000, 1000),
        Score::Mate(m) => if *m > 0 { 1000 } else { -1000 },
    }
}

impl Review {
    pub fn new(moves: Vec<Move>, sans: Vec<String>, start_turn: Color, source: String) -> Review {
        let n = moves.len();
        Review {
            moves,
            sans,
            evals: vec![None; n + 1],
            best: vec![None; n + 1],
            judgments: vec![None; n],
            white: Side::default(),
            black: Side::default(),
            source,
            start_turn,
            alive: Arc::new(AtomicBool::new(true)),
            lichess_accuracy: (None, None),
        }
    }

    // From a game Lichess analysed: its evaluations after each move, the better move where one was missed, and the
    // players' accuracy.
    pub fn from_lichess(moves: Vec<Move>, sans: Vec<String>, start: &Chess, evals: &[(Option<i64>, Option<i64>, Option<String>)], accuracy: (Option<i64>, Option<i64>)) -> Review {
        let mut r = Review::new(moves, sans, start.turn(), "análisis del ordenador de Lichess".into());
        r.alive.store(false, Ordering::Relaxed);
        r.evals[0] = Some(Score::Cp(15));
        let mut pos = start.clone();
        for (i, m) in r.moves.clone().iter().enumerate() {
            let before = pos.clone();
            pos.play_unchecked(m);
            let Some((cp, mate, best)) = evals.get(i) else { break };
            r.evals[i + 1] = match (mate, cp) {
                (Some(m), _) => Some(Score::Mate(*m)),
                (None, Some(c)) => Some(Score::Cp(*c)),
                _ if pos.is_checkmate() => Some(Score::Cp(if pos.turn() == Color::White { -MATED } else { MATED })),
                _ => None,
            };
            r.best[i] = best.as_ref().and_then(|u| san_of(&before, u));
        }
        r.lichess_accuracy = accuracy;
        r.derive();
        r
    }

    pub fn total(&self) -> usize {
        self.evals.len()
    }
    pub fn done(&self) -> usize {
        self.evals.iter().filter(|e| e.is_some()).count()
    }
    pub fn running(&self) -> bool {
        self.alive.load(Ordering::Relaxed) && self.done() < self.total()
    }
    // Whether it speaks about these moves: the line on the board starts with the one analysed, up to a point.
    pub fn covers(&self, moves: &[Move], ply: usize) -> bool {
        ply <= self.moves.len() && moves.len() >= ply && self.moves[..ply] == moves[..ply]
    }

    pub fn set(&mut self, i: usize, score: Score, best: Option<String>) {
        if i < self.evals.len() {
            self.evals[i] = Some(score);
            self.best[i] = best;
            self.derive();
        }
    }

    // The judgments, the counts, the accuracy: from whatever evaluations are there.
    pub fn derive(&mut self) {
        let n = self.moves.len();
        let mut white = Side::default();
        let mut black = Side::default();
        let mut losses: [Vec<i64>; 2] = [vec![], vec![]];
        let mut accs: [Vec<(f64, f64)>; 2] = [vec![], vec![]];
        // win percentages from white, for the weights
        let wins: Vec<Option<f64>> = self.evals.iter().map(|e| e.as_ref().map(|s| 50.0 + 50.0 * chances(s))).collect();
        let window = (n / 10).clamp(2, 8);
        for i in 0..n {
            let mover = if (i % 2 == 0) == (self.start_turn == Color::White) { Color::White } else { Color::Black };
            let (Some(before), Some(after)) = (&self.evals[i], &self.evals[i + 1]) else {
                self.judgments[i] = None;
                continue;
            };
            let pov = if mover == Color::White { 1.0 } else { -1.0 };
            let delta = pov * (chances(before) - chances(after));
            let played_best = self.best[i].as_deref().is_some_and(|b| self.sans.get(i).is_some_and(|s| s.trim_end_matches(['+', '#']) == b.trim_end_matches(['+', '#'])));
            let j = if played_best {
                None
            } else if delta >= 0.3 {
                Some(Judgment::Blunder)
            } else if delta >= 0.2 {
                Some(Judgment::Mistake)
            } else if delta >= 0.1 {
                Some(Judgment::Inaccuracy)
            } else {
                None
            };
            self.judgments[i] = j;
            let side = if mover == Color::White { &mut white } else { &mut black };
            match j {
                Some(Judgment::Inaccuracy) => side.inaccuracies += 1,
                Some(Judgment::Mistake) => side.mistakes += 1,
                Some(Judgment::Blunder) => side.blunders += 1,
                None => {}
            }
            let k = usize::from(mover == Color::Black);
            let loss = (pov as i64 * (cp_capped(before) - cp_capped(after))).max(0);
            losses[k].push(loss);
            // Lichess's accuracy of a move, from the mover's win percentage before and after
            let (wb, wa) = (50.0 + 50.0 * pov * chances(before), 50.0 + 50.0 * pov * chances(after));
            let acc = (103.166_810_071_164_9 * (-0.043_544_153_867_539_51 * (wb - wa).max(0.0)).exp() - 3.166_924_740_191_411 + 1.0).clamp(0.0, 100.0);
            // weighted by how unsettled the game was around it
            let lo = i.saturating_sub(window / 2);
            let around: Vec<f64> = wins[lo..(lo + window).min(wins.len())].iter().flatten().copied().collect();
            let mean = around.iter().sum::<f64>() / around.len().max(1) as f64;
            let sd = (around.iter().map(|w| (w - mean).powi(2)).sum::<f64>() / around.len().max(1) as f64).sqrt();
            accs[k].push((acc, sd.clamp(0.5, 12.0)));
        }
        for (k, side) in [&mut white, &mut black].into_iter().enumerate() {
            if !losses[k].is_empty() {
                side.acpl = Some((losses[k].iter().sum::<i64>() as f64 / losses[k].len() as f64).round() as i64);
                let weighted = accs[k].iter().map(|(a, w)| a * w).sum::<f64>() / accs[k].iter().map(|(_, w)| w).sum::<f64>();
                let harmonic = accs[k].len() as f64 / accs[k].iter().map(|(a, _)| 1.0 / a.max(1.0)).sum::<f64>();
                side.accuracy = Some(((weighted + harmonic) / 2.0).round() as i64);
            }
        }
        if let Some(a) = self.lichess_accuracy.0 {
            white.accuracy = Some(a);
        }
        if let Some(a) = self.lichess_accuracy.1 {
            black.accuracy = Some(a);
        }
        self.white = white;
        self.black = black;
    }

    // What Lichess says under a move: "Error. Lo mejor era Nf3."
    pub fn comment(&self, i: usize) -> Option<String> {
        let j = (*self.judgments.get(i)?)?;
        Some(match self.best.get(i).cloned().flatten() {
            Some(b) => format!("{}. Lo mejor era {b}.", j.name()),
            None => format!("{}.", j.name()),
        })
    }
}

pub fn san_of(pos: &Chess, uci: &str) -> Option<String> {
    let m = UciMove::from_ascii(uci.as_bytes()).ok()?.to_move(pos).ok()?;
    let mut p = pos.clone();
    Some(SanPlus::from_move_and_play_unchecked(&mut p, &m).to_string())
}

// Goes through every position with Stockfish, sending each result as it comes. Stops when `alive` goes false.
pub fn run(positions: Vec<Chess>, alive: Arc<AtomicBool>, each: impl Fn(usize, Score, Option<String>) + Send + 'static, failed: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let Some(mut engine) = crate::engine::Searcher::start() else { return failed() };
        for (i, pos) in positions.iter().enumerate() {
            if !alive.load(Ordering::Relaxed) {
                return;
            }
            let white = pos.turn() == Color::White;
            let (score, best) = if pos.is_checkmate() {
                (Score::Cp(if white { -MATED } else { MATED }), None)
            } else if pos.legal_moves().is_empty() || pos.is_insufficient_material() {
                (Score::Cp(0), None)
            } else {
                let fen = shakmaty::fen::Fen::from_position(pos.clone(), shakmaty::EnPassantMode::Legal).to_string();
                let Some((info, best)) = engine.eval(&fen, DEPTH) else { return failed() };
                let flip = if white { 1 } else { -1 };
                let score = match (info.mate, info.cp) {
                    (Some(m), _) => Score::Mate(m * flip),
                    (None, Some(c)) => Score::Cp(c * flip),
                    _ => Score::Cp(0),
                };
                (score, san_of(pos, &best))
            };
            each(i, score, best);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(sans: &[&str]) -> (Vec<Move>, Vec<String>) {
        let mut pos = Chess::default();
        let mut moves = vec![];
        for s in sans {
            let m = s.parse::<SanPlus>().unwrap().san.to_move(&pos).unwrap();
            pos.play_unchecked(&m);
            moves.push(m);
        }
        (moves, sans.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn judges_moves_as_lichess_does() {
        let (moves, sans) = line(&["e4", "e5", "Qh5", "Ke7", "Qxe5#"]);
        let mut r = Review::new(moves, sans, Color::White, "t".into());
        for (i, cp) in [20, 25, 30, -60, 900].into_iter().enumerate() {
            r.set(i, Score::Cp(cp), Some("Nf3".into()));
        }
        r.set(5, Score::Cp(MATED), None);
        // Qh5: +0.30 to -0.60 for white is an inaccuracy; Ke7 (-0.60 to +9.00) a blunder
        assert_eq!(r.judgments[2], Some(Judgment::Inaccuracy));
        assert_eq!(r.judgments[3], Some(Judgment::Blunder));
        assert_eq!(r.judgments[0], None);
        assert_eq!((r.white.inaccuracies, r.black.blunders), (1, 1));
        assert!(r.white.accuracy.unwrap() > r.black.accuracy.unwrap());
        assert_eq!(r.comment(3).unwrap(), "Error grave. Lo mejor era Nf3.");
        assert_eq!(Score::Cp(MATED).text(), "1-0");
        assert!(r.covers(&r.moves.clone()[..3], 3));
        assert!(!r.running());
    }
}

#[cfg(test)]
mod live {
    // cargo test live_review -- --ignored: Stockfish goes through a short game and finds the blunder
    #[test]
    #[ignore]
    fn live_review() {
        use super::*;
        let sans = ["e4", "e5", "Bc4", "Nc6", "Qh5", "Nf6", "Qxf7#"];
        let mut pos = Chess::default();
        let mut positions = vec![pos.clone()];
        let mut moves = vec![];
        for s in sans {
            let m = s.parse::<SanPlus>().unwrap().san.to_move(&pos).unwrap();
            pos.play_unchecked(&m);
            positions.push(pos.clone());
            moves.push(m);
        }
        let mut r = Review::new(moves, sans.iter().map(|s| s.to_string()).collect(), Color::White, "t".into());
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::time::Instant::now();
        run(positions, r.alive.clone(), move |i, s, b| { let _ = tx.send((i, s, b)); }, || panic!("no stockfish"));
        for (i, s, b) in rx.iter().take(8) {
            r.set(i, s, b);
        }
        println!("{:?} in {:?}", r.judgments, t.elapsed());
        assert_eq!(r.judgments[5], Some(Judgment::Blunder), "Nf6??");
        println!("{}", r.comment(5).unwrap());
    }
}
