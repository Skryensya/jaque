// Stockfish on this computer, over UCI: three lines at once (MultiPV), each sent back as it deepens. Only ever for
// the analysis board, never for a game being played.
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};

// Where Stockfish is: on the PATH, or where Homebrew and Linux put it.
pub fn find() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/games"].map(PathBuf::from))
        .map(|d| d.join("stockfish"))
        .find(|p| p.is_file())
}

// What a line says: the evaluation from the side to move (centipawns, or mate in n), how deep, and its moves.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub multipv: usize,
    pub depth: u32,
    pub cp: Option<i64>,
    pub mate: Option<i64>,
    pub pv: Vec<String>,
}

pub fn parse(line: &str) -> Option<Info> {
    if !line.starts_with("info ") || !line.contains(" pv ") {
        return None;
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    let after = |key: &str| words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1));
    let pv_at = words.iter().position(|w| *w == "pv")?;
    Some(Info {
        multipv: after("multipv").and_then(|v| v.parse().ok()).unwrap_or(1),
        depth: after("depth")?.parse().ok()?,
        cp: if words.contains(&"cp") { after("cp").and_then(|v| v.parse().ok()) } else { None },
        mate: if words.contains(&"mate") { after("mate").and_then(|v| v.parse().ok()) } else { None },
        pv: words[pv_at + 1..].iter().map(|s| s.to_string()).collect(),
    })
}

pub struct Engine {
    stdin: ChildStdin,
    child: Child,
    pub name: String,
}

impl Engine {
    // Starts it; every line it finds goes to `each`, from a thread of its own.
    pub fn start(each: impl Fn(Info) + Send + 'static) -> Option<Engine> {
        let mut child = Command::new(find()?).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1));
        writeln!(stdin, "uci\nsetoption name MultiPV value 3\nsetoption name Threads value {threads}\nsetoption name Hash value 128\nisready").ok()?;
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(name) = line.strip_prefix("id name ") {
                    let _ = tx.send(name.to_string());
                } else if let Some(info) = parse(&line) {
                    each(info);
                }
            }
        });
        let name = rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or_else(|_| "Stockfish".into());
        Some(Engine { stdin, child, name })
    }
    pub fn analyse(&mut self, fen: &str) {
        let _ = writeln!(self.stdin, "stop\nposition fen {fen}\ngo depth 26");
    }
    pub fn stop(&mut self) {
        let _ = writeln!(self.stdin, "stop");
    }
}

// One position at a time, waiting for each answer: for going through a whole game (the computer's analysis).
pub struct Searcher {
    stdin: ChildStdin,
    child: Child,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Searcher {
    pub fn start() -> Option<Searcher> {
        let mut child = Command::new(find()?).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1));
        writeln!(stdin, "uci\nsetoption name Threads value {threads}\nsetoption name Hash value 64\nisready").ok()?;
        let (tx, lines) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        while lines.recv_timeout(std::time::Duration::from_secs(5)).ok()? != "readyok" {}
        Some(Searcher { stdin, child, lines })
    }
    // The evaluation of a position (from the side to move) and the best move, to a depth.
    pub fn eval(&mut self, fen: &str, depth: u32) -> Option<(Info, String)> {
        writeln!(self.stdin, "position fen {fen}\ngo depth {depth}").ok()?;
        let mut last = None;
        loop {
            let line = self.lines.recv_timeout(std::time::Duration::from_secs(30)).ok()?;
            if let Some(rest) = line.strip_prefix("bestmove ") {
                let best = rest.split_whitespace().next().unwrap_or("").to_string();
                return last.map(|i| (i, best));
            }
            if let Some(i) = parse(&line).filter(|i| i.multipv == 1) {
                last = Some(i);
            }
        }
    }
}

impl Drop for Searcher {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.child.kill();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.child.kill();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_its_lines() {
        let i = super::parse("info depth 10 seldepth 18 multipv 2 score cp -27 nodes 34485 nps 1 time 146 pv c7c5 g1f3").unwrap();
        assert_eq!((i.multipv, i.depth, i.cp, i.mate, i.pv.len()), (2, 10, Some(-27), None, 2));
        let m = super::parse("info depth 20 multipv 1 score mate -3 nodes 1 pv e1e2").unwrap();
        assert_eq!(m.mate, Some(-3));
        assert!(super::parse("info string NNUE enabled").is_none());
    }
}
