// jaque: Lichess in the terminal. Sign in with your account, seek a game, play Stockfish or a friend, with the board
// drawn in pixel art when there is room. Built like rymus: threads send messages to one main loop, only the main loop
// touches the state, and only the lines that changed are written.
//
// Where things are (each file starts by saying what it does):
mod app; //     the state, keys, mouse, what happens on each message
mod render; //  the whole screen as one string
mod board; //   the board: drawn pieces, symbols or letters
mod pieces; //  the pieces as shapes, rasterized at any size
mod puzzle; //  Lichess's puzzles: the one of the day and random ones, solved on the analysis board
mod image; //   the board as a real image, through the kitty graphics protocol
mod view3d; //  the board in 3D: a camera that turns around it
mod game; //    one game: moves, positions, clocks, how it ended
mod analysis; // the analysis board: a line of moves to walk through and change, with its evaluation
mod review; //  the computer's analysis of a whole game: every move judged, as on Lichess
mod engine; //  Stockfish on this computer, over UCI
mod lichess; // the Lichess API and its streams
mod auth; //    signing in with Lichess (OAuth PKCE)
mod errlog; //  what went wrong, in ~/.jaque/errors.log
mod store; //   the token and the settings, in ~/.jaque
mod ui; //      frames, tab bar, hints, modals, text widths

use app::{App, Msg};
use crossterm::event::{self, Event};
use crossterm::terminal;
use std::io::Write;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(40); // clocks, notes, the camera easing
const FRAME: Duration = Duration::from_millis(8); // while a move flies: about 120 frames a second, as fast as screens go

