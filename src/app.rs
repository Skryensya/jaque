// The App: its state and everything it does. Every message (a key, a click, a line from Lichess, the answer of a
// slow call) arrives in `handle`, on the main thread; anything slow runs on a thread of its own and comes back as
// `Msg::Apply`, a closure that changes the state. The screen never waits on the network.
use crate::board;
use crate::game::{self, Game, Notation};
use crate::analysis::Analysis;
use crate::engine::Engine;
use crate::lichess::Past;
use crate::view3d::{Camera, Proj};
use crate::lichess::{Account, Api, Challenge, Ongoing};
use crate::store::{self, Config, SETTINGS};
use crate::ui::{self, Rgb};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::Value;
use shakmaty::{CastlingSide, Color, Move, Position, Role, Square};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Msg {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Resize,
    Focus(bool),
    Apply(Box<dyn FnOnce(&mut App) + Send>),
    Event(Value),         // from the account's event stream
    GameLine(u64, Value), // from the open game's stream, by its generation
    GameClosed(u64),
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    Game,
    History,
    Analysis,
    Config,
}

// Clocks offered for a game against Stockfish or a friend, in minutes and seconds of increment; (0, 0) has none.
// Lichess sorts clocks by minutes×60 + 40×increment: under 180 s is bullet, which apps cannot play. Against
// Stockfish or a friend blitz is allowed, so the fastest here are 1+3 (180 s) and 2+2 (200 s).
pub const CLOCKS: [(u32, u32); 12] = [(1, 3), (2, 2), (3, 0), (3, 2), (5, 0), (5, 3), (10, 0), (10, 5), (15, 10), (30, 0), (30, 20), (0, 0)];
// What a seek may ask for: Lichess lets apps seek rapid and classical games only.
// A seek has to be rapid (480 s or more): 5+5 (500 s), 6+3 (480 s) and 8+0 (480 s) are the fastest.
pub const SEEKS: [(u32, u32); 8] = [(5, 5), (6, 3), (8, 0), (10, 0), (10, 5), (15, 10), (30, 0), (30, 20)];
pub const SIDES: [(&str, &str); 3] = [("al azar", "random"), ("blancas", "white"), ("negras", "black")];

pub fn clock_name((m, s): (u32, u32)) -> String {
    if m == 0 { "sin reloj".into() } else { format!("{m}+{s}") }
}
fn seek_name((m, s): (u32, u32)) -> String {
    format!("{} {m}+{s}", if m >= 25 { "Clásica" } else { "Rápida" })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Head(&'static str),
    Board,
    History,
    Daily,
    Puzzle,
    Game(usize),
    Challenge(usize),
    Info(String),
}
impl Row {
    pub fn selectable(&self) -> bool {
        !matches!(self, Row::Head(_) | Row::Info(_))
    }
}

// Inicio's left side, as on Lichess: quick pairing tiles (the seeks, then one to choose everything), and under them
// the three ways to set up a game of your own.
pub const TILES: usize = SEEKS.len() + 1;
pub const ACTIONS: [(&str, &str); 3] = [("Crear partida", "buscar rival a tu medida"), ("Retar a un amigo", "por su nombre en Lichess"), ("Jugar con el ordenador", "Stockfish, del nivel 1 al 8")];

// A game set up before it starts: what kind, and the options it has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetupKind {
    Seek,
    Ai,
    Friend,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetupField {
    Kind,
    Name,
    Clock,
    Level,
    Side,
    Rated,
    Go,
}
pub struct Setup {
    pub kind: SetupKind,
    pub row: usize,
    pub name: String,
}
impl Setup {
    pub fn fields(&self) -> Vec<SetupField> {
        use SetupField::*;
        match self.kind {
            SetupKind::Seek => vec![Kind, Clock, Rated, Go],
            SetupKind::Ai => vec![Kind, Level, Clock, Side, Go],
            SetupKind::Friend => vec![Kind, Name, Clock, Side, Rated, Go],
        }
    }
    pub fn field(&self) -> SetupField {
        let f = self.fields();
        f[self.row.min(f.len() - 1)]
    }
    pub fn title(&self) -> &'static str {
        match self.kind {
            SetupKind::Seek => "Crear partida",
            SetupKind::Ai => "Jugar con el ordenador",
            SetupKind::Friend => "Retar a un amigo",
        }
    }
    pub fn go(&self) -> &'static str {
        match self.kind {
            SetupKind::Seek => "Buscar rival",
            SetupKind::Ai => "Jugar",
            SetupKind::Friend => "Enviar desafío",
        }
    }
}

// A move made in advance, as on Lichess: squares (chosen on the board, or typed and understood), or what was typed
// when it cannot be read yet (Nxe5 onto a square still empty).
#[derive(Clone, Debug, PartialEq)]
pub enum Premove {
    Squares(Square, Square, Option<Role>),
    Text(String),
}

// A line of the game's chat: yours, your opponent's, or Lichess's own (a takeback sent, a draw offered).
#[derive(Clone, Debug)]
pub struct ChatLine {
    pub user: String,
    pub text: String,
    pub mine: bool,
    pub system: bool,
}

#[derive(Clone)]
enum Again {
    Seek(u32, u32),
    Ai,
    Friend(String),
}

pub enum Waiting {
    Seek(Arc<AtomicBool>),
    Challenge(Option<String>),
    Ai,
    Accept,
}
pub struct Wait {
    pub kind: Waiting,
    pub what: String,
    pub since: Instant,
}

#[derive(PartialEq, Eq)]
pub enum FieldFor {
    Chat,
    Token,
}
pub struct Field {
    pub label: &'static str,
    pub text: String,
    pub purpose: FieldFor,
}

pub enum Ask {
    Resign,
    Abort,
    Promote(Square, Square),
    Quit,
    Logout,
}
pub struct Modal {
    pub title: String,
    pub text: Vec<String>,
    pub buttons: Vec<String>,
    pub chosen: usize,
    pub danger: bool,
    pub ask: Ask,
}

pub enum Login {
    Idle,
    Waiting { url: String, cancel: Arc<AtomicBool> },
}

// Where things were drawn, so a click can find what is under it.
#[derive(Default)]
pub struct Hits {
    pub tabs: Vec<(usize, usize, Tab)>,
    pub board: Option<(usize, usize, usize, usize, bool, bool)>, // x, y, square columns, rows, coords, white at the bottom
    pub board3d: Option<(usize, usize, Proj, f64, f64)>,         // where the 3D view starts, its camera, its units per cell
    pub rows: Vec<(usize, usize, usize, usize, usize)>,          // y, x from, x to, column, row
    pub settings: Vec<(usize, usize)>,                           // y, setting
}

pub struct App {
    pub tx: Sender<Msg>,
    pub cfg: Config,
    pub api: Option<Api>,
    pub me: Option<Account>,
    session: Arc<AtomicBool>,
    pub tab: Tab,
    pub quit: bool,
    pub restart: bool, // and start again in place (Cmd Shift R)
    // Inicio
    pub col: usize,
    pub sel: [usize; 2],
    pub level: usize,
    pub clock: usize,
    pub rated: bool,
    pub side: usize,
    pub playing: Vec<Ongoing>,
    pub challenges: Vec<Challenge>,
    playing_at: Instant,
    pub wait: Option<Wait>,
    again: Option<Again>,
    // the game
    pub game: Option<Game>,
    pub opening: Option<String>,
    gen: u64,
    stop: Option<Arc<AtomicBool>>,
    pub cursor: Square,
    pub selected: Option<Square>,
    pub flip: bool,
    pub entry: String,           // the move (or :command) being typed
    pub entry_focus: bool,       // in cursor mode, after /
    pub premove: Option<Premove>, // made while it was not your turn, played as soon as it is
    pub chat: Vec<ChatLine>,
    // the history and the analysis board
    pub history: Vec<Past>,
    pub hist_sel: usize,
    pub hist_loading: bool,
    history_wanted: bool, // asked for before the account was known (after a restart)
    hist_done: bool,
    pub analysis: Option<Analysis>,
    pub daily: Option<Value>,                        // today's puzzle, as Lichess gave it
    pub solved: Vec<(String, i64, &'static str)>,    // the puzzles of this session: id, rating, how it went
    pub puzzle_loading: bool,
    engine: Option<Engine>,
    engine_tried: bool,
    from_tab: Tab,
    pub board_x0: usize, // where the board starts across, when something goes left of it (the evaluation bar)
    pub cam: Camera,
    cam_target: Camera,
    cam_view: usize,                         // which of the views below the camera went to last
    drag: Option<(usize, usize, Camera, bool)>, // a press on the 3D board: where, the camera then, whether it moved
    pub slide: Option<(board::Motion, Instant)>,
    pub cell_px: Option<(f64, f64)>, // a cell's size in pixels, when the terminal says
    pub img: Option<(u64, u32)>,     // the board image on screen: what it shows, and its id
    pub img_used: bool,              // whether this frame drew it
    pub img_seq: u32,                // how many images have been sent, for fresh ids
    pub img_pending: Option<crate::image::Pending>, // sent, to be shown on the next frame
    pub img_trash: Option<u32>,                     // under the one shown, to go on the next frame
    pub sprites: std::collections::HashMap<(Role, bool, (usize, usize)), u32>, // pieces sent as images, by size
    pub placed: Vec<(u32, u32)>,                    // the sprites on screen: placement, image
    // over everything
    pub field: Option<Field>,
    pub setup: Option<Setup>,
    pub seek_clock: usize, // the clock a seek of your own asks for, in SEEKS
    pub modal: Option<Modal>,
    pub help: bool,
    pub note: Option<(String, Instant, bool)>,
    pub focused: bool,
    pub cfg_row: usize,
    pub login: Login,
    pub out: Vec<String>, // escape sequences for the terminal: notifications, the title, the bell
    pub hits: Hits,
    pub title: String,
    connected_at: Instant,
    known: HashSet<String>,
}

const NOTE_LASTS: Duration = Duration::from_secs(5);
pub const SLIDE: Duration = Duration::from_millis(300);

// What can be typed after ":" in a game, with what it does.
pub const COMMANDS: [(&str, &str); 15] = [
    ("analizar", "abrir la partida terminada en el tablero de análisis"),
    ("chat", "escribir al rival (:chat hola)"),
    ("tablas", "ofrecer o aceptar tablas"),
    ("no", "rechazar tablas o deshacer"),
    ("deshacer", "pedir o dejar deshacer"),
    ("rendirse", "rendirse"),
    ("abortar", "abortar la partida"),
    ("girar", "girar el tablero"),
    ("vista", "plana o 3D"),
    ("reclamar", "reclamar la victoria"),
    ("lichess", "abrir en Lichess"),
    ("otra", "otra partida igual"),
    ("inicio", "volver a Inicio"),
    ("teclas", "todas las teclas"),
    ("salir", "salir de jaque"),
];

// The views the camera goes through with < and >: a name, the turn from your side, the height, how close.
pub const CAMERA_VIEWS: [(&str, f64, f64, f64); 6] = [
    ("detrás", 0.0, 52.0, 1.0),
    ("esquina", 45.0, 40.0, 1.05),
    ("lateral", 90.0, 32.0, 1.1),
    ("a ras del tablero", 0.0, 22.0, 1.15),
    ("desde arriba", 0.0, 86.0, 0.95),
    ("esquina opuesta", -45.0, 40.0, 1.05),
];

#[derive(Clone, Copy)]
enum Act {
    Draw,
    Decline,
    Takeback,
    Resign,
    Abort,
    Flip,
    View,
    Claim,
    Lichess,
    Again,
    Home,
    Help,
    Quit,
    Chat,
    Analyse,
    Rotate(f64),
    Tilt(f64),
    Zoom(f64),
    CamView(i64), // the next (1) or previous (-1) of the camera's views
    CamReset,
}

impl App {
    pub fn new(tx: Sender<Msg>, cfg: Config) -> App {
        let level = cfg.get_raw("level").and_then(|v| v.parse().ok()).unwrap_or(3usize).clamp(1, 8);
        let clock = cfg.get_raw("clock").and_then(|v| v.parse().ok()).unwrap_or(5usize).min(CLOCKS.len() - 1);
        let rated = cfg.get_raw("rated") != Some("no");
        let side = cfg.get_raw("side").and_then(|v| v.parse().ok()).unwrap_or(0usize).min(2);
        let seek_clock = cfg.get_raw("seek").and_then(|v| v.parse().ok()).unwrap_or(3usize).min(SEEKS.len() - 1);
        let pitch = cfg.get_raw("pitch").and_then(|v| v.parse().ok()).unwrap_or(52.0f64).clamp(20.0, 88.0);
        let mut app = App {
            tx,
            cfg,
            api: None,
            me: None,
            session: Arc::new(AtomicBool::new(false)),
            tab: Tab::Home,
            quit: false,
            restart: false,
            col: 0,
            sel: [3, 1],
            level,
            clock,
            rated,
            side,
            playing: vec![],
            challenges: vec![],
            playing_at: Instant::now(),
            wait: None,
            again: None,
            game: None,
            opening: None,
            gen: 0,
            stop: None,
            cursor: Square::E2,
            selected: None,
            flip: false,
            entry: String::new(),
            entry_focus: false,
            premove: None,
            chat: vec![],
            history: vec![],
            hist_sel: 0,
            hist_loading: false,
            history_wanted: false,
            hist_done: false,
            analysis: None,
            daily: None,
            solved: vec![],
            puzzle_loading: false,
            engine: None,
            engine_tried: false,
            from_tab: Tab::Home,
            board_x0: 0,
            cam: Camera { yaw: 0.0, pitch: 52.0, zoom: 1.0 },
            cam_target: Camera { yaw: 0.0, pitch: 52.0, zoom: 1.0 },
            cam_view: 0,
            drag: None,
            slide: None,
            cell_px: None,
            img: None,
            img_used: false,
            img_seq: 0,
            img_pending: None,
            img_trash: None,
            sprites: std::collections::HashMap::new(),
            placed: vec![],
            field: None,
            setup: None,
            seek_clock: 0,
            modal: None,
            help: false,
            note: None,
            focused: true,
            cfg_row: 0,
            login: Login::Idle,
            out: vec![],
            hits: Hits::default(),
            title: String::new(),
            connected_at: Instant::now(),
            known: HashSet::new(),
        };
        app.seek_clock = seek_clock;
        app.cam.pitch = pitch;
        app.cam_target.pitch = pitch;
        let zoom = app.cfg.get_raw("zoom").and_then(|v| v.parse().ok()).unwrap_or(1.0f64).clamp(0.7, 2.0);
        app.cam.zoom = zoom;
        app.cam_target.zoom = zoom;
        app.apply_look();
        app
    }

    // Whether the screen should be drawn at its own pace: a move in flight, or a picture about to be swapped.
    pub fn animating(&self) -> bool {
        self.slide.is_some() || self.img_pending.is_some() || self.img_trash.is_some()
    }

    // The move being shown, part of the way through.
    pub fn anim(&self) -> Option<board::Anim> {
        self.slide.map(|(m, at)| board::Anim { m, t: (at.elapsed().as_secs_f64() / SLIDE.as_secs_f64()).min(1.0) })
    }