// Alt screen, hidden cursor, autowrap off, mouse clicks (SGR), focus reports, and keys with Cmd told apart (the kitty
// keyboard protocol's first level only, so typed text, accents included, still arrives as text). Restored when
// dropped, even on a panic.
struct Screen;
impl Screen {
    fn enter() -> std::io::Result<Screen> {
        terminal::enable_raw_mode()?;
        let mut out = std::io::stdout();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[2J\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[>1u")?;
        out.flush()?;
        Ok(Screen)
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let mut out = std::io::stdout();
        let _ = out.write_all(image::CLEAR.as_bytes());
        let _ = out.write_all(b"\x1b[<u");
        let _ = out.write_all(b"\x1b[?1004l\x1b[?1002l\x1b[?1000l\x1b[?1006l\x1b[?7h\x1b[?25h\x1b[?1049l\x1b]2;\x07");
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
    }
}

// Only the lines that differ from what is on screen are written, each at its own row.
fn changes(frame: &str, shown: &mut Vec<String>) -> String {
    let lines: Vec<&str> = frame.strip_prefix("\x1b[H").unwrap_or(frame).split("\r\n").collect();
    shown.resize(lines.len(), String::new());
    let mut out = String::new();
    for (row, (line, old)) in lines.into_iter().zip(shown).enumerate() {
        if line != old {
            out += &format!("\x1b[{};1H\x1b[0m{line}", row + 1);
            *old = line.to_string();
        }
    }
    out
}

const HELP: &str = "jaque: Lichess en la terminal

  jaque                  abre jaque (la primera vez, entras con tu cuenta de Lichess)
  jaque --token TOKEN    entra con un token personal (permisos board:play, challenge:read, challenge:write)
  jaque logout           sale de la cuenta y revoca el token
  jaque --version

Dentro, ? muestra todas las teclas. Los datos viven en ~/.jaque (JAQUE_HOME lo cambia).
";

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("help" | "-h" | "--help") => {
            print!("{HELP}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("jaque {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--token") => {
            let token = args.next().ok_or("falta el token: jaque --token lip_…")?;
            store::save_token(&token).map_err(|e| e.to_string())?;
            println!("Token guardado en {}", store::home().join("token").display());
        }
        Some("logout") => {
            if let Some(token) = store::token() {
                let _ = lichess::Api::new(&token).delete("/api/token");
            }
            store::forget_token();
            println!("Saliste de la cuenta.");
            return Ok(());
        }
        Some(other) => return Err(format!("no conozco «{other}»\n\n{HELP}")),
        None => {}
    }

    errlog::start(&store::home());
    let (tx, rx) = mpsc::channel::<Msg>();
    let mut app = App::new(tx.clone(), store::Config::load());
    if let Some(token) = store::token() {
        app.start_session(&token);
    }
    // after Cmd Shift R: the tab it was on, and what was open there
    if let Some(state) = store::take_restart() {
        app.resume(&state);
    }
    let screen = Screen::enter().map_err(|e| e.to_string())?;

    let input = tx;
    std::thread::spawn(move || loop {
        let msg = match event::read() {
            Ok(Event::Key(k)) => Msg::Key(k),
            Ok(Event::Mouse(m)) => Msg::Mouse(m),
            Ok(Event::Resize(..)) => Msg::Resize,
            Ok(Event::FocusGained) => Msg::Focus(true),
            Ok(Event::FocusLost) => Msg::Focus(false),
            Ok(_) => continue,
            Err(_) => Msg::Quit, // the terminal is gone
        };
        let gone = matches!(msg, Msg::Quit);
        if input.send(msg).is_err() || gone {
            break;
        }
    });

    let mut on_screen: Vec<String> = Vec::new();
    let mut next_tick = Instant::now() + TICK;
    let mut dirty = true;
    let mut repainted = Instant::now();
    let mut drawn = Instant::now();
    while !app.quit {
        let wake = if app.animating() { next_tick.min(drawn + FRAME) } else { next_tick };
        match rx.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(m) => {
                let mut next = Some(m);
                while let Some(m) = next {
                    // a key repaints every line now and then (the terminal may have been cleared by hand)
                    if matches!(m, Msg::Key(_)) && repainted.elapsed() > Duration::from_secs(1) {
                        on_screen.clear();
                        repainted = Instant::now();
                    }
                    if matches!(m, Msg::Resize) {
                        on_screen.clear();
                    }
                    dirty |= app.handle(m);
                    next = rx.try_recv().ok();
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= next_tick {
            dirty |= app.tick();
            next_tick = Instant::now() + TICK;
        }
        if app.animating() && drawn.elapsed() >= FRAME {
            dirty |= app.tick_frame();
        }
        if dirty && !app.quit {
            dirty = false;
            let (w, h) = terminal::size().unwrap_or((80, 24));
            // how big a cell is in pixels, for the board as an image
            app.cell_px = terminal::window_size().ok().filter(|s| s.width > 0 && s.height > 0 && s.columns > 0 && s.rows > 0).map(|s| (s.width as f64 / s.columns as f64, s.height as f64 / s.rows as f64));
            let frame = app.render(w as usize, h as usize);
            drawn = Instant::now();
            let mut out = std::io::stdout().lock();
            // one synchronized update: the terminal shows the whole frame at once, the new board image in the same
            // instant the old one goes, so nothing flickers in between
            let mut bytes = String::from("\x1b[?2026h");
            bytes += &changes(&frame, &mut on_screen);
            for extra in app.out.drain(..) {
                bytes += &extra;
            }
            bytes += "\x1b[?2026l";
            if out.write_all(bytes.as_bytes()).and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    let restart = app.restart;
    drop(app);
    drop(screen);
    if restart {
        // Cmd Shift R: start again in place (a new build, a fresh state), back where it was
        use std::os::unix::process::CommandExt;
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let error = std::process::Command::new(program).args(std::env::args_os().skip(1)).exec();
        return Err(format!("no se pudo reiniciar jaque: {error}"));
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_changed_lines_are_written() {
        let mut shown = Vec::new();
        assert_eq!(super::changes("\x1b[Ha\r\nb", &mut shown), "\x1b[1;1H\x1b[0ma\x1b[2;1H\x1b[0mb");
        assert_eq!(super::changes("\x1b[Ha\r\nc", &mut shown), "\x1b[2;1H\x1b[0mc");
    }
}