    pub fn notation(&self) -> Notation {
        match self.cfg.get("notation") {
            "española" => Notation::Spanish,
            "figuras" => Notation::Figurine,
            _ => Notation::English,
        }
    }
    pub fn input(&self) -> &'static str {
        self.cfg.get("input")
    }
    pub fn three_d(&self) -> bool {
        // Inside a desk without images, 3D in half blocks cannot be read in a window: the flat board, without
        // touching what is chosen.
        let plain_desk = std::env::var_os("DESK").is_some() && std::env::var_os("DESK_IMAGES").is_none();
        self.cfg.get("view") == "3d" && !plain_desk
    }
    // Whether the board goes as a real image: the terminal shows them and says how big its cells are.
    pub fn images(&self) -> bool {
        self.cell_px.is_some()
            && match self.cfg.get("graphics") {
                "imagen" => true,
                "texto" => false,
                _ => crate::image::supported(),
            }
    }
    // Whether keys go to the move being typed.
    pub fn entry_active(&self) -> bool {
        let board = (self.tab == Tab::Game && self.game.is_some()) || (self.tab == Tab::Analysis && self.analysis.is_some());
        board && (self.input() != "cursor" || self.entry_focus)
    }

    pub fn accent(&self) -> Rgb {
        ui::readable(store::accent_rgb(self.cfg.get("accent")))
    }
    pub fn apply_look(&self) {
        ui::set_light(self.cfg.get("mode") == "claro");
        ui::set_border(self.cfg.index("border"));
    }
    pub fn say(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now(), false));
    }
    pub fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        crate::errlog::error("jaque", &text);
        self.note = Some((text, Instant::now(), true));
    }
    // A macOS notification through the terminal (OSC 9, as Ghostty, iTerm and kitty read it), only while you are
    // looking elsewhere.
    fn notify(&mut self, text: &str) {
        if self.cfg.on("notify") && !self.focused {
            let clean: String = text.chars().filter(|c| !c.is_control()).collect();
            self.out.push(format!("\x1b]9;{clean}\x07"));
        }
    }

    // Runs `work` on its own thread with the API, then `done` back on the main one.
    fn bg<R: Send + 'static>(&self, work: impl FnOnce(&Api) -> R + Send + 'static, done: impl FnOnce(&mut App, R) + Send + 'static) {
        let Some(api) = self.api.clone() else { return };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = work(&api);
            let _ = tx.send(Msg::Apply(Box::new(move |app| done(app, r))));
        });
    }

    // ── the session ──────────────────────────────────────────────────────────────────────────────────────────────

    pub fn start_session(&mut self, token: &str) {
        self.session.store(false, Ordering::Relaxed);
        self.session = Arc::new(AtomicBool::new(true));
        self.api = Some(Api::new(token));
        self.connected_at = Instant::now();
        self.bg(
            |api| api.get("/api/account"),
            |app, r| match r {
                Ok(v) => {
                    let me = Account::from(&v);
                    if let Some(g) = &mut app.game {
                        g.me = if g.black.id == me.id.to_lowercase() { Color::Black } else { Color::White };
                    }
                    app.me = Some(me);
                    if std::mem::take(&mut app.history_wanted) {
                        let sel = app.hist_sel;
                        app.load_history(false);
                        app.hist_sel = sel;
                    }
                }
                Err(e) if e.unauthorized() => app.logged_out("La sesión de Lichess ya no vale: entra otra vez"),
                Err(e) => app.warn(e.to_string()),
            },
        );
        self.refresh_playing();
        self.load_daily(false);
        // the account's events: games starting and ending, challenges; reconnects on its own
        let (Some(api), alive, tx) = (self.api.clone(), self.session.clone(), self.tx.clone()) else { return };
        std::thread::spawn(move || {
            while alive.load(Ordering::Relaxed) {
                let r = api.stream("/api/stream/event", None, |item| {
                    if let Some(v) = item {
                        let _ = tx.send(Msg::Event(v));
                    }
                    alive.load(Ordering::Relaxed)
                });
                if let Err(e) = r {
                    if e.unauthorized() {
                        let _ = tx.send(Msg::Apply(Box::new(|app| app.logged_out("La sesión de Lichess ya no vale: entra otra vez"))));
                        return;
                    }
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }

    fn logged_out(&mut self, why: &str) {
        self.session.store(false, Ordering::Relaxed);
        self.stop_stream();
        self.api = None;
        self.me = None;
        self.game = None;
        self.opening = None;
        self.wait = None;
        self.playing.clear();
        self.challenges.clear();
        self.tab = Tab::Home;
        self.warn(why);
    }

    fn logout(&mut self) {
        self.bg(|api| api.delete("/api/token"), |_, _| {});
        store::forget_token();
        self.logged_out("Saliste de la cuenta");
    }

    fn start_login(&mut self) {
        match crate::auth::begin() {
            Ok(login) => {
                let cancel = Arc::new(AtomicBool::new(false));
                crate::auth::open_browser(&login.url);
                self.login = Login::Waiting { url: login.url.clone(), cancel: cancel.clone() };
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let r = login.wait(cancel);
                    let _ = tx.send(Msg::Apply(Box::new(move |app| {
                        app.login = Login::Idle;
                        match r {
                            Ok(token) => app.signed_in(&token),
                            Err(e) if e == "cancelado" => {}
                            Err(e) => app.warn(format!("No se pudo entrar: {e}")),
                        }
                    })));
                });
            }
            Err(e) => self.warn(format!("No se pudo esperar al navegador: {e}")),
        }
    }
    fn signed_in(&mut self, token: &str) {
        if let Err(e) = store::save_token(token) {
            self.warn(format!("No se pudo guardar el token: {e}"));
        }
        self.start_session(token);
        self.say("Listo, ya estás dentro");
    }

    pub fn refresh_playing(&mut self) {
        self.playing_at = Instant::now();
        self.bg(
            |api| api.get("/api/account/playing"),
            |app, r| {
                if let Ok(v) = r {
                    app.playing = v["nowPlaying"].as_array().map(|a| a.iter().filter_map(Ongoing::from).collect()).unwrap_or_default();
                    // yours to play first
                    app.playing.sort_by_key(|g| (!g.my_turn, g.seconds_left.unwrap_or(i64::MAX)));
                    for g in &app.playing {
                        app.known.insert(g.id.clone());
                    }
                    app.fix_sel(1);
                }
            },
        );
    }

    // ── messages ─────────────────────────────────────────────────────────────────────────────────────────────────

    pub fn handle(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Key(k) => self.key(k),
            Msg::Mouse(m) => self.mouse(m),
            Msg::Resize => true,
            Msg::Focus(on) => {
                self.focused = on;
                false
            }
            Msg::Apply(f) => {
                f(self);
                true
            }
            Msg::Event(v) => {
                self.event(&v);
                true
            }
            Msg::GameLine(gen, v) if gen == self.gen => {
                self.game_line(&v);
                true
            }
            Msg::GameClosed(gen) if gen == self.gen => {
                // the stream dropped while the game goes on: open it again in a moment
                let id = self.game.as_ref().filter(|g| !g.finished()).map(|g| g.id.clone()).or_else(|| self.opening.clone());
                if let Some(id) = id {
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(2));
                        let _ = tx.send(Msg::Apply(Box::new(move |app| {
                            if app.gen == gen {
                                app.open_game(&id, true);
                            }
                        })));
                    });
                }
                false
            }
            Msg::GameLine(..) | Msg::GameClosed(_) => false,
            Msg::Quit => {
                self.quit = true;
                true
            }
        }
    }

    // What moves by itself: clocks, the spinner, notes that expire, the list of games now and then.
    // Between ticks, while something moves: the move lands when its time is up, and the screen is drawn again.
    pub fn tick_frame(&mut self) -> bool {
        if self.slide.is_some_and(|(_, at)| at.elapsed() > SLIDE) {
            self.slide = None;
        }
        true
    }

    pub fn tick(&mut self) -> bool {
        let mut dirty = false;
        if self.note.as_ref().is_some_and(|n| n.1.elapsed() > NOTE_LASTS) {
            self.note = None;
            dirty = true;
        }
        if self.wait.is_some() || matches!(self.login, Login::Waiting { .. }) {
            dirty = true;
        }
        // the camera eases towards where it was sent, the last move slides
        let (dy, dp, dz) = (self.cam_target.yaw - self.cam.yaw, self.cam_target.pitch - self.cam.pitch, self.cam_target.zoom - self.cam.zoom);
        if dy.abs() > 0.2 || dp.abs() > 0.2 || dz.abs() > 0.004 {
            self.cam.yaw += dy * 0.3;
            self.cam.pitch += dp * 0.3;
            self.cam.zoom += dz * 0.3;
            dirty = true;
        } else if self.cam != self.cam_target {
            self.cam = self.cam_target;
            dirty = true;
        }
        if self.img_pending.is_some() || self.img_trash.is_some() {
            dirty = true; // so the picture just sent gets shown
        }
        if let Some((_, at)) = self.slide {
            if at.elapsed() > SLIDE {
                self.slide = None;
            }
            dirty = true;
        }
        if let Some(g) = &self.game {
            if self.tab == Tab::Game && (g.clock_running(Color::White) || g.clock_running(Color::Black) || g.gone.is_some()) {
                dirty = true;
            }
        }
        if self.puzzle_tick() {
            dirty = true;
        }
        if self.tab == Tab::Analysis && self.analysis.as_ref().is_some_and(|a| a.due.is_some_and(|d| Instant::now() >= d)) {
            self.evaluate();
            dirty = true;
        }
        if self.tab != Tab::Analysis {
            if let Some(e) = &mut self.engine {
                if std::mem::take(&mut self.engine_tried) {
                    e.stop(); // it thinks only while you look
                }
            }
        }
        if self.api.is_some() && self.tab == Tab::Home && self.playing_at.elapsed() > Duration::from_secs(30) {
            self.refresh_playing();
        }
        dirty
    }

    fn event(&mut self, v: &Value) {
        match v["type"].as_str().unwrap_or("") {
            "gameStart" => {
                let g = &v["game"];
                let id = g["gameId"].as_str().unwrap_or("").to_string();
                let opponent = Ongoing::from(g).map(|o| o.opponent).unwrap_or_default();
                let new = self.known.insert(id.clone());
                self.refresh_playing();
                let idle = self.game.as_ref().is_none_or(|g| g.finished()) && self.opening.is_none();
                if self.wait.is_some() {
                    self.end_wait();
                    self.open_game(&id, false);
                    self.notify(&format!("Empieza tu partida contra {opponent}"));
                } else if new && self.connected_at.elapsed() > Duration::from_secs(3) {
                    // started somewhere else (the website, a challenge you accepted on the phone)
                    if idle {
                        self.open_game(&id, false);
                    } else {
                        self.say(format!("Partida nueva contra {opponent} · está en Inicio"));
                    }
                    self.notify(&format!("Partida nueva contra {opponent}"));
                }
            }
            "gameFinish" => self.refresh_playing(),
            "challenge" => {
                let c = &v["challenge"];
                let mine = self.me.as_ref().is_some_and(|me| c["challenger"]["id"].as_str() == Some(me.id.as_str()));
                if let Some(ch) = Challenge::from(c).filter(|_| !mine) {
                    if !self.challenges.iter().any(|x| x.id == ch.id) {
                        let text = format!("{} te reta · {}", ch.from, ch.clock);
                        self.say(text.clone());
                        self.notify(&text);
                        self.challenges.push(ch);
                        self.fix_sel(1);
                    }
                }
            }
            "challengeCanceled" | "challengeDeclined" => {
                let c = &v["challenge"];
                let id = c["id"].as_str().unwrap_or("");
                self.challenges.retain(|x| x.id != id);
                self.fix_sel(1);
                let ours = matches!(&self.wait, Some(Wait { kind: Waiting::Challenge(Some(x)), .. }) if x == id);
                if ours && v["type"] == "challengeDeclined" {
                    self.wait = None;
                    let who = c["destUser"]["name"].as_str().unwrap_or("Tu rival");
                    let why = c["declineReason"].as_str().map_or(String::new(), |r| format!(": «{r}»"));
                    self.warn(format!("{who} rechazó el reto{why}"));
                }
            }
            _ => {}
        }
    }

    // ── the game's stream ────────────────────────────────────────────────────────────────────────────────────────

    fn stop_stream(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.gen += 1;
    }

    pub fn open_game(&mut self, id: &str, again: bool) {
        self.tab = Tab::Game;
        let open = self.game.as_ref().is_some_and(|g| g.id == id) || self.opening.as_deref() == Some(id);
        if open && !again && self.stop.is_some() {
            return;
        }
        self.stop_stream();
        if !open {
            self.game = None;
            self.selected = None;
            self.flip = false;
            self.entry.clear();
            self.premove = None;
            self.slide = None;
        }
        self.opening = Some(id.to_string());
        if !open {
            self.chat.clear();
            let (id, path) = (id.to_string(), format!("/api/board/game/{id}/chat"));
            self.bg(
                move |api| api.get(&path),
                move |app, r| {
                    let ours = app.game.as_ref().map(|g| g.id.as_str()).or(app.opening.as_deref()) == Some(id.as_str());
                    if let (true, Ok(v)) = (ours, r) {
                        let me = app.me.as_ref().map(|m| m.name.to_lowercase()).unwrap_or_default();
                        let old: Vec<ChatLine> = v.as_array().map_or(vec![], |a| {
                            a.iter()
                                .map(|l| {
                                    let user = l["user"].as_str().unwrap_or("").to_string();
                                    ChatLine { mine: user.to_lowercase() == me, system: user.eq_ignore_ascii_case("lichess"), text: l["text"].as_str().unwrap_or("").to_string(), user }
                                })
                                .collect()
                        });
                        let newer = std::mem::take(&mut app.chat);
                        app.chat = old;
                        app.chat.extend(newer);
                    }
                },
            );
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let (Some(api), tx, gen, path) = (self.api.clone(), self.tx.clone(), self.gen, format!("/api/board/game/stream/{id}")) else { return };
        std::thread::spawn(move || {
            let r = api.stream(&path, None, |item| {
                if let Some(v) = item {
                    let _ = tx.send(Msg::GameLine(gen, v));
                }
                !stop.load(Ordering::Relaxed)
            });
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if let Err(e) = r {
                let message = e.to_string();
                let _ = tx.send(Msg::Apply(Box::new(move |app| app.warn(message))));
            }
            let _ = tx.send(Msg::GameClosed(gen));
        });
    }

    fn game_line(&mut self, v: &Value) {
        match v["type"].as_str().unwrap_or("") {
            "gameFull" => {
                let me = self.me.as_ref().map_or(String::new(), |m| m.id.clone());
                let Some(g) = Game::from_full(v, &me) else { return };
                if g.variant != "standard" && g.variant != "fromPosition" {
                    self.warn("jaque juega ajedrez normal: esta variante se ve mejor en Lichess (o)");
                }
                let reopened = self.game.as_ref().is_some_and(|old| old.id == g.id);
                if !reopened {
                    self.cursor = if g.me == Color::White { Square::E2 } else { Square::E7 };
                    self.selected = None;
                    // the camera behind your pieces
                    let yaw = if g.me == Color::White { 0.0 } else { 180.0 };
                    self.cam.yaw = yaw;
                    self.cam_target.yaw = yaw;
                }
                self.opening = None;
                self.game = Some(g);
            }
            "gameState" => {
                let Some(g) = &mut self.game else { return };
                let (was_mine, was_over) = (g.my_turn(), g.finished());
                let new = g.apply_state(v);
                if new > 0 {
                    if let Some(m) = g.last_motion() {
                        self.slide = Some((m, Instant::now()));
                    }
                }
                let opponent = g.opponent().name.clone();
                let last = g.sans.last().cloned().unwrap_or_default();
                let (now_mine, now_over, result) = (g.my_turn(), g.finished(), g.result());
                if new > 0 && now_mine && !was_mine {
                    if self.cfg.on("sounds") {
                        self.out.push("\x07".into());
                    }
                    self.notify(&format!("{opponent} jugó {} · te toca", game::show(&last, self.notation())));
                    if let Some(p) = self.premove.take() {
                        self.play_premove(p);
                    }
                }
                // a piece chosen stays chosen while it is still yours where it was
                if let (Some(sel), Some(g)) = (self.selected, &self.game) {
                    if g.live().board().piece_at(sel).map(|p| p.color) != Some(g.me) {
                        self.selected = None;
                    }
                }
                if now_over && !was_over {
                    self.premove = None;
                    if let Some((head, why, _)) = result {
                        self.notify(&format!("{head}: {why}"));
                    }
                    self.refresh_playing();
                }
            }
            "opponentGone" => {
                if let Some(g) = &mut self.game {
                    g.opponent_gone(v);
                }
            }
            "chatLine" if v["room"] == "player" => {
                let from = v["username"].as_str().unwrap_or("").to_string();
                let text = v["text"].as_str().unwrap_or("").to_string();
                let mine = self.me.as_ref().is_some_and(|m| m.name.eq_ignore_ascii_case(&from));
                let system = from.eq_ignore_ascii_case("lichess");
                // your own line comes back from Lichess: it is already shown
                if mine && self.chat.iter().rev().take(5).any(|l| l.mine && l.text == text) {
                    return;
                }
                if !mine && !system {
                    self.say(format!("{from}: {text}"));
                    self.notify(&format!("{from}: {text}"));
                }
                self.chat.push(ChatLine { user: from, text, mine, system });
            }
            _ => {}
        }
    }

    // ── playing ──────────────────────────────────────────────────────────────────────────────────────────────────

    fn seek(&mut self, (time, inc): (u32, u32)) {
        if self.wait.is_some() {
            return;
        }
        self.again = Some(Again::Seek(time, inc));
        let cancel = Arc::new(AtomicBool::new(false));
        let rated = if self.rated { "con puntos" } else { "amistosa" };
        self.wait = Some(Wait { kind: Waiting::Seek(cancel.clone()), what: format!("Buscando rival · {} · {rated}", seek_name((time, inc))), since: Instant::now() });
        let (Some(api), tx, rated) = (self.api.clone(), self.tx.clone(), self.rated) else { return };
        std::thread::spawn(move || {
            let (t, i) = (time.to_string(), inc.to_string());
            let form = [("rated", if rated { "true" } else { "false" }), ("time", t.as_str()), ("increment", i.as_str()), ("variant", "standard")];
            let r = api.stream("/api/board/seek", Some(&form), |_| !cancel.load(Ordering::Relaxed));
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            // a match closes the seek a moment before the game starts: give it time to arrive
            std::thread::sleep(Duration::from_secs(2));
            let _ = tx.send(Msg::Apply(Box::new(move |app| {
                let ours = matches!(&app.wait, Some(Wait { kind: Waiting::Seek(c), .. }) if Arc::ptr_eq(c, &cancel));
                if ours {
                    app.wait = None;
                    match r {
                        Err(e) => app.warn(format!("No se pudo buscar: {e}")),
                        Ok(()) => app.warn("La búsqueda terminó sin rival; prueba otra vez"),
                    }
                }
            })));
        });
    }

    fn clock_form(&self) -> Vec<(&'static str, String)> {
        let (m, s) = CLOCKS[self.clock];
        let mut form = vec![("color", SIDES[self.side].1.to_string())];
        if m > 0 {
            form.push(("clock.limit", (m * 60).to_string()));
            form.push(("clock.increment", s.to_string()));
        }
        form
    }

    fn play_ai(&mut self) {
        if self.wait.is_some() {
            return;
        }
        self.again = Some(Again::Ai);
        self.wait = Some(Wait { kind: Waiting::Ai, what: format!("Preparando la partida contra Stockfish nivel {}", self.level), since: Instant::now() });
        let mut form = self.clock_form();
        form.push(("level", self.level.to_string()));
        self.bg(
            move |api| {
                let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
                api.post("/api/challenge/ai", &form)
            },
            |app, r| {
                if !matches!(app.wait, Some(Wait { kind: Waiting::Ai, .. })) {
                    return;
                }
                app.wait = None;
                match r {
                    Ok(v) => match v["id"].as_str() {
                        Some(id) => app.open_game(id, false),
                        None => app.warn("Lichess no creó la partida"),
                    },
                    Err(e) => app.warn(format!("No se pudo crear la partida: {e}")),
                }
            },
        );
    }

    fn challenge(&mut self, name: &str) {
        let name = name.trim().trim_start_matches('@').to_string();
        if name.is_empty() || self.wait.is_some() {
            return;
        }
        self.again = Some(Again::Friend(name.clone()));
        self.wait = Some(Wait { kind: Waiting::Challenge(None), what: format!("Esperando a que {name} acepte · {}", clock_name(CLOCKS[self.clock])), since: Instant::now() });
        let mut form = self.clock_form();
        form.push(("rated", self.rated.to_string()));
        self.bg(
            move |api| {
                let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
                api.post(&format!("/api/challenge/{name}"), &form)
            },
            |app, r| {
                let Some(Wait { kind: Waiting::Challenge(id), .. }) = &mut app.wait else { return };
                match r {
                    Ok(v) => *id = v["id"].as_str().or(v["challenge"]["id"].as_str()).map(String::from),
                    Err(e) => {
                        app.wait = None;
                        app.warn(format!("No se pudo retar: {e}"));
                    }
                }
            },
        );
    }

    fn accept(&mut self, i: usize) {
        let Some(c) = self.challenges.get(i).cloned() else { return };
        if c.variant != "standard" {
            self.warn("jaque juega ajedrez normal: acepta esta variante en Lichess");
            return;
        }
        self.wait = Some(Wait { kind: Waiting::Accept, what: format!("Aceptando el reto de {}", c.from), since: Instant::now() });
        self.challenges.remove(i);
        self.fix_sel(1);
        self.bg(
            move |api| api.post(&format!("/api/challenge/{}/accept", c.id), &[]),
            |app, r| {
                if let Err(e) = r {
                    app.wait = None;
                    app.warn(format!("No se pudo aceptar: {e}"));
                }
            },
        );
    }

    fn decline(&mut self, i: usize) {
        let Some(c) = self.challenges.get(i).cloned() else { return };
        self.challenges.remove(i);
        self.fix_sel(1);
        self.say(format!("Rechazaste el reto de {}", c.from));
        self.bg(move |api| api.post(&format!("/api/challenge/{}/decline", c.id), &[]), |_, _| {});
    }

    // Stops waiting for a game (a seek, a challenge), telling Lichess when it has to know.
    fn end_wait(&mut self) {
        match self.wait.take().map(|w| w.kind) {
            Some(Waiting::Seek(cancel)) => cancel.store(true, Ordering::Relaxed),
            Some(Waiting::Challenge(Some(id))) => self.bg(move |api| api.post(&format!("/api/challenge/{id}/cancel"), &[]), |_, _| {}),
            _ => {}
        }
    }

    fn play_again(&mut self) {
        match self.again.clone() {
            Some(Again::Seek(t, i)) => self.seek((t, i)),
            Some(Again::Ai) => self.play_ai(),
            Some(Again::Friend(name)) => self.challenge(&name),
            None => self.tab = Tab::Home,
        }
    }

    fn post_game(&mut self, what: &'static str, said: &'static str) {
        let Some(id) = self.game.as_ref().map(|g| g.id.clone()) else { return };
        self.bg(
            move |api| api.post(&format!("/api/board/game/{id}/{what}"), &[]),
            move |app, r| match r {
                Ok(_) if !said.is_empty() => app.say(said),
                Ok(_) => {}
                Err(e) => app.warn(e.to_string()),
            },
        );
    }

    // ── moves ────────────────────────────────────────────────────────────────────────────────────────────────────

    pub fn white_bottom(&self) -> bool {
        (self.game.as_ref().map_or(Color::White, |g| g.me) == Color::White) != self.flip
    }

    // Where a move puts the piece you moved: for castling, the king's square (not the rook's).
    pub fn dest(m: &Move) -> Square {
        match *m {
            Move::Castle { king, rook } => {
                let side = if rook.file() > king.file() { CastlingSide::KingSide } else { CastlingSide::QueenSide };
                Square::from_coords(side.king_to_file(), king.rank())
            }
            _ => m.to(),
        }
    }

    // The squares the selected piece can go to.
    pub fn targets(&self) -> Vec<Square> {
        let (Some(g), Some(from)) = (&self.game, self.selected) else { return vec![] };
        if !g.my_turn() {
            return game::premove_dests(g.live().board(), from);
        }
        g.live().legal_moves().iter().filter(|m| m.from() == Some(from)).map(App::dest).collect()
    }

    fn select_or_move(&mut self, sq: Square) {
        let Some(g) = &self.game else { return };
        if g.view.is_some() {
            self.game.as_mut().expect("open").view = None;
            return;
        }
        if g.finished() {
            return;
        }
        if !g.my_turn() {
            // as on Lichess: a piece of yours, then where it goes by how it moves
            let board = g.live().board().clone();
            let me = g.me;
            if let Some(from) = self.selected {
                if from != sq && game::premove_dests(&board, from).contains(&sq) {
                    // a pawn reaching the last rank becomes a queen, as Lichess does for premoves
                    let last = if me == Color::White { shakmaty::Rank::Eighth } else { shakmaty::Rank::First };
                    let promo = (board.piece_at(from).is_some_and(|p| p.role == Role::Pawn) && sq.rank() == last).then_some(Role::Queen);
                    self.premove = Some(Premove::Squares(from, sq, promo));
                    self.selected = None;
                    return;
                }
            }
            let mine = board.piece_at(sq).is_some_and(|p| p.color == me);
            self.selected = (mine && self.selected != Some(sq)).then_some(sq);
            if self.selected.is_some() {
                self.premove = None;
            }
            return;
        }
        let pos = g.live().clone();
        if let Some(from) = self.selected {
            if from == sq {
                self.selected = None;
                return;
            }
            let moves: Vec<Move> = pos.legal_moves().iter().filter(|m| m.from() == Some(from) && (App::dest(m) == sq || m.to() == sq)).cloned().collect();
            if moves.iter().any(|m| m.promotion().is_some()) {
                self.ask_promotion(from, sq);
                return;
            }
            if let Some(m) = moves.first() {
                self.make_move(m.clone());
                return;
            }
        }
        let mine = pos.board().piece_at(sq).is_some_and(|p| p.color == pos.turn());
        self.selected = mine.then_some(sq);
    }

    fn promote(&mut self, from: Square, to: Square, role: Role) {
        let Some(g) = &self.game else { return };
        let m = g.live().legal_moves().iter().find(|m| m.from() == Some(from) && m.to() == to && m.promotion() == Some(role)).cloned();
        if let Some(m) = m {
            self.make_move(m);
        }
    }

    fn make_move(&mut self, m: Move) {
        let Some(g) = &mut self.game else { return };
        let motion = board::Motion::of(g.live(), &m);
        let uci = g.play(&m);
        let id = g.id.clone();
        self.selected = None;
        self.cursor = App::dest(&m);
        self.slide = motion.map(|mo| (mo, Instant::now()));
        let sent = uci.clone();
        self.bg(
            move |api| api.post(&format!("/api/board/game/{id}/move/{sent}"), &[]),
            move |app, r| {
                if let Err(e) = r {
                    if let Some(g) = &mut app.game {
                        if g.pending.as_ref().is_some_and(|p| p.uci == uci) {
                            g.pending = None;
                        }
                    }
                    app.warn(format!("Lichess no aceptó la jugada: {e}"));
                }
            },
        );
    }

    // The legal moves that start like what is being typed (none for a :command or when it is not your turn).
    pub fn entry_moves(&self) -> Vec<(Move, String)> {
        if self.tab == Tab::Analysis {
            let Some(a) = &self.analysis else { return vec![] };
            if self.entry.starts_with(':') || self.entry.trim().is_empty() {
                return vec![];
            }
            return game::candidates(a.current(), &self.entry, self.notation());
        }
        let Some(g) = &self.game else { return vec![] };
        if self.entry.starts_with(':') || self.entry.trim().is_empty() || !g.my_turn() || g.view.is_some() {
            return vec![];
        }
        game::candidates(g.live(), &self.entry, self.notation())
    }
    pub fn entry_commands(&self) -> Vec<(&'static str, &'static str)> {
        let Some(typed) = self.entry.strip_prefix(':') else { return vec![] };
        let typed = typed.trim().to_lowercase();
        COMMANDS.iter().filter(|(c, _)| c.starts_with(&typed)).copied().collect()
    }
    // The rest of the first move or command that what is typed starts, shown dim after it; Tab takes it.
    pub fn entry_ghost(&self) -> String {
        if self.entry.starts_with(':') {
            let typed = self.entry[1..].chars().count();
            return self.entry_commands().first().map_or(String::new(), |(c, _)| c.chars().skip(typed).collect());
        }
        let typed = self.entry.trim().chars().count();
        let moves = self.entry_moves();
        let first = moves.first().map(|(_, san)| game::show(san, self.notation())).unwrap_or_default();
        // only when what is typed is the start of how the move is written (not e2 for e4)
        let shown: String = first.chars().take(typed).collect();
        if game::to_english(&shown, self.notation()) == game::to_english(self.entry.trim(), self.notation()) {
            first.chars().skip(typed).collect()
        } else {
            String::new()
        }
    }

    fn submit_entry(&mut self) {
        if self.tab == Tab::Analysis {
            return self.submit_analysis();
        }
        let text = std::mem::take(&mut self.entry);
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(cmd) = text.strip_prefix(':') {
            // :chat and what follows it, said in the chat at once
            let (word, said) = cmd.trim().split_once(' ').map_or((cmd.trim(), ""), |(w, r)| (w, r.trim()));
            if matches!(word.to_lowercase().as_str(), "chat" | "c" | "m") && !said.is_empty() {
                self.send_chat(said);
                return;
            }
            let cmd = cmd.trim().to_lowercase();
            let found = COMMANDS.iter().find(|(c, _)| *c == cmd).or_else(|| COMMANDS.iter().find(|(c, _)| c.starts_with(&cmd)));
            match found.map(|(c, _)| *c) {
                Some("chat") => self.act(Act::Chat),
                Some("analizar") => self.act(Act::Analyse),
                Some("tablas") => self.act(Act::Draw),
                Some("no") => self.act(Act::Decline),
                Some("deshacer") => self.act(Act::Takeback),
                Some("rendirse") => self.act(Act::Resign),
                Some("abortar") => self.act(Act::Abort),
                Some("girar") => self.act(Act::Flip),
                Some("vista") => self.act(Act::View),
                Some("reclamar") => self.act(Act::Claim),
                Some("lichess") => self.act(Act::Lichess),
                Some("otra") => self.act(Act::Again),
                Some("inicio") => self.act(Act::Home),
                Some("teclas") => self.act(Act::Help),
                Some("salir") => self.act(Act::Quit),
                _ => self.warn(format!("No conozco el comando «{cmd}»")),
            }
            return;
        }
        if self.game.as_ref().is_some_and(|g| g.view.is_some()) {
            self.step_view(10_000);
        }
        let Some(g) = &self.game else { return };
        if g.finished() {
            self.warn("La partida terminó");
            return;
        }
        if !g.my_turn() {
            // read it as if it were your turn now; if it cannot be read yet, it is tried as typed when it is
            let as_now = g.live().clone().swap_turn().ok().and_then(|p| game::parse_typed(&p, text, self.notation()));
            self.premove = Some(match as_now {
                Some(m) => Premove::Squares(m.from().unwrap_or(m.to()), App::dest(&m), m.promotion()),
                None => Premove::Text(text.to_string()),
            });
            self.selected = None;
            return;
        }
        let pos = g.live().clone();
        let n = self.notation();
        if let Some(m) = game::parse_typed(&pos, text, n) {
            self.make_move(m);
            return;
        }
        let moves = game::candidates(&pos, text, n);
        match moves.as_slice() {
            [(m, _)] => self.make_move(m.clone()),
            // e8 alone: one pawn, four promotions
            [(first, _), ..] if moves.iter().all(|(m, _)| m.from() == first.from() && m.to() == first.to() && m.promotion().is_some()) => {
                let (from, to) = (first.from().expect("a pawn move"), first.to());
                self.entry.clear();
                self.ask_promotion(from, to);
            }
            [] => self.warn(format!("«{text}» no es una jugada posible aquí")),
            many => {
                let list: Vec<String> = many.iter().take(6).map(|(_, s)| game::show(s, n)).collect();
                self.entry = text.to_string();
                self.warn(format!("¿Cuál? {}", list.join(" · ")));
            }
        }
    }

    // Plays the premove the moment it is your turn, if it is legal now; Lichess drops it quietly otherwise.
    // Says something in the game's chat: shown at once, sent to Lichess (140 characters at most).
    fn send_chat(&mut self, text: &str) {
        let text: String = text.trim().chars().filter(|c| !c.is_control()).take(140).collect();
        let Some(g) = &self.game else { return };
        if text.is_empty() {
            return;
        }
        let id = g.id.clone();
        let user = self.me.as_ref().map_or("tú".to_string(), |m| m.name.clone());
        self.chat.push(ChatLine { user, text: text.clone(), mine: true, system: false });
        self.bg(
            move |api| api.post(&format!("/api/board/game/{id}/chat"), &[("room", "player"), ("text", text.as_str())]),
            |app, r| {
                if let Err(e) = r {
                    app.warn(format!("No se pudo enviar al chat: {e}"));
                }
            },
        );
    }

    fn play_premove(&mut self, p: Premove) {
        let Some(g) = &self.game else { return };
        let pos = g.live();
        let m = match &p {
            Premove::Squares(from, to, promo) => pos.legal_moves().iter().find(|m| m.from() == Some(*from) && (App::dest(m) == *to || m.to() == *to) && (m.promotion() == *promo || (promo.is_none() && m.promotion() == Some(Role::Queen)))).cloned(),
            Premove::Text(text) => game::parse_typed(pos, text, self.notation()),
        };
        match m {
            Some(m) => self.make_move(m),
            None => self.say("Premove cancelada: ya no era posible"),
        }
    }

    // How a premove reads, in the chosen notation.
    pub fn premove_text(&self) -> Option<String> {
        Some(match self.premove.as_ref()? {
            Premove::Squares(from, to, promo) => format!("{from}{to}{}", promo.map_or(String::new(), |r| format!("={}", game::letter(r, self.notation())))),
            Premove::Text(t) => t.clone(),
        })
    }

    fn ask_promotion(&mut self, from: Square, to: Square) {
        let names = match self.notation() {
            Notation::Spanish => ["Dama (D)", "Torre (T)", "Alfil (A)", "Caballo (C)"],
            _ => ["Dama (Q)", "Torre (R)", "Alfil (B)", "Caballo (N)"],
        };
        self.modal = Some(Modal { title: "Coronar".into(), text: vec!["¿En qué se convierte el peón?".into()], buttons: names.map(String::from).to_vec(), chosen: 0, danger: false, ask: Ask::Promote(from, to) });
    }

    // What a command does, from a key, a Ctrl key or a :command.
    fn act(&mut self, a: Act) {
        // the camera works wherever there is a board
        match a {
            Act::Rotate(d) => {
                if !self.three_d() {
                    self.cfg.set_raw("view", "3d");
                }
                self.cam_target.yaw += d;
                return;
            }
            Act::Tilt(d) => {
                if !self.three_d() {
                    self.cfg.set_raw("view", "3d");
                }
                self.cam_target.pitch = (self.cam_target.pitch + d).clamp(20.0, 88.0);
                self.cfg.set_raw("pitch", &format!("{:.0}", self.cam_target.pitch));
                return;
            }
            Act::Zoom(f) => {
                self.cam_target.zoom = (self.cam_target.zoom * f).clamp(0.7, 2.0);
                self.cfg.set_raw("zoom", &format!("{:.2}", self.cam_target.zoom));
                return;
            }
            Act::CamView(d) => return self.camera_view(d),
            Act::CamReset => {
                self.cam_view = 0;
                return self.camera_view(0);
            }
            Act::View => {
                self.cfg.step("view", 1);
                self.say(if self.three_d() { "Vista 3D · arrastra para girar, < > cámaras, + - zoom" } else { "Vista plana" });
                return;
            }
            _ => {}
        }
        let Some(g) = &self.game else {
            match a {
                Act::Home => self.tab = Tab::Home,
                Act::Help => self.help = true,
                Act::Quit => self.quit = true,
                _ => {}
            }
            return;
        };
        let live = !g.finished();
        let (draw_offer, takeback_offer, me, few, id) = (g.draw_offer, g.takeback_offer, g.me, g.moves.len() < 2, g.id.clone());
        let claim = g.gone.is_some_and(|(s, at)| s.is_some_and(|s| at.elapsed().as_secs() as i64 >= s));
        match a {
            Act::Draw if live => {
                if draw_offer == Some(!me) {
                    self.post_game("draw/yes", "Aceptaste las tablas");
                } else if draw_offer == Some(me) {
                    self.say("Ya ofreciste tablas");
                } else {
                    self.post_game("draw/yes", "Ofreciste tablas");
                }
            }
            Act::Decline if live => {
                if draw_offer == Some(!me) {
                    self.post_game("draw/no", "Rechazaste las tablas");
                } else if takeback_offer == Some(!me) {
                    self.post_game("takeback/no", "No dejaste deshacer");
                }
            }
            Act::Takeback if live => {
                if takeback_offer == Some(!me) {
                    self.post_game("takeback/yes", "Dejaste deshacer la jugada");
                } else {
                    self.post_game("takeback/yes", "Pediste deshacer tu jugada");
                }
            }
            Act::Resign if live => {
                self.modal = Some(Modal { title: "¿Rendirte?".into(), text: vec!["Pierdes esta partida.".into()], buttons: vec!["Cancelar".into(), "Rendirme".into()], chosen: 0, danger: true, ask: Ask::Resign });
            }
            Act::Abort if live && few => {
                self.modal = Some(Modal { title: "¿Abortar?".into(), text: vec!["La partida se anula y no cuenta.".into()], buttons: vec!["Cancelar".into(), "Abortar".into()], chosen: 0, danger: false, ask: Ask::Abort });
            }
            Act::Abort if live => self.warn("Solo se puede abortar antes de la segunda jugada"),
            Act::Claim if live && claim => self.post_game("claim-victory", "Reclamaste la victoria"),
            Act::Claim if live => self.warn("Todavía no puedes reclamar la victoria"),
            Act::Flip => {
                self.flip = !self.flip;
                self.cam_target.yaw += 180.0;
            }
            Act::Analyse if live => self.warn("El análisis se abre cuando termina la partida"),
            Act::Analyse => {
                let (start, sans) = (g.positions[0].clone(), g.sans.clone());
                let title = format!("{} vs {}", g.white.name, g.black.name);
                let sub = g.result().map_or(String::new(), |(head, why, _)| format!("{head} · {why}"));
                let (me, id) = (g.me, g.id.clone());
                let mut a = Analysis::from_sans(start, &sans, title, sub);
                a.white_bottom = me == Color::White;
                a.game_id = Some(id);
                self.open_analysis(a);
            }
            Act::Chat => {
                if g.opponent().ai.is_some() {
                    self.warn("Stockfish no lee el chat");
                } else {
                    let label = "Chat";
                    self.field = Some(Field { label, text: String::new(), purpose: FieldFor::Chat });
                }
            }
            Act::Lichess => crate::auth::open_browser(&format!("{}/{id}", crate::lichess::base())),
            Act::Again if !live => self.play_again(),
            Act::Home => self.tab = Tab::Home,
            Act::Help => self.help = true,
            Act::Quit => {
                if live && g.clock.is_some() {
                    self.modal = Some(Modal { title: "¿Salir?".into(), text: vec!["La partida sigue en Lichess y tu reloj corre.".into()], buttons: vec!["Cancelar".into(), "Salir".into()], chosen: 0, danger: false, ask: Ask::Quit });
                } else {
                    self.quit = true;
                }
            }
            _ => {}
        }
    }

    // ── the 3D camera ────────────────────────────────────────────────────────────────────────────────────────────

    // Which way you face the board from: your side, or white's on the analysis board as it is turned.
    fn base_yaw(&self) -> f64 {
        let white = match self.tab {
            Tab::Analysis => self.analysis.as_ref().is_none_or(|a| a.white_bottom),
            _ => self.white_bottom(),
        };
        if white { 0.0 } else { 180.0 }
    }

    // Goes to one of the views (relative to your side), the short way round.
    fn camera_view(&mut self, d: i64) {
        if !self.three_d() {
            self.cfg.set_raw("view", "3d");
        }
        let n = CAMERA_VIEWS.len() as i64;
        self.cam_view = (self.cam_view as i64 + d).rem_euclid(n) as usize;
        let (name, yaw, pitch, zoom) = CAMERA_VIEWS[self.cam_view];
        let target = self.base_yaw() + yaw;
        let now = self.cam_target.yaw;
        self.cam_target = Camera { yaw: target + ((now - target) / 360.0).round() * 360.0, pitch, zoom };
        self.cfg.set_raw("pitch", &format!("{pitch:.0}"));
        self.cfg.set_raw("zoom", &format!("{zoom:.2}"));
        self.say(format!("Cámara: {name}"));
    }

    // The camera keys, the same in a game and on the analysis board: true when the key was one of them.
    fn camera_key(&mut self, k: &KeyEvent) -> bool {
        let empty = self.entry.is_empty();
        let a = match k.code {
            KeyCode::Char('[') => Act::Rotate(-15.0),
            KeyCode::Char(']') => Act::Rotate(15.0),
            KeyCode::Char('{') => Act::Tilt(-6.0),
            KeyCode::Char('}') => Act::Tilt(6.0),
            KeyCode::Char('<') => Act::CamView(-1),
            KeyCode::Char('>') => Act::CamView(1),
            // only with nothing typed: O-O and e8=Q have them too
            KeyCode::Char('+') if empty => Act::Zoom(1.12),
            KeyCode::Char('-') if empty => Act::Zoom(1.0 / 1.12),
            KeyCode::Char('=') if empty => Act::CamReset,
            _ => return false,
        };
        self.act(a);
        true
    }

    // ── restarting in place ──────────────────────────────────────────────────────────────────────────────────────

    fn save_for_restart(&self) {
        crate::store::save_restart(&self.restart_state());
    }
    fn restart_state(&self) -> std::collections::BTreeMap<String, String> {
        let mut st = std::collections::BTreeMap::new();
        let tab = match self.tab {
            Tab::Home => "home",
            Tab::Game => "game",
            Tab::History => "history",
            Tab::Analysis => "analysis",
            Tab::Config => "config",
        };
        st.insert("tab".to_string(), tab.to_string());
        if let Some(id) = self.game.as_ref().map(|g| g.id.clone()).or_else(|| self.opening.clone()) {
            st.insert("game".into(), id);
        }
        if let Some(a) = &self.analysis {
            st.insert("a_fen".into(), a.start_fen());
            st.insert("a_moves".into(), a.ucis().join(" "));
            st.insert("a_ply".into(), a.ply.to_string());
            st.insert("a_title".into(), a.title.clone());
            st.insert("a_sub".into(), a.sub.clone());
            st.insert("a_white".into(), a.white_bottom.to_string());
            if let Some(id) = &a.game_id {
                st.insert("a_game".into(), id.clone());
            }
            if let Some(r) = &a.puzzle {
                st.insert("puzzle".into(), format!("{} {}", r.p.id, r.p.daily));
            }
        }
        st.insert("cfg_row".into(), self.cfg_row.to_string());
        st.insert("hist_sel".into(), self.hist_sel.to_string());
        st
    }

    pub fn resume(&mut self, st: &std::collections::BTreeMap<String, String>) {
        let get = |k: &str| st.get(k).cloned().unwrap_or_default();
        self.cfg_row = get("cfg_row").parse().unwrap_or(0).min(SETTINGS.len() - 1);
        let puzzle = st.get("puzzle").and_then(|p| p.split_once(' '));
        if let (Some(fen), Some(moves), None) = (st.get("a_fen"), st.get("a_moves"), puzzle) {
            if let Some(start) = Analysis::from_fen(fen) {
                let ucis: Vec<String> = moves.split_whitespace().map(String::from).collect();
                let mut a = Analysis::from_ucis(start, &ucis, get("a_title"), get("a_sub"));
                a.go(get("a_ply").parse().unwrap_or(a.moves.len()));
                a.white_bottom = get("a_white") != "false";
                a.game_id = st.get("a_game").cloned();
                self.open_analysis(a);
            }
        }
        // a puzzle starts again from its beginning
        if let Some((id, daily)) = puzzle {
            self.reopen_puzzle(id.to_string(), daily == "true", get("tab") == "analysis");
        }
        if let Some(id) = st.get("game") {
            if self.api.is_some() {
                self.open_game(id, false);
            }
        }
        self.tab = match get("tab").as_str() {
            "game" if self.game.is_some() || self.opening.is_some() => Tab::Game,
            "analysis" if self.analysis.is_some() => Tab::Analysis,
            "history" => {
                self.hist_sel = get("hist_sel").parse().unwrap_or(0);
                Tab::History
            }
            "config" => Tab::Config,
            _ => Tab::Home,
        };
        if self.tab == Tab::History {
            // the account arrives a moment later: the history is asked for then
            self.history_wanted = true;
        }
    }

    // ── the history ──────────────────────────────────────────────────────────────────────────────────────────────

    pub fn show_history(&mut self) {
        self.tab = Tab::History;
        if self.history.is_empty() && !self.hist_loading {
            self.load_history(false);
        }
    }
    // Your last games, newest first; `more` asks for the ones before the oldest listed.
    fn load_history(&mut self, more: bool) {
        let Some(me) = self.me.as_ref().map(|m| m.id.clone()) else {
            self.warn("Todavía no sé quién eres: espera un momento");
            return;
        };
        if self.hist_loading || (more && self.hist_done) {
            return;
        }
        self.hist_loading = true;
        let until = if more { self.history.last().map_or(String::new(), |g| format!("&until={}", g.created - 1)) } else { String::new() };
        let path = format!("/api/games/user/{me}?max=30&moves=true&opening=true&evals=true&accuracy=true&pgnInJson=false{until}");
        self.bg(
            move |api| api.lines(&path),
            move |app, r| {
                app.hist_loading = false;
                match r {
                    Ok(list) => {
                        let got: Vec<Past> = list.iter().filter_map(|g| Past::from(g, &me)).collect();
                        app.hist_done = got.len() < 30;
                        if !more {
                            app.history.clear();
                        }
                        app.history.extend(got);
                        app.hist_sel = app.hist_sel.min(app.history.len().saturating_sub(1));
                    }
                    Err(e) => app.warn(format!("No se pudo traer el historial: {e}")),
                }
            },
        );
    }
    fn hist_move(&mut self, d: i64) {
        let n = self.history.len();
        if n == 0 {
            return;
        }
        self.hist_sel = (self.hist_sel as i64 + d).clamp(0, n as i64 - 1) as usize;
        if self.hist_sel + 5 >= n {
            self.load_history(true);
        }
    }
    fn history_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.hist_move(-1),
            KeyCode::Down | KeyCode::Char('j') => self.hist_move(1),
            KeyCode::PageUp => self.hist_move(-10),
            KeyCode::PageDown => self.hist_move(10),
            KeyCode::Home | KeyCode::Char('g') => self.hist_move(-100_000),
            KeyCode::End | KeyCode::Char('G') => self.hist_move(100_000),
            KeyCode::Enter | KeyCode::Char(' ') => self.open_past(self.hist_sel),
            KeyCode::Char('o') => {
                if let Some(g) = self.history.get(self.hist_sel) {
                    crate::auth::open_browser(&format!("{}/{}", crate::lichess::base(), g.id));
                }
            }
            KeyCode::Char('r') => {
                self.hist_done = false;
                self.load_history(false);
            }
            KeyCode::Esc => self.tab = Tab::Home,
            _ => {}
        }
    }
    fn open_past(&mut self, i: usize) {
        let Some(g) = self.history.get(i).cloned() else { return };
        if !g.over() {
            // no engine on a game still being played
            self.warn("Esa partida sigue en juego: se abre en Partida");
            self.open_game(&g.id, false);
            return;
        }
        let start = g.initial_fen.as_deref().and_then(Analysis::from_fen).unwrap_or_default();
        let result = match (g.won(), g.status.as_str()) {
            (_, "aborted" | "noStart") => "anulada".to_string(),
            (Some(true), _) => "ganaste".into(),
            (Some(false), _) => "perdiste".into(),
            (None, _) => "tablas".into(),
        };
        let mut sub = format!("{} {} · {result}", g.speed, g.clock);
        if !g.opening.is_empty() {
            sub += &format!(" · {}", g.opening);
        }
        let mut a = Analysis::from_sans(start.clone(), &g.moves, format!("{} vs {}", g.white, g.black), sub);
        a.white_bottom = g.mine_white;
        // analysed on Lichess: its analysis comes with it
        if !g.evals.is_empty() {
            a.review = Some(crate::review::Review::from_lichess(a.moves.clone(), a.sans.clone(), &start, &g.evals, g.accuracy));
        }
        a.game_id = Some(g.id.clone());
        self.open_analysis(a);
    }

    // ── the analysis board ───────────────────────────────────────────────────────────────────────────────────────

    pub fn open_analysis(&mut self, a: Analysis) {
        if self.tab != Tab::Analysis {
            self.from_tab = self.tab;
        }
        let yaw = if a.white_bottom { 0.0 } else { 180.0 };
        self.cam.yaw = yaw;
        self.cam_target.yaw = yaw;
        self.analysis = Some(a);
        self.tab = Tab::Analysis;
        self.selected = None;
        self.entry.clear();
    }

    // Asks for the evaluation of where the board is: Stockfish here, or the cloud.
    fn evaluate(&mut self) {
        let Some(a) = &mut self.analysis else { return };
        a.due = None;
        if !a.engine_on {
            return;
        }
        let fen = a.fen();
        if self.engine.is_none() && crate::engine::find().is_some() {
            let tx = self.tx.clone();
            self.engine = Engine::start(move |info| {
                let _ = tx.send(Msg::Apply(Box::new(move |app| {
                    if let Some(a) = &mut app.analysis {
                        a.take_line(info.multipv, info.depth, info.cp, info.mate, &info.pv, false);
                    }
                })));
            });
        }
        let Some(a) = &mut self.analysis else { return };
        if let Some(e) = &mut self.engine {
            a.source = e.name.clone();
            e.analyse(&fen);
            self.engine_tried = true;
            return;
        }
        a.source = "nube de Lichess".into();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = crate::lichess::cloud_eval(&fen);
            let _ = tx.send(Msg::Apply(Box::new(move |app| {
                let Some(a) = &mut app.analysis else { return };
                if a.fen() != fen {
                    return; // it moved on
                }
                match r {
                    Ok((depth, lines)) => {
                        for (i, (cp, mate, pv)) in lines.iter().enumerate() {
                            a.take_line(i + 1, depth, *cp, *mate, pv, true);
                        }
                    }
                    Err(e) if e.code == 404 => a.source = "la nube no conoce esta posición · brew install stockfish".into(),
                    Err(e) => a.source = format!("sin evaluación: {e}"),
                }
            })));
        });
    }

    // The computer's analysis of the line on the board: Stockfish through every position, once, on request.
    fn start_review(&mut self) {
        if self.solving() {
            return self.say("Primero termina el reto");
        }
        let Some(a) = &mut self.analysis else { return };
        if a.moves.is_empty() {
            return self.say("No hay jugadas que analizar");
        }
        if a.review.as_ref().is_some_and(|r| r.moves == a.moves) {
            return self.say("Esta partida ya está analizada");
        }
        if crate::engine::find().is_none() {
            let lichess = a.game_id.is_some();
            return self.warn(if lichess { "Hace falta Stockfish (brew install stockfish), o pídelo en Lichess con o" } else { "Hace falta Stockfish: brew install stockfish" });
        }
        let r = crate::review::Review::new(a.moves.clone(), a.sans.clone(), a.start_turn(), format!("análisis del ordenador · Stockfish · prof. {}", crate::review::DEPTH));
        let alive = r.alive.clone();
        let positions = a.positions().to_vec();
        a.review = Some(r);
        let (tx, tx2, mine) = (self.tx.clone(), self.tx.clone(), alive.clone());
        crate::review::run(
            positions,
            alive,
            move |i, score, best| {
                let mine = mine.clone();
                let _ = tx.send(Msg::Apply(Box::new(move |app| {
                    let Some(r) = app.analysis.as_mut().and_then(|a| a.review.as_mut()).filter(|r| Arc::ptr_eq(&r.alive, &mine)) else { return };
                    r.set(i, score, best);
                    if !r.running() {
                        let (w, b) = (r.white.accuracy, r.black.accuracy);
                        app.say(format!("Análisis listo · precisión {} y {}", w.map_or("?".into(), |a| format!("{a}%")), b.map_or("?".into(), |a| format!("{a}%"))));
                    }
                })));
            },
            move || {
                let _ = tx2.send(Msg::Apply(Box::new(|app| app.warn("Stockfish no respondió: el análisis se detuvo"))));
            },
        );
        self.say("Analizando la partida con Stockfish…");
    }

    fn analysis_step(&mut self, d: i64) {
        if let Some(a) = &mut self.analysis {
            let to = (a.ply as i64 + d).clamp(0, a.moves.len() as i64) as usize;
            let next = (d == 1 && to > a.ply).then(|| board::Motion::of(a.current(), &a.moves[a.ply])).flatten();
            a.go(to);
            self.selected = None;
            // going through moves quickly jumps; one at a time slides
            let busy = self.slide.is_some_and(|(_, at)| at.elapsed() < SLIDE);
            self.slide = None;
            if let (Some(m), false) = (next, busy) {
                self.slide = Some((m, Instant::now()));
            }
        }
    }

    pub fn analysis_targets(&self) -> Vec<Square> {
        let (Some(a), Some(from)) = (&self.analysis, self.selected) else { return vec![] };
        a.current().legal_moves().iter().filter(|m| m.from() == Some(from)).map(App::dest).collect()
    }

    fn analysis_move(&mut self, m: Move) {
        if self.solving() {
            return self.puzzle_move(m);
        }
        let Some(a) = &mut self.analysis else { return };
        self.slide = board::Motion::of(a.current(), &m).map(|mo| (mo, Instant::now()));
        self.cursor = App::dest(&m);
        a.play(m);
        self.selected = None;
    }

    // Any side may move on the analysis board.
    fn analysis_select(&mut self, sq: Square) {
        let Some(a) = &self.analysis else { return };
        let pos = a.current().clone();
        if let Some(from) = self.selected {
            if from == sq {
                self.selected = None;
                return;
            }
            let moves: Vec<Move> = pos.legal_moves().iter().filter(|m| m.from() == Some(from) && (App::dest(m) == sq || m.to() == sq)).cloned().collect();
            // promotions become a queen here; type e8=N for another piece
            if let Some(m) = moves.iter().find(|m| m.promotion().is_none_or(|r| r == Role::Queen)).cloned() {
                self.analysis_move(m);
                return;
            }
        }
        // on a puzzle, only your own pieces
        let yours = self.puzzle().filter(|r| !r.done).is_none_or(|r| r.color == pos.turn());
        let mine = yours && pos.board().piece_at(sq).is_some_and(|p| p.color == pos.turn());
        self.selected = mine.then_some(sq);
    }

    fn submit_analysis(&mut self) {
        let text = std::mem::take(&mut self.entry);
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if let Some(cmd) = text.strip_prefix(':') {
            let (word, rest) = cmd.trim().split_once(' ').map_or((cmd.trim(), ""), |(w, r)| (w, r.trim()));
            match word.to_lowercase().as_str() {
                "fen" => match Analysis::from_fen(rest) {
                    Some(pos) => self.open_analysis(Analysis::new(pos, "Tablero de análisis".into(), "desde una posición".into())),
                    None => self.warn("Ese FEN no es una posición válida"),
                },
                "pista" | "p" => self.puzzle_hint(),
                "analizar" | "ordenador" | "a" => self.start_review(),
                "solucion" | "solución" | "ver" => self.puzzle_give_up(),
                "otro" | "siguiente" | "reto" => self.fetch_puzzle(false),
                "hoy" | "diario" => self.fetch_puzzle(true),
                "girar" | "g" => self.analysis_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
                "motor" | "m" => self.analysis_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
                "volver" | "partida" if !self.solving() => {
                    if let Some(a) = &mut self.analysis {
                        a.restore();
                    }
                }
                "lichess" => self.analysis_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)),
                "inicio" => self.tab = Tab::Home,
                "teclas" => self.help = true,
                "salir" => self.quit = true,
                other if self.puzzle().is_some() => self.warn(format!("En el reto: :pista, :solución, :otro, :hoy, :girar (no «{other}»)")),
                other => self.warn(format!("En el análisis: :analizar, :motor, :fen, :girar, :volver, :lichess, :reto (no «{other}»)")),
            }
            return;
        }
        let Some(a) = &self.analysis else { return };
        let pos = a.current().clone();
        let n = self.notation();
        let m = game::parse_typed(&pos, &text, n).or_else(|| {
            let c = game::candidates(&pos, &text, n);
            // e8 alone: a queen
            c.iter().find(|(m, _)| m.promotion() == Some(Role::Queen)).filter(|_| c.iter().all(|(m, _)| m.promotion().is_some())).or(c.first().filter(|_| c.len() == 1)).map(|(m, _)| m.clone())
        });
        match m {
            Some(m) => self.analysis_move(m),
            None => self.warn(format!("«{text}» no es una jugada posible aquí")),
        }
    }

    fn analysis_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let typing = self.entry_active();
        if self.camera_key(&k) {
            return;
        }
        match k.code {
            KeyCode::Left => return self.analysis_step(-1),
            KeyCode::Right => return self.analysis_step(1),
            KeyCode::Up | KeyCode::Home if !(self.input() == "mixta" && k.code == KeyCode::Up) => return self.analysis_step(-100_000),
            KeyCode::Down | KeyCode::End if !(self.input() == "mixta" && k.code == KeyCode::Down) => return self.analysis_step(100_000),
            KeyCode::Char(c) if ctrl => {
                match c {
                    'f' => {
                        if let Some(a) = &mut self.analysis {
                            a.white_bottom = !a.white_bottom;
                        }
                        self.cam_target.yaw += 180.0;
                    }
                    'p' => self.puzzle_hint(),
                    'a' => self.start_review(),
                    'g' => self.puzzle_give_up(),
                    'n' => self.fetch_puzzle(false),
                    's' if self.solving() => self.say("El motor mira cuando termine el reto"),
                    's' => {
                        if let Some(a) = &mut self.analysis {
                            a.engine_on = !a.engine_on;
                            a.lines.clear();
                            a.due = a.engine_on.then(Instant::now);
                        }
                        if let Some(e) = &mut self.engine {
                            e.stop();
                        }
                    }
                    'v' => self.act(Act::View),
                    'o' => {
                        let url = match self.analysis.as_ref() {
                            Some(Analysis { puzzle: Some(r), .. }) => format!("{}/training/{}", crate::lichess::base(), r.p.id),
                            Some(a) => match &a.game_id {
                                Some(id) => format!("{}/{id}#{}", crate::lichess::base(), a.ply),
                                None => format!("{}/analysis/{}", crate::lichess::base(), a.fen().replace(' ', "_")),
                            },
                            None => return,
                        };
                        crate::auth::open_browser(&url);
                    }
                    'u' => self.entry.clear(),
                    _ => {}
                }
                return;
            }
            _ => {}
        }
        if typing {
            match k.code {
                KeyCode::Esc => {
                    if !self.entry.is_empty() {
                        self.entry.clear();
                    } else if self.input() == "cursor" {
                        self.entry_focus = false;
                    } else if self.selected.take().is_none() {
                        self.tab = self.from_tab;
                    }
                }
                KeyCode::Enter => {
                    if !self.entry.trim().is_empty() {
                        self.submit_analysis();
                        if self.input() == "cursor" {
                            self.entry_focus = false;
                        }
                    } else if self.input() == "mixta" {
                        self.analysis_select(self.cursor);
                    }
                }
                KeyCode::Backspace => {
                    self.entry.pop();
                }
                KeyCode::Up if self.input() == "mixta" => self.move_cursor(1, 0),
                KeyCode::Down if self.input() == "mixta" => self.move_cursor(-1, 0),
                KeyCode::Char(c) if self.entry.chars().count() < 90 => self.entry.push(c),
                _ => {}
            }
            return;
        }
        match k.code {
            KeyCode::Char('k') => self.move_cursor(1, 0),
            KeyCode::Char('j') => self.move_cursor(-1, 0),
            KeyCode::Char('h') => self.move_cursor(0, -1),
            KeyCode::Char('l') => self.move_cursor(0, 1),
            KeyCode::Enter | KeyCode::Char(' ') => self.analysis_select(self.cursor),
            KeyCode::Char('/' | ':') => {
                self.entry_focus = true;
                if k.code == KeyCode::Char(':') {
                    self.entry = ":".into();
                }
            }
            KeyCode::Char('f') => self.analysis_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
            KeyCode::Char('s') => self.analysis_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
            KeyCode::Char('o') => self.analysis_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)),
            KeyCode::Char('v') => self.act(Act::View),
            KeyCode::Char('p') => self.puzzle_hint(),
            KeyCode::Char('a') => self.start_review(),
            KeyCode::Char('g') => self.puzzle_give_up(),
            KeyCode::Char('n') => self.fetch_puzzle(false),
            KeyCode::Char('r') if !self.solving() => {
                if let Some(a) = &mut self.analysis {
                    a.restore();
                }
            }
            KeyCode::Esc => {
                if self.selected.take().is_none() {
                    self.tab = self.from_tab;
                }
            }
            _ => {}
        }
    }

    // ── puzzles ──────────────────────────────────────────────────────────────────────────────────────────────────

    // Today's puzzle, kept to show on Inicio; `open` opens it as soon as it arrives.
    fn load_daily(&mut self, open: bool) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = crate::lichess::public("/api/puzzle/daily");
            let _ = tx.send(Msg::Apply(Box::new(move |app| {
                app.puzzle_loading = false;
                match r {
                    Ok(v) => {
                        app.daily = Some(v.clone());
                        if open {
                            app.open_puzzle(&v, true);
                        }
                    }
                    Err(e) if open => app.warn(format!("El reto del día no llegó: {e}")),
                    Err(_) => {}
                }
            })));
        });
    }

    pub fn fetch_puzzle(&mut self, daily: bool) {
        if daily {
            if let Some(v) = self.daily.clone() {
                return self.open_puzzle(&v, true);
            }
        }
        if self.puzzle_loading {
            return;
        }
        self.puzzle_loading = true;
        self.say(if daily { "Trayendo el reto del día…" } else { "Buscando un reto…" });
        if daily {
            return self.load_daily(true);
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = crate::lichess::public("/api/puzzle/next");
            let _ = tx.send(Msg::Apply(Box::new(move |app| {
                app.puzzle_loading = false;
                match r {
                    Ok(v) => app.open_puzzle(&v, false),
                    Err(e) => app.warn(format!("No llegó el reto: {e}")),
                }
            })));
        });
    }

    fn reopen_puzzle(&mut self, id: String, daily: bool, stay: bool) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = crate::lichess::public(&format!("/api/puzzle/{id}"));
            let _ = tx.send(Msg::Apply(Box::new(move |app| {
                if let Ok(v) = r {
                    let was = app.tab;
                    app.open_puzzle(&v, daily);
                    if !stay {
                        app.tab = was;
                    }
                }
            })));
        });
    }

    pub fn open_puzzle(&mut self, v: &Value, daily: bool) {
        let Some(p) = crate::puzzle::Puzzle::from(v, daily) else {
            return self.warn("Lichess mandó un reto que no se entiende");
        };
        if let Some(e) = &mut self.engine {
            e.stop();
        }
        self.slide = None;
        self.open_analysis(p.board());
        if self.tab == Tab::Analysis {
            self.note = None;
        }
    }

    pub fn puzzle(&self) -> Option<&crate::puzzle::Run> {
        self.analysis.as_ref().and_then(|a| a.puzzle.as_ref())
    }
    fn solving(&self) -> bool {
        self.puzzle().is_some_and(|r| !r.done)
    }

    // A move of yours on a puzzle: the one, or not.
    fn puzzle_move(&mut self, m: Move) {
        let Some(a) = &mut self.analysis else { return };
        let Some(r) = &a.puzzle else { return };
        if a.ply != a.moves.len() {
            a.go(a.moves.len());
            self.slide = None;
            return self.say("De vuelta al reto: juega desde aquí");
        }
        if r.next.is_some() || a.current().turn() != r.color {
            return self.say("Espera la respuesta");
        }
        let pos = a.current().clone();
        let right = r.right(&pos, &m);
        self.slide = board::Motion::of(&pos, &m).map(|mo| (mo, Instant::now()));
        self.cursor = App::dest(&m);
        self.selected = None;
        let mates = { let mut after = pos.clone(); after.play_unchecked(&m); after.is_checkmate() };
        a.play(m);
        a.due = None;
        let r = a.puzzle.as_mut().expect("a puzzle");
        r.hint = 0;
        if !right {
            r.mistakes += 1;
            r.next = Some((Instant::now() + SLIDE + Duration::from_millis(450), crate::puzzle::Next::Undo));
            return self.warn("No es esa · prueba otra");
        }
        r.step += 1;
        if mates || r.step >= r.p.solution.len() {
            r.step = r.p.solution.len();
            return self.puzzle_over();
        }
        r.next = Some((Instant::now() + SLIDE + Duration::from_millis(200), crate::puzzle::Next::Reply));
        self.say("Bien · sigue");
    }

    // What a puzzle does on its own: the opening move, the replies, a wrong move taken back, the solution shown.
    fn puzzle_tick(&mut self) -> bool {
        use crate::puzzle::Next;
        let Some(a) = &mut self.analysis else { return false };
        let Some(r) = &mut a.puzzle else { return false };
        let Some((at, what)) = r.next else { return false };
        if Instant::now() < at {
            return false;
        }
        r.next = None;
        let color = r.color;
        let mut over = false;
        match what {
            Next::Intro => {
                if a.ply < a.moves.len() {
                    self.slide = board::Motion::of(a.current(), &a.moves[a.ply]).map(|mo| (mo, Instant::now()));
                    a.go(a.moves.len());
                    a.due = None;
                }
            }
            Next::Undo => {
                a.take_back();
                a.due = None;
                self.slide = None;
            }
            Next::Reply | Next::Show => {
                a.go(a.moves.len());
                let pos = a.current().clone();
                let r = a.puzzle.as_mut().expect("a puzzle");
                match r.expected(&pos) {
                    None => over = true,
                    Some(m) => {
                        r.step += 1;
                        r.hint = 0;
                        if r.step >= r.p.solution.len() {
                            over = true;
                        } else if what == Next::Show {
                            r.next = Some((Instant::now() + SLIDE + Duration::from_millis(500), Next::Show));
                        }
                        self.slide = board::Motion::of(&pos, &m).map(|mo| (mo, Instant::now()));
                        self.cursor = App::dest(&m);
                        a.play(m);
                        a.due = None;
                    }
                }
            }
        }
        if over {
            self.puzzle_over();
        } else if what == Next::Intro {
            let side = if color == Color::White { "blancas" } else { "negras" };
            self.say(format!("Juegas con {side}: encuentra la mejor jugada"));
        }
        true
    }

    fn puzzle_over(&mut self) {
        let Some(a) = &mut self.analysis else { return };
        let Some(r) = &mut a.puzzle else { return };
        r.done = true;
        r.next = None;
        let (id, rating, how, clean, daily) = (r.p.id.clone(), r.p.rating, r.result(), r.clean(), r.p.daily);
        self.solved.retain(|(i, ..)| *i != id);
        self.solved.push((id.clone(), rating, how));
        if daily {
            self.cfg.set_raw("daily", &format!("{id} {how}"));
        }
        match how {
            "resuelto" => self.say(if clean { "Resuelto · n otro reto" } else { "Resuelto" }),
            "visto" => self.say("Esa era la solución · n otro reto"),
            _ => self.say("Resuelto con ayuda · n otro reto"),
        }
    }

    fn puzzle_hint(&mut self) {
        let Some(a) = &mut self.analysis else { return };
        let pos = a.current().clone();
        let Some(r) = &mut a.puzzle else { return };
        if r.done || r.next.is_some() || pos.turn() != r.color || a.ply != a.moves.len() {
            return;
        }
        let Some((from, _)) = r.hint_squares(&pos) else { return };
        if r.hint == 0 {
            r.hints += 1;
        }
        r.hint = (r.hint + 1).min(2);
        self.selected = Some(from);
        self.cursor = from;
    }

    fn puzzle_give_up(&mut self) {
        use crate::puzzle::Next;
        let Some(a) = &mut self.analysis else { return };
        let Some(r) = &a.puzzle else { return };
        if r.done {
            return;
        }
        // a wrong move still on the board goes first; the solution follows it
        let wrong = r.next.is_some_and(|(_, n)| n == Next::Undo);
        if wrong {
            a.take_back();
        }
        a.go(a.moves.len());
        let r = a.puzzle.as_mut().expect("a puzzle");
        r.gave_up = true;
        r.next = Some((Instant::now() + Duration::from_millis(if wrong { 250 } else { 0 }), Next::Show));
        self.selected = None;
    }

    // Whether the daily puzzle was done, and how: from the settings, for today's id.
    pub fn daily_result(&self) -> Option<String> {
        let id = self.daily.as_ref()?["puzzle"]["id"].as_str()?;
        let saved = self.cfg.get_raw("daily")?;
        let (sid, how) = saved.split_once(' ')?;
        (sid == id).then(|| how.to_string())
    }

    // ── keys ─────────────────────────────────────────────────────────────────────────────────────────────────────

    pub fn tabs(&self) -> Vec<Tab> {
        let mut t = vec![Tab::Home];
        if self.game.is_some() || self.opening.is_some() {
            t.push(Tab::Game);
        }
        t.push(Tab::History);
        if self.analysis.is_some() {
            t.push(Tab::Analysis);
        }
        t.push(Tab::Config);
        t
    }

    fn key(&mut self, k: KeyEvent) -> bool {
        if k.kind == KeyEventKind::Release {
            return false;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return true;
        }
        // Cmd Shift R (in terminals that pass Cmd on, as Ghostty and kitty do): start again, back on this tab
        if k.modifiers.contains(KeyModifiers::SUPER) && matches!(k.code, KeyCode::Char('r' | 'R')) {
            self.save_for_restart();
            self.restart = true;
            self.quit = true;
            return true;
        }
        if k.modifiers.contains(KeyModifiers::SUPER) {
            return false; // other Cmd keys are not ours, and must not act as the letter alone
        }
        if self.modal.is_some() {
            self.modal_key(k);
            return true;
        }
        if self.field.is_some() {
            self.field_key(k);
            return true;
        }
        if self.setup.is_some() {
            self.setup_key(k);
            return true;
        }
        if self.help {
            self.help = false;
            return true;
        }
        if self.api.is_none() {
            self.login_key(k);
            return true;
        }
        if self.wait.is_some() && matches!(k.code, KeyCode::Esc) {
            self.end_wait();
            self.say("Cancelado");
            return true;
        }
        // while a move is typed, letters are the move's: q may be a queen, ? an annotation
        let typing = self.entry_active() && !self.entry.is_empty();
        if typing && k.code == KeyCode::Tab {
            let ghost = self.entry_ghost();
            if !ghost.is_empty() {
                self.entry.push_str(&ghost);
                return true;
            }
        }
        let letters_typed = self.entry_active() && self.input() != "cursor";
        // 1 to 5: straight to a tab (no move starts with a number, so they never get in the way of one)
        if let KeyCode::Char(d @ '1'..='9') = k.code {
            if !typing && !ctrl {
                if let Some(tab) = self.tabs().get(d as usize - '1' as usize).copied() {
                    if tab == Tab::History {
                        self.show_history();
                    } else {
                        self.tab = tab;
                    }
                    return true;
                }
            }
        }
        match k.code {
            KeyCode::Char('?' | 'q') if typing || (letters_typed && k.code == KeyCode::Char('q')) => {}
            KeyCode::Tab | KeyCode::BackTab => {
                let tabs = self.tabs();
                let i = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
                let n = tabs.len();
                let next = tabs[if k.code == KeyCode::Tab { (i + 1) % n } else { (i + n - 1) % n }];
                if next == Tab::History {
                    self.show_history();
                } else {
                    self.tab = next;
                }
                return true;
            }
            KeyCode::Char('?') => {
                self.help = true;
                return true;
            }
            KeyCode::Char('q') => {
                self.act(Act::Quit);
                return true;
            }
            _ => {}
        }
        match self.tab {
            Tab::Home => self.home_key(k),
            Tab::Game => self.game_key(k),
            Tab::History => self.history_key(k),
            Tab::Analysis => self.analysis_key(k),
            Tab::Config => self.config_key(k),
        }
        true
    }

    fn login_key(&mut self, k: KeyEvent) {
        match (&self.login, k.code) {
            (Login::Waiting { cancel, .. }, KeyCode::Esc) => {
                cancel.store(true, Ordering::Relaxed);
                self.login = Login::Idle;
            }
            (Login::Waiting { url, .. }, KeyCode::Char('c')) => {
                let url = url.clone();
                copy(&url);
                self.say("Enlace copiado: pégalo en el navegador");
            }
            (Login::Waiting { url, .. }, KeyCode::Enter) => crate::auth::open_browser(&url.clone()),
            (Login::Idle, KeyCode::Enter) => self.start_login(),
            (Login::Idle, KeyCode::Char('t')) => self.field = Some(Field { label: "Token de Lichess", text: String::new(), purpose: FieldFor::Token }),
            (_, KeyCode::Char('q') | KeyCode::Esc) => self.quit = true,
            _ => {}
        }
    }

    // Inicio's right side: your games, challenges, training, your ratings. (The left side is the tiles.)
    pub fn rows(&self, col: usize) -> Vec<Row> {
        if col == 0 {
            return vec![];
        }
        let mut r = vec![Row::Head("Tus partidas")];
        if self.playing.is_empty() {
            r.push(Row::Info("Ninguna en curso".into()));
        }
        r.extend((0..self.playing.len()).map(Row::Game));
        r.push(Row::Head("Desafíos"));
        if self.challenges.is_empty() {
            r.push(Row::Info("Nadie te ha desafiado".into()));
        }
        r.extend((0..self.challenges.len()).map(Row::Challenge));
        r.extend([Row::Head("Entrenar"), Row::Daily, Row::Puzzle, Row::History, Row::Board]);
        if !self.solved.is_empty() {
            r.push(Row::Head("Retos de hoy"));
            r.extend(self.solved.iter().rev().take(6).map(|(id, rating, how)| Row::Info(format!("#{id:<8} {rating:<6} {how}"))));
        }
        if let Some(me) = &self.me {
            r.push(Row::Head("Tu perfil"));
            r.extend(me.ratings.iter().map(|(name, rating, prov)| Row::Info(format!("{name:<20} {rating}{}", if *prov { "?" } else { "" }))));
        }
        r
    }

    // Keeps a column's selection on a row that can be chosen.
    fn fix_sel(&mut self, col: usize) {
        let rows = self.rows(col);
        let mut i = self.sel[col].min(rows.len().saturating_sub(1));
        if !rows.get(i).is_some_and(Row::selectable) {
            i = (i..rows.len()).chain((0..i).rev()).find(|&j| rows[j].selectable()).unwrap_or(0);
        }
        self.sel[col] = i;
    }
    fn move_sel(&mut self, dir: i64) {
        let rows = self.rows(self.col);
        let mut i = self.sel[self.col] as i64;
        loop {
            i += dir;
            if i < 0 || i >= rows.len() as i64 {
                return;
            }
            if rows[i as usize].selectable() {
                self.sel[self.col] = i as usize;
                return;
            }
        }
    }
    pub fn current_row(&self) -> Option<Row> {
        self.rows(self.col).get(self.sel[self.col]).cloned()
    }

    // ── setting up a game ────────────────────────────────────────────────────────────────────────────────────────

    pub fn open_setup(&mut self, kind: SetupKind) {
        let name = match &self.again {
            Some(Again::Friend(n)) => n.clone(),
            _ => String::new(),
        };
        // a friend's name first when there is none yet; else straight on the button
        let mut st = Setup { kind, row: 0, name };
        st.row = st.fields().iter().position(|f| *f == if kind == SetupKind::Friend && st.name.is_empty() { SetupField::Name } else { SetupField::Go }).unwrap_or(0);
        self.setup = Some(st);
    }

    fn setup_adjust(&mut self, dir: i64) {
        let Some(st) = &mut self.setup else { return };
        let step = |i: usize, n: usize| (i as i64 + dir).rem_euclid(n as i64) as usize;
        match st.field() {
            SetupField::Kind => {
                let kinds = [SetupKind::Seek, SetupKind::Ai, SetupKind::Friend];
                let i = kinds.iter().position(|k| *k == st.kind).unwrap_or(0);
                st.kind = kinds[step(i, 3)];
                st.row = 0;
            }
            SetupField::Clock if st.kind == SetupKind::Seek => {
                self.seek_clock = step(self.seek_clock, SEEKS.len());
                self.cfg.set_raw("seek", &self.seek_clock.to_string());
            }
            SetupField::Clock => {
                self.clock = step(self.clock, CLOCKS.len());
                self.cfg.set_raw("clock", &self.clock.to_string());
            }
            SetupField::Level => {
                self.level = (self.level as i64 + dir).clamp(1, 8) as usize;
                self.cfg.set_raw("level", &self.level.to_string());
            }
            SetupField::Side => {
                self.side = step(self.side, 3);
                self.cfg.set_raw("side", &self.side.to_string());
            }
            SetupField::Rated => {
                self.rated = !self.rated;
                self.cfg.set_raw("rated", if self.rated { "sí" } else { "no" });
            }
            SetupField::Name | SetupField::Go => {}
        }
    }

    // Starts what is set up: from any row, as the button says.
    fn setup_go(&mut self) {
        let Some(st) = &mut self.setup else { return };
        match st.kind {
            SetupKind::Seek => {
                self.setup = None;
                self.seek(SEEKS[self.seek_clock]);
            }
            SetupKind::Ai => {
                self.setup = None;
                self.play_ai();
            }
            SetupKind::Friend if st.name.trim().is_empty() => {
                st.row = st.fields().iter().position(|f| *f == SetupField::Name).unwrap_or(0);
                self.warn("Escribe el nombre de tu amigo en Lichess");
            }
            SetupKind::Friend => {
                let name = st.name.clone();
                self.setup = None;
                self.challenge(&name);
            }
        }
    }

    fn setup_key(&mut self, k: KeyEvent) {
        let Some(st) = &mut self.setup else { return };
        let n = st.fields().len();
        let naming = st.field() == SetupField::Name;
        match k.code {
            KeyCode::Esc => self.setup = None,
            KeyCode::Enter => self.setup_go(),
            KeyCode::Up | KeyCode::BackTab => st.row = (st.row + n - 1) % n,
            KeyCode::Down | KeyCode::Tab => st.row = (st.row + 1) % n,
            KeyCode::Left => self.setup_adjust(-1),
            KeyCode::Right => self.setup_adjust(1),
            KeyCode::Backspace if naming => {
                st.name.pop();
            }
            KeyCode::Char(c) if naming && !k.modifiers.contains(KeyModifiers::CONTROL) => {
                if st.name.chars().count() < 30 && (c.is_alphanumeric() || "_-@".contains(c)) {
                    st.name.push(c);
                }
            }
            KeyCode::Char('k') => st.row = (st.row + n - 1) % n,
            KeyCode::Char('j') => st.row = (st.row + 1) % n,
            KeyCode::Char('h') => self.setup_adjust(-1),
            KeyCode::Char('l') | KeyCode::Char(' ') => self.setup_adjust(1),
            _ => {}
        }
    }

    // A tile or an action on Inicio's left side.
    pub fn quick(&mut self, i: usize) {
        match i {
            i if i < SEEKS.len() => self.seek(SEEKS[i]),
            i if i < TILES => self.open_setup(SetupKind::Seek),
            i => match i - TILES {
                0 => self.open_setup(SetupKind::Seek),
                1 => self.open_setup(SetupKind::Friend),
                _ => self.open_setup(SetupKind::Ai),
            },
        }
    }

    fn activate(&mut self, row: Row) {
        match row {
            Row::History => self.show_history(),
            Row::Daily => self.fetch_puzzle(true),
            Row::Puzzle => self.fetch_puzzle(false),
            Row::Board => self.open_analysis(Analysis::new(shakmaty::Chess::default(), "Tablero de análisis".into(), "desde el principio".into())),
            Row::Game(i) => {
                if let Some(id) = self.playing.get(i).map(|g| g.id.clone()) {
                    self.open_game(&id, false);
                }
            }
            Row::Challenge(i) => self.accept(i),
            Row::Head(_) | Row::Info(_) => {}
        }
    }

    fn home_key(&mut self, k: KeyEvent) {
        let row = self.current_row();
        let last = TILES + ACTIONS.len() - 1;
        let i = self.sel[0].min(last);
        let left = self.col == 0;
        match k.code {
            // the tiles go three to a row; the actions under them one to a row
            KeyCode::Up | KeyCode::Char('k') if left => {
                self.sel[0] = match i {
                    i if i < 3 => i,
                    i if i < TILES => i - 3,
                    i if i == TILES => TILES - 2,
                    i => i - 1,
                }
            }
            KeyCode::Down | KeyCode::Char('j') if left => {
                self.sel[0] = match i {
                    i if i + 3 < TILES => i + 3,
                    i if i < TILES => TILES,
                    i => (i + 1).min(last),
                }
            }
            KeyCode::Left | KeyCode::Char('h') if left => {
                if i < TILES && i % 3 > 0 {
                    self.sel[0] = i - 1;
                }
            }
            KeyCode::Right | KeyCode::Char('l') if left => {
                if i < TILES && i % 3 < 2 {
                    self.sel[0] = i + 1;
                } else {
                    self.col = 1;
                    self.fix_sel(1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_sel(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_sel(1),
            KeyCode::Left | KeyCode::Char('h') => self.col = 0,
            KeyCode::Enter | KeyCode::Char(' ') if left => self.quick(i),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(r) = row {
                    self.activate(r);
                }
            }
            KeyCode::Char('c') => self.open_setup(SetupKind::Seek),
            KeyCode::Char('a') => self.open_setup(SetupKind::Friend),
            KeyCode::Char('o') => self.open_setup(SetupKind::Ai),
            KeyCode::Char('p') => {
                self.rated = !self.rated;
                self.cfg.set_raw("rated", if self.rated { "sí" } else { "no" });
                self.say(if self.rated { "Partidas rápidas con puntos" } else { "Partidas rápidas amistosas" });
            }
            KeyCode::Char('x') if !left => {
                if let Some(Row::Challenge(i)) = row {
                    self.decline(i);
                }
            }
            KeyCode::Char('r') => {
                self.refresh_playing();
                self.say("Partidas al día");
            }
            KeyCode::Char('n') => self.play_again(),
            KeyCode::Esc if self.game.is_some() => self.tab = Tab::Game,
            _ => {}
        }
    }

    // Moves the cursor as the board is seen: up the screen, or right. In 3D it follows the camera.
    fn move_cursor(&mut self, up: i32, right: i32) {
        let (df, dr) = if self.three_d() {
            let ((uf, ur), (rf, rr)) = Proj::arrows(self.cam_target);
            (up * uf + right * rf, up * ur + right * rr)
        } else if self.white_bottom() {
            (right, up)
        } else {
            (-right, -up)
        };
        let file = (self.cursor.file() as i32 + df).clamp(0, 7);
        let rank = (self.cursor.rank() as i32 + dr).clamp(0, 7);
        self.cursor = Square::new((rank * 8 + file) as u32);
    }

    fn step_view(&mut self, dir: i64) {
        let Some(g) = &mut self.game else { return };
        let end = g.moves.len();
        let now = g.view.unwrap_or(end) as i64;
        let next = (now + dir).clamp(0, end as i64) as usize;
        g.view = (next < end).then_some(next);
        self.selected = None;
    }

    fn game_key(&mut self, k: KeyEvent) {
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        if self.game.is_none() {
            if k.code == KeyCode::Esc {
                self.tab = Tab::Home;
            }
            return;
        }
        // in every mode: the camera, the moves already played, Ctrl and a letter
        if self.camera_key(&k) {
            return;
        }
        match k.code {
            KeyCode::Left if shift => return self.step_view(-1),
            KeyCode::Right if shift => return self.step_view(1),
            KeyCode::Home => return self.step_view(-10_000),
            KeyCode::End => return self.step_view(10_000),
            KeyCode::Char(c) if ctrl => {
                let a = match c {
                    'f' => Act::Flip,
                    'v' => Act::View,
                    'd' => Act::Draw,
                    'x' => Act::Decline,
                    't' => Act::Takeback,
                    'r' => Act::Resign,
                    'a' => Act::Abort,
                    'g' => Act::Claim,
                    'o' => Act::Lichess,
                    'n' => Act::Again,
                    'e' => Act::Chat,
                    'y' => Act::Analyse,
                    'u' => {
                        self.entry.clear();
                        return;
                    }
                    _ => return,
                };
                return self.act(a);
            }
            _ => {}
        }
        let mode = self.input();
        if self.entry_active() {
            match k.code {
                KeyCode::Esc => {
                    if !self.entry.is_empty() {
                        self.entry.clear();
                    } else if self.premove.take().is_some() {
                        self.say("Premove borrada");
                    } else if mode == "cursor" {
                        self.entry_focus = false;
                    } else if self.selected.is_some() {
                        self.selected = None;
                    } else if self.game.as_ref().is_some_and(|g| g.view.is_some()) {
                        self.step_view(10_000);
                    } else {
                        self.tab = Tab::Home;
                    }
                }
                KeyCode::Enter => {
                    if !self.entry.trim().is_empty() {
                        self.submit_entry();
                        if mode == "cursor" {
                            self.entry_focus = false;
                        }
                    } else if mode == "mixta" {
                        self.select_or_move(self.cursor);
                    }
                }
                KeyCode::Backspace if alt || ctrl => self.entry.clear(),
                KeyCode::Backspace => {
                    self.entry.pop();
                }
                KeyCode::Left if mode == "notación" => self.step_view(-1),
                KeyCode::Right if mode == "notación" => self.step_view(1),
                KeyCode::Up if mode == "mixta" => self.move_cursor(1, 0),
                KeyCode::Down if mode == "mixta" => self.move_cursor(-1, 0),
                KeyCode::Left if mode == "mixta" => self.move_cursor(0, -1),
                KeyCode::Right if mode == "mixta" => self.move_cursor(0, 1),
                KeyCode::Char(' ') if self.entry.is_empty() && mode == "mixta" => self.select_or_move(self.cursor),
                KeyCode::Char(c) => {
                    if self.entry.chars().count() < 24 {
                        self.entry.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        // cursor mode: one letter per command
        let g = self.game.as_ref().expect("open");
        let (over, live) = (g.finished(), !g.finished());
        match k.code {
            KeyCode::Char(',') => self.step_view(-1),
            KeyCode::Char('.') => self.step_view(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_cursor(1, 0),
            KeyCode::Down | KeyCode::Char('j') => self.move_cursor(-1, 0),
            KeyCode::Left | KeyCode::Char('h') => self.move_cursor(0, -1),
            KeyCode::Right | KeyCode::Char('l') => self.move_cursor(0, 1),
            KeyCode::Enter | KeyCode::Char(' ') => self.select_or_move(self.cursor),
            KeyCode::Esc => {
                if self.selected.is_some() {
                    self.selected = None;
                } else if self.premove.is_some() {
                    self.premove = None;
                    self.say("Premove borrada");
                } else if g.view.is_some() {
                    self.step_view(10_000);
                } else {
                    self.tab = Tab::Home;
                }
            }
            KeyCode::Char('/' | ':') if live => {
                self.entry_focus = true;
                if k.code == KeyCode::Char(':') {
                    self.entry = ":".into();
                }
            }
            KeyCode::Char('f') => self.act(Act::Flip),
            KeyCode::Char('v') => self.act(Act::View),
            KeyCode::Char('o') => self.act(Act::Lichess),
            KeyCode::Char('d') => self.act(Act::Draw),
            KeyCode::Char('D' | 'x' | 'T') => self.act(Act::Decline),
            KeyCode::Char('t') => self.act(Act::Takeback),
            KeyCode::Char('r') => self.act(Act::Resign),
            KeyCode::Char('a') if live => self.act(Act::Abort),
            KeyCode::Char('c') => self.act(Act::Claim),
            KeyCode::Char('m') => self.act(Act::Chat),
            KeyCode::Char('n') if over => self.act(Act::Again),
            KeyCode::Char('a') if over => self.act(Act::Analyse),
            _ => {}
        }
    }

    fn config_key(&mut self, k: KeyEvent) {
        let s = &SETTINGS[self.cfg_row];
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.cfg_row = self.cfg_row.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.cfg_row = (self.cfg_row + 1).min(SETTINGS.len() - 1),
            KeyCode::Left | KeyCode::Char('h') => self.cfg.step(s.key, -1),
            KeyCode::Right | KeyCode::Char('l') => self.cfg.step(s.key, 1),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if s.key == "logout" {
                    self.modal = Some(Modal { title: "¿Salir de la cuenta?".into(), text: vec!["El token se borra de este equipo y se revoca en Lichess.".into()], buttons: vec!["Cancelar".into(), "Salir de la cuenta".into()], chosen: 0, danger: true, ask: Ask::Logout });
                } else {
                    self.cfg.step(s.key, 1);
                }
            }
            KeyCode::Esc => self.tab = if self.game.is_some() { Tab::Game } else { Tab::Home },
            _ => {}
        }
        self.apply_look();
    }

    fn modal_key(&mut self, k: KeyEvent) {
        let Some(m) = &mut self.modal else { return };
        let n = m.buttons.len();
        let promo = |c: char| match c {
            'q' | 'd' => Some(Role::Queen),
            'r' | 't' => Some(Role::Rook),
            'b' | 'a' => Some(Role::Bishop),
            'n' | 'c' => Some(Role::Knight),
            _ => None,
        };
        match k.code {
            KeyCode::Left | KeyCode::Char('h') | KeyCode::BackTab => m.chosen = (m.chosen + n - 1) % n,
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab => m.chosen = (m.chosen + 1) % n,
            KeyCode::Esc => self.modal = None,
            KeyCode::Enter | KeyCode::Char(' ') => {
                let chosen = m.chosen;
                self.choose(chosen);
            }
            KeyCode::Char(c) if matches!(m.ask, Ask::Promote(..)) => {
                if let Some(role) = promo(c) {
                    let i = [Role::Queen, Role::Rook, Role::Bishop, Role::Knight].iter().position(|r| *r == role).unwrap_or(0);
                    self.choose(i);
                }
            }
            _ => {}
        }
    }

    pub fn choose(&mut self, i: usize) {
        let Some(m) = self.modal.take() else { return };
        match (m.ask, i) {
            (Ask::Promote(from, to), i) => self.promote(from, to, [Role::Queen, Role::Rook, Role::Bishop, Role::Knight][i.min(3)]),
            (Ask::Resign, 1) => self.post_game("resign", ""),
            (Ask::Abort, 1) => self.post_game("abort", ""),
            (Ask::Quit, 1) => self.quit = true,
            (Ask::Logout, 1) => self.logout(),
            _ => {}
        }
    }

    fn field_key(&mut self, k: KeyEvent) {
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let Some(f) = &mut self.field else { return };
        match k.code {
            KeyCode::Esc => self.field = None,
            KeyCode::Backspace if alt || ctrl => f.text.clear(),
            KeyCode::Backspace => {
                f.text.pop();
            }
            KeyCode::Char('u') if ctrl => f.text.clear(),
            KeyCode::Char(c) if !ctrl => f.text.push(c),
            KeyCode::Enter => {
                let f = self.field.take().expect("open");
                match f.purpose {
                    FieldFor::Chat => self.send_chat(&f.text),
                    FieldFor::Token => {
                        let t = f.text.trim().to_string();
                        if !t.is_empty() {
                            self.signed_in(&t);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // ── the mouse ────────────────────────────────────────────────────────────────────────────────────────────────

    fn click_3d(&mut self, x: usize, y: usize) -> bool {
        let Some((bx, by, proj, ux, uy)) = self.hits.board3d else { return false };
        let Some(sq) = (x >= bx && y >= by).then(|| proj.pick_at((x - bx) as f64 * ux + ux / 2.0, (y - by) as f64 * uy + uy / 2.0)).flatten() else { return false };
        self.cursor = sq;
        if self.tab == Tab::Analysis {
            self.analysis_select(sq);
        } else {
            self.select_or_move(sq);
        }
        true
    }

    fn mouse(&mut self, m: MouseEvent) -> bool {
        let (x, y) = (m.column as usize, m.row as usize);
        // on the 3D board a press may become a drag that turns the camera; it is a click only if it does not move
        let on_3d = matches!(self.tab, Tab::Game | Tab::Analysis) && self.hits.board3d.is_some_and(|(bx, by, ..)| x >= bx && y >= by) && self.modal.is_none() && self.field.is_none() && !self.help;
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if on_3d => {
                self.drag = Some((x, y, self.cam_target, false));
                return false;
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some((x0, y0, cam, _)) = self.drag else { return false };
                let (dx, dy) = (x as f64 - x0 as f64, y as f64 - y0 as f64);
                if dx.abs() + dy.abs() < 1.0 {
                    return false;
                }
                let target = Camera { yaw: cam.yaw - dx * 3.0, pitch: (cam.pitch - dy * 2.5).clamp(20.0, 88.0), zoom: cam.zoom };
                self.cam_target = target;
                self.cam = target;
                self.drag = Some((x0, y0, cam, true));
                return true;
            }
            MouseEventKind::Up(MouseButton::Left) => {
                match self.drag.take() {
                    Some((_, _, _, true)) => self.cfg.set_raw("pitch", &format!("{:.0}", self.cam_target.pitch)),
                    Some((x0, y0, _, false)) => {
                        // a click: the square under where it was pressed
                        return self.click_3d(x0, y0);
                    }
                    None => {}
                }
                return false;
            }
            MouseEventKind::Down(MouseButton::Left) => {}
            MouseEventKind::Down(MouseButton::Right) if self.tab == Tab::Game => {
                self.selected = None;
                self.premove = None;
                return true;
            }
            MouseEventKind::ScrollUp if self.tab == Tab::Home => {
                self.move_sel(-1);
                return true;
            }
            MouseEventKind::ScrollDown if self.tab == Tab::Home => {
                self.move_sel(1);
                return true;
            }
            MouseEventKind::ScrollUp if self.tab == Tab::History => {
                self.hist_sel = self.hist_sel.saturating_sub(1);
                return true;
            }
            MouseEventKind::ScrollDown if self.tab == Tab::History => {
                self.hist_move(1);
                return true;
            }
            MouseEventKind::ScrollUp if self.tab == Tab::Analysis => {
                self.analysis_step(-1);
                return true;
            }
            MouseEventKind::ScrollDown if self.tab == Tab::Analysis => {
                self.analysis_step(1);
                return true;
            }
            MouseEventKind::ScrollUp if self.tab == Tab::Game => {
                self.step_view(-1);
                return true;
            }
            MouseEventKind::ScrollDown if self.tab == Tab::Game => {
                self.step_view(1);
                return true;
            }
            _ => return false,
        }
        if self.modal.is_some() || self.field.is_some() || self.help {
            return false;
        }
        if y == 0 {
            if let Some(&(_, _, tab)) = self.hits.tabs.iter().find(|(a, b, _)| (*a..*b).contains(&x)) {
                self.tab = tab;
                return true;
            }
            return false;
        }
        match self.tab {
            Tab::Game => {
                if let Some((bx, by, proj, ux, uy)) = self.hits.board3d {
                    if let Some(sq) = (x >= bx && y >= by).then(|| proj.pick_at((x - bx) as f64 * ux + ux / 2.0, (y - by) as f64 * uy + uy / 2.0)).flatten() {
                        self.cursor = sq;
                        self.select_or_move(sq);
                        return true;
                    }
                }
                if let Some((bx, by, sw, sh, coords, wb)) = self.hits.board {
                    let look = board::Look { style: board::Style::Symbol, sw, sh, coords, theme: board::theme(""), accent: [0; 3] };
                    if let Some(sq) = (x >= bx && y >= by).then(|| board::hit(&look, x - bx, y - by, wb)).flatten() {
                        self.cursor = sq;
                        self.select_or_move(sq);
                        return true;
                    }
                }
            }
            Tab::Home => {
                if let Some(&(_, _, _, col, row)) = self.hits.rows.iter().find(|(ry, a, b, _, _)| *ry == y && (*a..*b).contains(&x)) {
                    // a click selects; a click on the selected row does what Enter does
                    let again = self.col == col && self.sel[col] == row;
                    self.col = col;
                    self.sel[col] = row;
                    if again && col == 0 {
                        self.quick(row);
                    } else if again {
                        if let Some(r) = self.current_row() {
                            self.activate(r);
                        }
                    }
                    return true;
                }
            }
            Tab::Analysis => {
                let sq = if let Some((bx, by, proj, ux, uy)) = self.hits.board3d {
                    (x >= bx && y >= by).then(|| proj.pick_at((x - bx) as f64 * ux + ux / 2.0, (y - by) as f64 * uy + uy / 2.0)).flatten()
                } else if let Some((bx, by, sw, sh, coords, wb)) = self.hits.board {
                    let look = board::Look { style: board::Style::Symbol, sw, sh, coords, theme: board::theme(""), accent: [0; 3] };
                    (x >= bx && y >= by).then(|| board::hit(&look, x - bx, y - by, wb)).flatten()
                } else {
                    None
                };
                if let Some(sq) = sq {
                    self.cursor = sq;
                    self.analysis_select(sq);
                    return true;
                }
            }
            Tab::History => {
                if let Some(&(_, _, _, _, i)) = self.hits.rows.iter().find(|(ry, _, _, _, _)| *ry == y) {
                    if self.hist_sel == i {
                        self.open_past(i);
                    }
                    self.hist_sel = i;
                    return true;
                }
            }
            Tab::Config => {
                if let Some(&(_, i)) = self.hits.settings.iter().find(|(ry, _)| *ry == y) {
                    if self.cfg_row == i {
                        self.config_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                    }
                    self.cfg_row = i;
                    return true;
                }
            }
        }
        false
    }
}

fn copy(text: &str) {
    use std::io::Write;
    let tool = if cfg!(target_os = "macos") { "pbcopy" } else { "wl-copy" };
    if let Ok(mut child) = std::process::Command::new(tool).stdin(std::process::Stdio::piped()).spawn() {
        if let Some(stdin) = child.stdin.as_mut() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with(moves: &str) -> App {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = App::new(tx, Config::default());
        app.game = Some(crate::game::sample(moves, "started"));
        app.tab = Tab::Game;
        app
    }
    fn opponent_plays(app: &mut App, moves: &str) {
        app.game_line(&serde_json::json!({"type": "gameState", "moves": moves, "wtime": 600000, "btime": 600000, "status": "started"}));
    }
    fn sent(app: &App) -> Option<String> {
        app.game.as_ref().and_then(|g| g.pending.as_ref().map(|p| p.uci.clone()))
    }

    #[test]
    fn premoves_go_the_moment_it_is_your_turn() {
        // white, after e4: black to move; a knight chosen on the board, then where it goes
        let mut app = app_with("e2e4");
        app.select_or_move(Square::G1);
        assert_eq!(app.targets().len(), 3, "by how a knight moves: e2 f3 h3");
        app.select_or_move(Square::F3);
        assert_eq!(app.premove, Some(Premove::Squares(Square::G1, Square::F3, None)));
        opponent_plays(&mut app, "e2e4 e7e5");
        assert_eq!(sent(&app).as_deref(), Some("g1f3"));
        assert_eq!(app.premove, None);

        // through its own pawn: allowed as a premove, dropped when it is still not legal
        let mut app = app_with("e2e4");
        app.select_or_move(Square::A1);
        app.select_or_move(Square::A3);
        assert!(app.premove.is_some());
        opponent_plays(&mut app, "e2e4 e7e5");
        assert_eq!(sent(&app), None);
        assert_eq!(app.premove, None);

        // typed, in Spanish
        let mut app = app_with("e2e4");
        app.cfg.set_raw("notation", "española");
        app.entry = "Cf3".into();
        app.submit_entry();
        assert_eq!(app.premove, Some(Premove::Squares(Square::G1, Square::F3, None)));
        opponent_plays(&mut app, "e2e4 c7c5");
        assert_eq!(sent(&app).as_deref(), Some("g1f3"));
    }

    #[test]
    fn a_restart_comes_back_where_it_was() {
        let mut app = app_with("e2e4");
        let sans: Vec<String> = ["e4", "e5", "Nf3", "Nc6", "Bb5"].map(String::from).to_vec();
        let mut a = Analysis::from_sans(shakmaty::Chess::default(), &sans, "Yo vs Rival".into(), "Rápida".into());
        a.go(3);
        a.white_bottom = false;
        app.open_analysis(a);
        let state = app.restart_state();
        let mut back = app_with("");
        back.game = None;
        back.resume(&state);
        assert_eq!(back.tab, Tab::Analysis);
        let a = back.analysis.as_ref().unwrap();
        assert_eq!((a.ply, a.moves.len(), a.white_bottom, a.title.as_str()), (3, 5, false, "Yo vs Rival"));
        // Cmd Shift R asks for it
        app.key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SUPER | KeyModifiers::SHIFT));
        assert!(app.restart && app.quit);
    }

    #[test]
    fn the_camera_has_room_to_play() {
        let mut app = app_with("e2e4");
        app.cfg.set_raw("view", "3d");
        // the views go round, from your side, the short way
        app.game_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE));
        assert_eq!((app.cam_target.yaw, app.cam_target.pitch), (45.0, 40.0));
        app.game_key(KeyEvent::new(KeyCode::Char('<'), KeyModifiers::NONE));
        app.game_key(KeyEvent::new(KeyCode::Char('<'), KeyModifiers::NONE));
        assert_eq!(app.cam_target.yaw, -45.0, "esquina opuesta, not all the way round");
        // zoom, and = back to normal; with something typed, + is part of the move
        app.game_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));
        assert!(app.cam_target.zoom > 1.0);
        app.game_key(KeyEvent::new(KeyCode::Char('='), KeyModifiers::NONE));
        assert_eq!((app.cam_target.yaw, app.cam_target.pitch, app.cam_target.zoom), (0.0, 52.0, 1.0));
        app.entry = "Qh5".into();
        app.game_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));
        assert_eq!(app.entry, "Qh5+");
        // a drag on the board turns it; a press without moving is a click
        app.hits.board3d = Some((1, 2, Proj::new(app.cam, 80, 60), 1.0, 2.0));
        let at = |kind, x, y| MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE };
        app.mouse(at(MouseEventKind::Down(MouseButton::Left), 40, 20));
        app.mouse(at(MouseEventKind::Drag(MouseButton::Left), 50, 17));
        app.mouse(at(MouseEventKind::Up(MouseButton::Left), 50, 17));
        assert_eq!((app.cam_target.yaw, app.cam_target.pitch), (-30.0, 59.5));
    }

    #[test]
    fn a_puzzle_takes_back_wrong_moves_and_answers_right_ones() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut app = App::new(tx, Config::default());
        app.open_puzzle(&crate::puzzle::tests::daily(), true);
        assert_eq!(app.tab, Tab::Analysis);
        let settle = |app: &mut App| {
            for _ in 0..50 {
                if let Some(r) = app.analysis.as_mut().and_then(|a| a.puzzle.as_mut()) {
                    if let Some((_, n)) = r.next {
                        r.next = Some((Instant::now(), n));
                    }
                }
                app.puzzle_tick();
            }
        };
        settle(&mut app); // f4 is played
        let a = app.analysis.as_ref().unwrap();
        assert_eq!(a.ply, a.moves.len());
        let n = a.moves.len();
        // a wrong move is shown, then taken back
        app.entry = "Qg4".into();
        app.submit_analysis();
        assert_eq!(app.analysis.as_ref().unwrap().moves.len(), n + 1);
        settle(&mut app);
        assert_eq!(app.analysis.as_ref().unwrap().moves.len(), n);
        assert_eq!(app.puzzle().unwrap().mistakes, 1);
        // the right one brings the reply, and the last one solves it
        app.entry = "Bg4".into();
        app.submit_analysis();
        settle(&mut app);
        assert_eq!(app.analysis.as_ref().unwrap().moves.len(), n + 2);
        app.entry = "Rxd8".into();
        app.submit_analysis();
        let r = app.puzzle().unwrap();
        assert!(r.done);
        assert_eq!(r.result(), "con ayuda");
        assert!(!app.analysis.as_ref().unwrap().engine_on, "the engine only when asked for");
        assert_eq!(app.solved.len(), 1);
        // a hint marks the piece; giving up plays the rest
        app.open_puzzle(&crate::puzzle::tests::daily(), false);
        settle(&mut app);
        app.puzzle_hint();
        assert_eq!(app.selected, Some(Square::D7));
        app.puzzle_give_up();
        settle(&mut app);
        let r = app.puzzle().unwrap();
        assert!(r.done && r.gave_up);
        assert_eq!(r.result(), "visto");
    }

    #[test]
    fn the_chat() {
        let mut app = app_with("e2e4");
        app.me = Some(crate::lichess::Account { id: "yo".into(), name: "Yo".into(), ratings: vec![] });
        app.entry = ":chat hola, suerte".into();
        app.submit_entry();
        assert_eq!(app.chat.len(), 1);
        assert!(app.chat[0].mine && app.chat[0].text == "hola, suerte");
        // Lichess sends your own line back: it is not shown twice
        app.game_line(&serde_json::json!({"type": "chatLine", "room": "player", "username": "Yo", "text": "hola, suerte"}));
        app.game_line(&serde_json::json!({"type": "chatLine", "room": "player", "username": "Rival", "text": "igualmente"}));
        app.game_line(&serde_json::json!({"type": "chatLine", "room": "player", "username": "lichess", "text": "Takeback sent"}));
        app.game_line(&serde_json::json!({"type": "chatLine", "room": "spectator", "username": "otro", "text": "no se ve"}));
        assert_eq!(app.chat.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["hola, suerte", "igualmente", "Takeback sent"]);
        assert!(app.chat[2].system && !app.chat[1].mine);
        // Ctrl E opens it; Stockfish does not read it
        app.game_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert!(matches!(app.field, Some(Field { purpose: FieldFor::Chat, .. })));
    }
}
