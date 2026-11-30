// The whole screen as one string, every row exactly as wide as the terminal: the tab bar, the view of the tab you
// are on, the line of keys; then whatever goes over it (help, a question, a field, the wait for a game). Along the
// way it records where things were drawn, so a click can find them.
use crate::app::{clock_name, App, FieldFor, Login, Row, Tab, CLOCKS, SIDES};
use crate::board::{self, Look, Marks, Style};
use crate::game::{self, Game, Notation};
use crate::view3d::{self, Proj, Scene};
use crate::store::SETTINGS;
use crate::ui::{self, bgc, bold, cell, center, cut, ends, fg, fgc, fit, frame, gray, pane, plain, rib, soft, spaces, strong, txt, width, Rgb, RED, RESET};
use shakmaty::{Color, Position};
use std::time::Instant;

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
fn spinner(since: Instant) -> char {
    SPINNER[(since.elapsed().as_millis() / 90) as usize % SPINNER.len()]
}

// "9:41", "1:02:03", "8.4" under ten seconds.
pub fn clock_text(ms: i64) -> String {
    let s = ms / 1000;
    if ms < 10_000 {
        format!("{}.{}", s, (ms % 1000) / 100)
    } else if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl App {
    pub fn render(&mut self, w: usize, h: usize) -> String {
        let (w, h) = (w.max(20), h.max(6));
        self.hits = Default::default();
        self.img_used = false;
        // the picture sent last frame is decoded by now: it goes on screen as the old one leaves, in one instant
        if let Some(p) = self.img_pending.take() {
            self.out.push(crate::image::show(p.id, p.row, p.col, p.cols, p.rows));
            if let Some((_, old)) = self.img {
                self.out.push(crate::image::delete(old));
            }
            self.img = Some((p.key, p.id));
        }
        let accent = self.accent();
        // before signing in there is nowhere to go: only the name
        let tabs = if self.api.is_some() { self.tabs() } else { vec![] };
        let names: Vec<&str> = tabs.iter().map(|t| match t {
            Tab::Home => "Inicio",
            Tab::Game => "Partida",
            Tab::History => "Historial",
            Tab::Analysis if self.puzzle().is_some() => "Reto",
            Tab::Analysis => "Análisis",
            Tab::Config => "Config",
        }).collect();
        let active = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        let note = self.note.as_ref().map(|(n, _, e)| (n.as_str(), *e));
        let (bar, spans) = ui::tab_bar(w, &names, active, accent, note);
        self.hits.tabs = spans.into_iter().zip(&tabs).map(|((a, b), t)| (a, b, *t)).collect();

        let ch = h - 2;
        let mut body = if w < 34 || h < 12 {
            let mut b: Vec<String> = (0..ch).map(|_| spaces(w)).collect();
            b[ch / 2] = center("Agranda la ventana", w);
            if ch / 2 + 1 < ch {
                b[ch / 2 + 1] = fg(soft(), &center(&format!("{w}×{h} · hace falta 34×12"), w));
            }
            b
        } else if self.api.is_none() {
            self.login_view(w, ch)
        } else {
            match self.tab {
                Tab::Home => self.home_view(w, ch),
                Tab::Game => self.game_view(w, ch),
                Tab::History => self.history_view(w, ch),
                Tab::Analysis => self.analysis_view(w, ch),
                Tab::Config => self.config_view(w, ch),
            }
        };
        body.resize(ch, spaces(w));

        // what goes over the view
        if self.help {
            ui::overlay(&mut body, &ui::modal("Teclas", &help_lines(), &[], 0, false, accent, w.saturating_sub(4)), w);
        } else if let Some(m) = &self.modal {
            ui::overlay(&mut body, &ui::modal(&m.title, &m.text, &m.buttons, m.chosen, m.danger, accent, w.saturating_sub(4)), w);
        } else if let Some(f) = &self.field {
            let field_w = if f.purpose == FieldFor::Chat { 56 } else { 36 }.min(w.saturating_sub(12));
            // the input shows its end when it is longer than the field
            let tail: String = { let n = f.text.chars().count(); f.text.chars().skip(n.saturating_sub(field_w.saturating_sub(3))).collect() };
            let mut lines = vec![];
            if f.purpose == FieldFor::Chat {
                // what was said, the newest last
                let room = ch.saturating_sub(10).clamp(3, 12);
                let said = chat_lines(&self.chat, field_w, accent);
                if said.is_empty() {
                    lines.push(fg(soft(), "todavía nadie escribió"));
                }
                lines.extend(said.iter().skip(said.len().saturating_sub(room)).cloned());
                lines.push(String::new());
            }
            lines.push(format!("{}› {}{tail}\x1b[7m \x1b[27m", fgc(accent), fgc(strong())));
            match f.purpose {
                FieldFor::Chat => lines.push(fg(soft(), &format!("{}/140 · lo lee tu rival", f.text.chars().count()))),
                FieldFor::Friend => lines.push(fg(soft(), &format!("{} · {} · {}", clock_name(CLOCKS[self.clock]), SIDES[self.side].0, if self.rated { "con puntos" } else { "amistosa" }))),
                FieldFor::Token => lines.push(fg(soft(), "lichess.org/account/oauth/token (permiso board:play)")),
            }
            lines.push(spaces(field_w));
            let title = match (&f.purpose, &self.game) {
                (FieldFor::Chat, Some(g)) => format!("Chat con {}", g.opponent().name),
                _ => f.label.to_string(),
            };
            ui::overlay(&mut body, &ui::modal(&title, &lines, &[], 0, false, accent, w.saturating_sub(4)), w);
        } else if let Some(wait) = &self.wait {
            let s = wait.since.elapsed().as_secs();
            let lines = vec![format!("{}{} {}", fgc(accent), spinner(wait.since), fg(txt(), &wait.what)), fg(soft(), &format!("  {}:{:02}", s / 60, s % 60))];
            ui::overlay(&mut body, &ui::modal("Un momento", &lines, &["Cancelar".to_string()], 0, false, accent, w.saturating_sub(4)), w);
        }

        // a board picture not drawn this time goes, and so does one waiting to be shown
        if !self.img_used {
            for id in self.img.take().map(|i| i.1).into_iter().chain(self.img_pending.take().map(|p| p.id)) {
                self.out.push(crate::image::delete(id));
            }
        }
        let keys = self.hint_list();
        let hints = ui::hints(&keys, w, accent);

        let title = match &self.game {
            Some(g) if g.my_turn() => "jaque · te toca",
            _ if self.wait.is_some() => "jaque · buscando",
            _ => "jaque",
        };
        if self.title != title {
            self.title = title.to_string();
            self.out.push(format!("\x1b]2;{title}\x07"));
        }

        let mut lines = vec![bar];
        lines.extend(body.into_iter().map(|l| fit(&l, w)));
        lines.push(hints);
        format!("\x1b[H{}", lines.join("\r\n"))
    }

    fn hint_list(&self) -> Vec<(&'static str, &'static str)> {
        const TAB_KEYS: [&str; 7] = ["1", "1", "1–2", "1–3", "1–4", "1–5", "1–6"];
        if self.help {
            return vec![("cualquier tecla", "cierra")];
        }
        if self.modal.is_some() {
            return vec![("← →", "elegir"), ("⏎", "confirmar"), ("Esc", "cancelar")];
        }
        if self.field.is_some() {
            return vec![("⏎", "listo"), ("⌥⌫", "borrar"), ("Esc", "cancelar")];
        }
        if self.api.is_none() {
            return match self.login {
                Login::Idle => vec![("⏎", "entrar con Lichess"), ("t", "pegar un token"), ("q", "salir")],
                Login::Waiting { .. } => vec![("⏎", "abrir otra vez"), ("c", "copiar el enlace"), ("Esc", "cancelar")],
            };
        }
        if self.wait.is_some() {
            return vec![("Esc", "cancelar"), ("Tab", "pestañas"), ("q", "salir")];
        }
        match self.tab {
            Tab::Home => {
                let mut k = vec![("↑↓", "mover"), ("⏎", "elegir")];
                match self.current_row() {
                    Some(Row::Rated | Row::Clock | Row::Side | Row::Ai) => k.push(("← →", "cambiar")),
                    Some(Row::Challenge(_)) => k.extend([("⏎", "aceptar"), ("x", "rechazar")]),
                    _ => k.push(("← →", "columna")),
                }
                k.extend([("r", "actualizar"), (TAB_KEYS[self.tabs().len().min(TAB_KEYS.len() - 1)], "pestañas"), ("?", "teclas"), ("q", "salir")]);
                k
            }
            Tab::Game if self.entry_active() => {
                let Some(g) = &self.game else { return vec![] };
                let history = if self.input() == "notación" { "← →" } else { "⇧← →" };
                if self.entry.starts_with(':') {
                    return vec![("⏎", "hacer"), ("Tab", "completar"), ("Esc", "borrar")];
                }
                if !self.entry.is_empty() {
                    return vec![("⏎", if g.my_turn() { "jugar" } else { "dejar premove" }), ("Tab", "completar"), ("⌥⌫", "borrar"), ("Esc", "borrar")];
                }
                if g.finished() {
                    return vec![("^y", "analizarla"), ("^n", "otra igual"), (history, "repasar"), ("^o", "en Lichess"), ("^v", "vista"), ("[ ]", "girar"), ("Esc", "inicio"), ("?", "teclas")];
                }
                let mut k = vec![("e4 Nf3 O-O", "escribe la jugada"), (":", "comandos")];
                if g.draw_offer == Some(!g.me) {
                    k.extend([("^d", "aceptar tablas"), ("^x", "rechazar")]);
                } else if g.takeback_offer == Some(!g.me) {
                    k.extend([("^t", "dejar deshacer"), ("^x", "no dejar")]);
                }
                if self.input() == "mixta" {
                    k.push(("←↑↓→ ⏎", "cursor"));
                }
                k.extend([("^e", "chat"), ("^f", "girar"), ("^v", "vista"), ("< > + -", "cámara"), (history, "repasar"), ("^d", "tablas"), ("^r", "rendirse"), ("Esc", "inicio"), ("?", "teclas")]);
                k
            }
            Tab::Game => match &self.game {
                Some(g) if g.finished() => vec![("a", "analizarla"), ("n", "otra igual"), ("⇧← →", "repasar"), ("o", "en Lichess"), ("f", "girar"), ("Esc", "inicio"), ("?", "teclas")],
                Some(g) => {
                    let mut k = vec![("←↑↓→", "cursor"), ("⏎", "elegir"), ("/", "escribir"), ("m", "chat"), ("f", "girar"), ("v", "vista"), ("< >", "cámara")];
                    if g.draw_offer == Some(!g.me) {
                        k.extend([("d", "aceptar tablas"), ("x", "rechazar")]);
                    } else if g.takeback_offer == Some(!g.me) {
                        k.extend([("t", "dejar deshacer"), ("x", "no dejar")]);
                    } else {
                        k.extend([("d", "tablas"), ("r", "rendirse")]);
                    }
                    if g.moves.len() < 2 {
                        k.push(("a", "abortar"));
                    }
                    k.extend([("⇧← →", "repasar"), ("?", "teclas")]);
                    k
                }
                None => vec![("Esc", "inicio"), ("q", "salir")],
            },
            Tab::Config => vec![("↑↓", "mover"), ("← →", "cambiar"), ("Esc", "volver"), ("?", "teclas")],
            Tab::History => vec![("↑↓", "mover"), ("⏎", "analizar"), ("o", "ver en Lichess"), ("r", "actualizar"), ("Esc", "inicio"), ("?", "teclas")],
            Tab::Analysis if self.puzzle().is_some_and(|r| !r.done) => {
                if !self.entry.is_empty() {
                    return vec![("⏎", "jugar"), ("Tab", "completar"), ("Esc", "borrar")];
                }
                let typed = self.entry_active();
                vec![
                    (if typed { "e4 Nf3" } else { "hjkl ⏎" }, "tu jugada"),
                    (if typed { "^p" } else { "p" }, "pista"),
                    (if typed { "^g" } else { "g" }, "ver solución"),
                    (if typed { "^n" } else { "n" }, "otro reto"),
                    ("← →", "repasar la partida"),
                    (if typed { "^f" } else { "f" }, "girar"),
                    ("Esc", "volver"),
                    ("?", "teclas"),
                ]
            }
            Tab::Analysis if self.puzzle().is_some() => {
                let typed = self.entry_active();
                vec![
                    (if typed { "^n" } else { "n" }, "otro reto"),
                    ("← →", "jugadas"),
                    (if typed { "e4 Nf3" } else { "hjkl ⏎" }, "probar líneas"),
                    (if typed { "^s" } else { "s" }, "motor"),
                    (if typed { "^o" } else { "o" }, "en Lichess"),
                    ("Esc", "volver"),
                    ("?", "teclas"),
                ]
            }
            Tab::Analysis if self.entry_active() => {
                if !self.entry.is_empty() {
                    return vec![("⏎", "jugar"), ("Tab", "completar"), ("Esc", "borrar")];
                }
                vec![("← →", "jugadas"), ("↑ ↓", "principio · final"), ("e4 Nf3", "jugar"), (":", "comandos"), ("^s", "motor"), ("^f", "girar"), ("^v", "vista"), ("< > + -", "cámara"), ("^o", "Lichess"), ("Esc", "volver"), ("?", "teclas")]
            }
            Tab::Analysis => vec![("← →", "jugadas"), ("hjkl ⏎", "mover pieza"), ("/", "escribir"), ("s", "motor"), ("r", "volver a la partida"), ("f", "girar"), ("v", "vista"), ("< >", "cámara"), ("o", "Lichess"), ("Esc", "volver"), ("?", "teclas")],
        }
    }

    // ── login ────────────────────────────────────────────────────────────────────────────────────────────────────

    fn login_view(&self, w: usize, h: usize) -> Vec<String> {
        let accent = self.accent();
        let mut body: Vec<String> = (0..h).map(|_| spaces(w)).collect();
        let mut lines = vec![fg(soft(), "Ajedrez en Lichess, desde la terminal."), String::new()];
        match &self.login {
            Login::Idle => {
                lines.push(format!("{} entrar con tu cuenta de Lichess", fg(accent, &bold("⏎"))));
                lines.push(fg(soft(), "  se abre el navegador, das permiso y vuelves"));
                lines.push(String::new());
                lines.push(format!("{} pegar un token personal", fg(accent, &bold("t"))));
            }
            Login::Waiting { .. } => {
                lines.push(format!("{}{} esperando al navegador…", fgc(accent), spinner_now()));
                lines.push(fg(soft(), "  da permiso a jaque en Lichess y vuelve aquí"));
                lines.push(String::new());
                lines.push(fg(soft(), "¿No se abrió? c copia el enlace"));
            }
        }
        lines.push(String::new());
        ui::overlay(&mut body, &ui::modal("♞ jaque", &lines, &[], 0, false, accent, w.saturating_sub(4)), w);
        body
    }

    // ── Inicio ───────────────────────────────────────────────────────────────────────────────────────────────────

    fn row_line(&self, row: &Row, selected: bool, focus: bool, inner: usize) -> String {
        let accent = self.accent();
        let value = |v: String| if selected { fg(accent, &format!("‹ {v} ›")) } else { fg(soft(), &format!("  {v}  ")) };
        let (left, right) = match row {
            Row::Head(t) => return fg(soft(), &format!(" {}", bold(t))),
            Row::Info(t) => return fg(soft(), &format!("   {t}")),
            Row::Seek(t, i) => (format!("{} {t}+{i}", if *t >= 25 { "Clásica " } else { "Rápida  " }), fg(soft(), if selected { "buscar rival  " } else { "" })),
            Row::Rated => ("Con puntos".into(), value((if self.rated { "sí" } else { "no" }).into())),
            Row::Clock => ("Reloj".into(), value(clock_name(CLOCKS[self.clock]))),
            Row::Side => ("Juegas con".into(), value(SIDES[self.side].0.into())),
            Row::Ai => ("Contra Stockfish".into(), value(format!("nivel {}", self.level))),
            Row::Friend => ("Retar a un amigo…".into(), String::new()),
            Row::History => ("Historial de partidas".into(), fg(soft(), if selected { "analizarlas  " } else { "" })),
            Row::Board => ("Tablero de análisis".into(), fg(soft(), if selected { "con Stockfish  " } else { "" })),
            Row::Daily => {
                let info = self.daily.as_ref().map(|v| {
                    let rating = v["puzzle"]["rating"].as_i64().unwrap_or(0);
                    let themes: Vec<String> = v["puzzle"]["themes"].as_array().map_or(vec![], |t| t.iter().filter_map(|x| x.as_str()).filter(|x| !matches!(*x, "short" | "long" | "veryLong" | "oneMove" | "middlegame" | "endgame" | "opening")).take(1).map(crate::puzzle::theme).collect());
                    format!("{rating}{}", themes.first().map_or(String::new(), |t| format!(" · {t}")))
                });
                let right = match (self.daily_result(), info) {
                    (Some(how), _) => fg(accent, &format!("{how}  ")),
                    (None, Some(i)) => fg(soft(), &format!("{i}  ")),
                    (None, None) => fg(soft(), if self.puzzle_loading { "…  " } else { "" }),
                };
                ("Reto del día".into(), right)
            }
            Row::Puzzle => ("Reto al azar".into(), fg(soft(), if selected { if self.puzzle_loading { "buscando…  " } else { "de Lichess  " } } else { "" })),
            Row::Game(i) => {
                let Some(g) = self.playing.get(*i) else { return String::new() };
                let rating = g.rating.map_or(String::new(), |r| format!(" {r}"));
                let dot = if g.white { "○" } else { "●" };
                let when = match g.seconds_left {
                    Some(s) if g.my_turn => fg(accent, &format!("te toca · {}  ", clock_text(s * 1000))),
                    _ if g.my_turn => fg(accent, "te toca  "),
                    _ => fg(soft(), &format!("{}  ", g.speed)),
                };
                (format!("{dot} {}{rating}", g.opponent), when)
            }
            Row::Challenge(i) => {
                let Some(c) = self.challenges.get(*i) else { return String::new() };
                let rating = c.rating.map_or(String::new(), |r| format!(" {r}"));
                (format!("{}{rating} · {}{}", c.from, c.clock, if c.rated { " · con puntos" } else { "" }), fg(soft(), if selected { "⏎ acepta · x rechaza  " } else { "" }))
            }
        };
        let mark = if selected && focus { fg(accent, "▌") } else { " " .to_string() };
        let text = if selected { format!("{}{}", fgc(strong()), left) } else { fg(txt(), &left) };
        let line = format!("{mark} {}", ends(&text, &right, inner.saturating_sub(2)));
        if selected { format!("{}{}", bgc(rib()), fit(&line, inner).replace(RESET, &format!("{RESET}{}", bgc(rib())))) } else { line }
    }

    // A column of Inicio as a pane: its rows, a blank line before each heading, scrolled to keep the selection seen.
    fn home_pane(&mut self, col: usize, title: &str, x: usize, y: usize, w: usize, h: usize) -> Vec<String> {
        let accent = self.accent();
        let focus = self.col == col;
        let rows = self.rows(col);
        let inner = w.saturating_sub(2);
        let mut visual: Vec<(Option<usize>, String)> = vec![];
        for (i, r) in rows.iter().enumerate() {
            if matches!(r, Row::Head(_)) && i > 0 {
                visual.push((None, String::new()));
            }
            visual.push((Some(i), self.row_line(r, self.sel[col] == i, focus, inner)));
        }
        let room = h.saturating_sub(2);
        let at = visual.iter().position(|(i, _)| *i == Some(self.sel[col])).unwrap_or(0);
        let top = if visual.len() <= room { 0 } else { at.saturating_sub(room / 2).min(visual.len() - room) };
        let shown: Vec<String> = visual.iter().skip(top).take(room).map(|(_, l)| l.clone()).collect();
        for (n, (i, _)) in visual.iter().skip(top).take(room).enumerate() {
            if let Some(i) = i {
                if rows[*i].selectable() {
                    self.hits.rows.push((y + 1 + n, x, x + w, col, *i));
                }
            }
        }
        let color = if focus { accent } else { gray() };
        pane(title, if focus { accent } else { txt() }, &shown, w, h, color)
    }

    fn home_view(&mut self, w: usize, h: usize) -> Vec<String> {
        let who = self.me.as_ref().map_or("Partidas".to_string(), |m| m.name.clone());
        if w >= 76 {
            let lw = w / 2;
            let left = self.home_pane(0, "Jugar", 0, 1, lw, h);
            let right = self.home_pane(1, &who, lw, 1, w - lw, h);
            left.into_iter().zip(right).map(|(a, b)| format!("{a}{b}")).collect()
        } else {
            let lh = (self.rows(0).len() + 4).min(h.saturating_sub(7)).max(5);
            let mut out = self.home_pane(0, "Jugar", 0, 1, w, lh);
            out.extend(self.home_pane(1, &who, 0, 1 + lh, w, h - lh));
            out
        }
    }

    // ── the game ─────────────────────────────────────────────────────────────────────────────────────────────────

    fn look(&self, style: Style, sw: usize, sh: usize) -> Look {
        Look { style, sw, sh, coords: self.cfg.on("coords"), theme: board::theme(self.cfg.get("board")), accent: self.accent() }
    }

    // What the board marks: the cursor, the piece chosen and where it goes, or the pieces that can make what is
    // being typed and where they would go.
    fn marks(&self, g: &Game) -> Marks {
        let pos = g.shown();
        let live_view = g.view.is_none() && !g.finished();
        let typed = self.entry_moves();
        let (sources, typed_targets): (Vec<_>, Vec<_>) = typed.iter().map(|(m, _)| (m.from().unwrap_or(m.to()), App::dest(m))).unzip();
        let mut sources = sources;
        sources.dedup();
        let cursor_shown = self.input() != "notación" || self.entry_focus;
        Marks {
            cursor: cursor_shown.then_some(self.cursor),
            selected: self.selected.filter(|_| live_view),
            sources,
            targets: if !typed_targets.is_empty() {
                typed_targets
            } else if self.cfg.on("targets") && live_view {
                self.targets()
            } else {
                vec![]
            },
            last: g.last_move(),
            premove: match &self.premove {
                Some(crate::app::Premove::Squares(a, b, _)) => Some((*a, *b)),
                _ => None,
            },
            check: pos.is_check().then(|| pos.board().king_of(pos.turn())).flatten(),
        }
    }

    fn game_view(&mut self, w: usize, h: usize) -> Vec<String> {
        let Some(g) = &self.game else {
            let mut body: Vec<String> = (0..h).map(|_| spaces(w)).collect();
            if let Some(line) = body.get_mut(h / 2) {
                *line = center(&format!("{} Abriendo la partida…", spinner_now()), w);
            }
            return body;
        };
        let accent = self.accent();
        let marks = self.marks(g);
        let title = game_title(g);
        let edge = if g.my_turn() && g.view.is_none() { accent } else { gray() };
        let shown = g.shown().board().clone();
        let slide = self.anim().filter(|_| g.view.is_none());
        let wb = self.white_bottom();
        let (boxed, beside, style) = self.board_area(&shown, &marks, wb, slide, &title, edge, w, h);
        let g = self.game.as_ref().expect("open");
        let bw = boxed.first().map_or(0, |r| width(&plain(r)));
        if beside {
            let pw = w - bw;
            let panel = self.panel(g, pw, h, style);
            (0..h).map(|i| format!("{}{}", boxed.get(i).cloned().unwrap_or_else(|| spaces(bw)), panel.get(i).cloned().unwrap_or_else(|| spaces(pw)))).collect()
        } else {
            let mut out: Vec<String> = boxed.into_iter().map(|r| fit(&r, w)).collect();
            let ph = h.saturating_sub(out.len());
            out.extend(self.panel(g, w, ph, style));
            out
        }
    }

    // The board in its frame, flat or 3D, as text or as an image: what it shows, what is marked, which side is at the
    // bottom, a piece sliding. Returns the frame's rows, whether the panel goes beside it, and how pieces are written.
    #[allow(clippy::too_many_arguments)]
    fn board_area(&mut self, shown: &shakmaty::Board, marks: &Marks, wb: bool, slide: Option<board::Anim>, title: &str, edge: Rgb, w: usize, h: usize) -> (Vec<String>, bool, Style) {
        // as an image, a move goes in eight steps: each one is a picture to send
        let slide = if self.images() { slide.map(|a| board::Anim { t: (a.t * 8.0).ceil() / 8.0, ..a }) } else { slide };
        let wanted = match self.cfg.get("pieces") {
            "símbolos" => Style::Symbol,
            "letras" => Style::Letter,
            _ => Style::Pixel,
        };
        let accent = self.accent();
        // the moves beside the board take what is left, between these widths
        const PANEL_MIN: usize = 34;
        const PANEL_MAX: usize = 46;
        if self.three_d() {
            // as wide as it can be beside the moves; under them on a narrow screen
            let beside = w >= PANEL_MIN + 44;
            let panel_w = (w / 3).clamp(PANEL_MIN, PANEL_MAX);
            let (vw, vh) = if beside { (w - panel_w, h) } else { (w, h.saturating_sub(10).max(8)) };
            let (iw, ih) = (vw.saturating_sub(2), vh.saturating_sub(2));
            let n = self.notation();
            let letter = move |r: shakmaty::Role| game::letter(r, n);
            let theme = board::theme(self.cfg.get("board"));
            let scene = Scene { board: shown, marks, theme: &theme, accent, look: if wanted == Style::Pixel { view3d::Look3::Color } else { view3d::Look3::Ascii }, slide, letter: &letter, label: soft() };
            let rows = if let (true, Some((cw, ch))) = (self.images(), self.cell_px) {
                // drawn small (about 320 pixels across) and scaled up in blocks: pixel art, and quick to move
                let full = ((iw as f64 * cw) as usize, (ih as f64 * ch) as usize);
                let scale = (full.0 / 320).max(2);
                let (pw, ph) = ((full.0 / scale).max(8), (full.1 / scale).max(8));
                let proj = Proj::new(self.cam, pw, ph);
                let mut rows: Vec<Vec<String>> = (0..ih).map(|_| vec![" ".to_string(); iw]).collect();
                for (x, y, c) in view3d::labels(&proj, pw, ph, iw, ih) {
                    rows[y][x] = fg(soft(), &c.to_string());
                }
                let key = image_key(&("3d", shown.to_string(), format!("{marks:?}"), self.cfg.get("board"), accent, (self.cam.yaw * 10.0).round() as i64, (self.cam.pitch * 10.0).round() as i64, slide.map(|a| a.key()), pw, ph, iw, ih));
                let mut images = (self.img, self.img_seq, self.img_pending.take());
                show_image(&mut images, &mut self.out, &mut self.img_used, key, || view3d::draw_image(&scene, &proj, pw, ph).upscale(scale, full.0, full.1), 3, 2 + self.board_x0, iw, ih);
                (self.img, self.img_seq, self.img_pending) = images;
                self.hits.board3d = Some((1 + self.board_x0, 2, proj, pw as f64 / iw as f64, ph as f64 / ih as f64));
                rows.into_iter().map(|r| r.concat()).collect()
            } else {
                let proj = Proj::new(self.cam, iw, ih * 2);
                self.hits.board3d = Some((1 + self.board_x0, 2, proj, 1.0, 2.0));
                view3d::draw(&scene, &proj, iw, ih)
            };
            (frame(&format!("{title} · 3D"), txt(), &rows, vw, edge), beside, if wanted == Style::Pixel { Style::Symbol } else { wanted })
        } else {
            let cap = self.cfg.index("size");
            let coords = self.cfg.on("coords");
            // beside the board when there is room for the moves; else under it
            let image = self.images().then_some(self.cell_px).flatten();
            let pick = |w: usize, h: usize| match image {
                Some(cell) => {
                    let (sw, sh) = board::choose_image(w, h, cap, coords, cell);
                    (wanted, sw, sh)
                }
                None => board::choose(w, h, wanted, cap, coords),
            };
            let side = pick(w.saturating_sub(PANEL_MIN + 2), h.saturating_sub(2));
            let stacked = pick(w.saturating_sub(2), h.saturating_sub(2 + 9));
            let beside = w >= PANEL_MIN + 2 + 18 && side.1 >= stacked.1;
            let (style, sw, sh) = if beside { side } else { stacked };
            let look = self.look(style, sw, sh);
            let rows = if image.is_some() { board::blank(wb, &look) } else { board::draw(shown, wb, marks, &look) };
            let (bw, bh) = (look.width(), rows.len());
            // the frame takes the room the moves leave, the board in its middle
            let (frame_w, frame_h) = if beside { (w - (w - (bw + 2)).clamp(PANEL_MIN, PANEL_MAX), h) } else { (w, bh + 2) };
            let (lpad, tpad) = ((frame_w.saturating_sub(2 + bw)) / 2, (frame_h.saturating_sub(2 + bh)) / 2);
            let inner: Vec<String> = (0..frame_h.saturating_sub(2))
                .map(|i| match i.checked_sub(tpad).and_then(|j| rows.get(j)) {
                    Some(r) => format!("{}{r}{}", spaces(lpad), spaces(frame_w.saturating_sub(2 + lpad + bw))),
                    None => spaces(frame_w.saturating_sub(2)),
                })
                .collect();
            self.hits.board = Some((1 + self.board_x0 + lpad, 2 + tpad, sw, sh, coords, wb));
            if let Some((cw, ch)) = image {
                let (bw_px, bh_px) = ((8.0 * sw as f64 * cw) as usize, (8.0 * sh as f64 * ch) as usize);
                let theme = board::theme(self.cfg.get("board"));
                let key = image_key(&("flat", shown.to_string(), format!("{marks:?}"), wb, self.cfg.get("board"), accent, sw, sh, slide.map(|a| a.key()), (lpad, tpad, bw_px, bh_px)));
                let col = 2 + self.board_x0 + lpad + if coords { 2 } else { 0 };
                let mut images = (self.img, self.img_seq, self.img_pending.take());
                show_image(&mut images, &mut self.out, &mut self.img_used, key, || crate::image::board(shown, wb, marks, &theme, accent, bw_px, bh_px, slide), 3 + tpad, col, 8 * sw, 8 * sh);
                (self.img, self.img_seq, self.img_pending) = images;
            }
            (frame(&title, txt(), &inner, frame_w, edge), beside, style)
        }
    }

    // Beside the board: the player on top and their clock, the moves, what is going on, the move you are typing,
    // you and your clock. Clocks in big digits when there is room.
    fn panel(&self, g: &Game, w: usize, h: usize, style: Style) -> Vec<String> {
        let accent = self.accent();
        let n = self.notation();
        let inner = w.saturating_sub(2);
        let white_near = if self.three_d() { self.cam.yaw.to_radians().cos() >= 0.0 } else { self.white_bottom() };
        let top = if white_near { Color::Black } else { Color::White };
        let ([by_white, by_black], score) = g.material();
        let big = self.cfg.get("clocks") == "grandes" && h >= 30 && inner >= 26 && g.clock.is_some();
        let player = |c: Color| -> Vec<String> {
            let p = g.player(c);
            let dot = if c == Color::White { "○" } else { "●" };
            let name = format!(" {dot} {}", p.label());
            let name = if c == g.me { fg(strong(), &bold(&name)) } else { fg(txt(), &name) };
            let taken = if c == Color::White { &by_white } else { &by_black };
            let mut caps: String = taken.iter().map(|r| if n == Notation::Spanish && style == Style::Letter { game::letter(*r, n) } else { board::glyph(*r, style) }).collect();
            let ahead = if c == Color::White { score } else { -score };
            if ahead > 0 {
                caps += &format!(" +{ahead}");
            }
            let running = g.clock_running(c);
            let ms = g.clock_ms(c);
            let low = ms.is_some_and(|ms| ms < 20_000);
            let color = if low { RED } else if running { accent } else { soft() };
            if big {
                let mut rows = vec![ends(&name, &fg(soft(), &format!("{caps} ")), inner)];
                let digits = big_digits(&clock_text(ms.unwrap_or(0)));
                let mark = if running { fg(color, "▌") } else { " ".into() };
                rows.extend(digits.iter().map(|d| format!("{mark} {}", fg(color, d))));
                return rows;
            }
            let clock = match ms {
                Some(ms) => {
                    let t = format!(" {} ", clock_text(ms));
                    if running {
                        format!("{}{}\x1b[1m{t}{RESET}", bgc(color), fgc(ui::on_accent()))
                    } else {
                        fg(if low { RED } else { txt() }, &t)
                    }
                }
                None => String::new(),
            };
            vec![ends(&name, &format!("{clock} "), inner), fg(soft(), &format!("   {caps}"))]
        };
        let mut out = player(top);
        out.push(fg(gray(), &"─".repeat(inner)));

        // what is going on
        let mut status: Vec<String> = vec![];
        let (draw_key, no_key, takeback_key, claim_key) = if self.input() == "cursor" { ("d", "x", "t", "c") } else { ("^d", "^x", "^t", "^g") };
        if let Some((head, why, won)) = g.result() {
            let color = match won {
                Some(true) => accent,
                Some(false) => RED,
                None => txt(),
            };
            status.push(format!(" {}", fg(color, &bold(&head))));
            status.push(fg(soft(), &format!(" {why}")));
        } else {
            if g.view.is_some() {
                status.push(fg(soft(), &format!(" viendo la jugada {} · Esc vuelve", g.shown_ply())));
            } else if g.my_turn() {
                status.push(fg(accent, &bold(if g.live().is_check() { " Te toca · ¡jaque!" } else { " Te toca" })));
            } else if g.pending.is_some() {
                status.push(fg(soft(), " enviando…"));
            } else {
                status.push(fg(soft(), &format!(" Piensa {}", g.opponent().name)));
            }
            if g.draw_offer == Some(!g.me) {
                status.push(fg(accent, &format!(" ½ ofrece tablas · {draw_key} acepta, {no_key} no")));
            } else if g.draw_offer == Some(g.me) {
                status.push(fg(soft(), " ofreciste tablas"));
            }
            if g.takeback_offer == Some(!g.me) {
                status.push(fg(accent, &format!(" pide deshacer · {takeback_key} sí, {no_key} no")));
            }
            if let Some((secs, at)) = g.gone {
                let left = secs.map(|s| s - at.elapsed().as_secs() as i64);
                status.push(fg(RED, &match left {
                    Some(l) if l > 0 => format!(" {} se fue · reclamas en {l} s", g.opponent().name),
                    Some(_) => format!(" {} se fue · {claim_key} reclama la victoria", g.opponent().name),
                    None => format!(" {} se fue", g.opponent().name),
                }));
            }
        }

        // the move being typed: what it would be, and what it could still become
        let mut typing: Vec<String> = vec![];
        if self.entry_active() && !g.finished() {
            let ghost = self.entry_ghost();
            let label = if self.entry.starts_with(':') { "comando" } else if g.my_turn() { "tu jugada" } else { "premove" };
            typing.push(fg(gray(), &format!("─ {label} {}", "─".repeat(inner.saturating_sub(label.len() + 3)))));
            let shown = cut(&self.entry, inner.saturating_sub(6));
            let ghost = cut(&ghost, inner.saturating_sub(6 + width(&shown)));
            typing.push(format!(" {}› {}{shown}\x1b[7m \x1b[27m{}{ghost}{RESET}", fgc(accent), fgc(strong()), fgc(soft())));
            let hint = if self.entry.starts_with(':') {
                self.entry_commands().iter().map(|(c, what)| if self.entry_commands().len() == 1 { format!(":{c} — {what}") } else { format!(":{c}") }).collect::<Vec<_>>().join("  ")
            } else if self.entry.is_empty() {
                match self.premove_text() {
                    Some(p) => format!("premove: {p} · Esc o clic derecho la borran"),
                    None if g.my_turn() => match n {
                        Notation::Spanish => "e4 · Cf3 · O-O · exd5 · e8=D · e2e4".into(),
                        _ => "e4 · Nf3 · O-O · exd5 · e8=Q · e2e4".into(),
                    },
                    None => "premove: escríbela, o elige pieza y destino".into(),
                }
            } else {
                let moves = self.entry_moves();
                if moves.is_empty() && g.my_turn() { "ninguna jugada empieza así".into() } else { moves.iter().take(10).map(|(_, s)| game::show(s, n)).collect::<Vec<_>>().join(" ") }
            };
            typing.push(fg(soft(), &format!("   {}", cut(&hint, inner.saturating_sub(4)))));
        } else if self.input() == "cursor" && !g.finished() {
            // the same three rows as when typing, so nothing moves when / opens it
            typing.extend([fg(gray(), &format!("─ jugada {}", "─".repeat(inner.saturating_sub(9)))), fg(soft(), "   / escribe la jugada"), String::new()]);
        }
        // what is going on always takes three rows: offers and notes come and go without moving the moves
        status.truncate(3);
        status.resize(3, String::new());

        // the last lines of the chat, when the moves keep room for at least five of theirs
        let bottom = player(!top);
        let free = h.saturating_sub(2 + out.len() + 2 + status.len() + typing.len() + bottom.len());
        // the chat keeps the same rows from the start, empty or not, whenever there is room for it
        let mut talk: Vec<String> = vec![];
        if g.opponent().ai.is_none() && free >= 12 {
            const ROWS: usize = 4;
            let said = chat_lines(&self.chat, inner.saturating_sub(1), accent);
            let key = if self.input() == "cursor" { "m" } else { "^e" };
            let label = format!("─ chat · {key} escribir ");
            talk.push(fg(gray(), &format!("{label}{}", "─".repeat(inner.saturating_sub(width(&label))))));
            let mut lines: Vec<String> = said.iter().skip(said.len().saturating_sub(ROWS)).map(|l| format!(" {l}")).collect();
            if lines.is_empty() {
                lines.push(fg(soft(), "   nadie escribió todavía"));
            }
            lines.resize(ROWS, String::new());
            talk.extend(lines);
        }
        status.extend(talk);
        let room = h.saturating_sub(2 + out.len() + 2 + status.len() + typing.len() + bottom.len());
        out.extend(moves_list(g, inner, room, accent, n));
        out.push(fg(gray(), &"─".repeat(inner)));
        out.extend(status);
        while out.len() + typing.len() + bottom.len() < h.saturating_sub(2) {
            out.push(String::new());
        }
        out.extend(typing);
        out.extend(bottom);
        // when it does not all fit, the moves give way first, then what is going on; you and your clock stay
        let room = h.saturating_sub(2);
        if out.len() > room {
            let keep = out.split_off(out.len() - room.min(out.len()));
            out = keep;
        }
        let title = if g.finished() { "Terminada" } else { "Jugadas" };
        pane(title, txt(), &out, w, h, gray())
    }

    // ── Historial ────────────────────────────────────────────────────────────────────────────────────────────────

    fn history_view(&mut self, w: usize, h: usize) -> Vec<String> {
        let accent = self.accent();
        let inner = w.saturating_sub(2);
        let room = h.saturating_sub(2);
        let mut lines: Vec<String> = vec![];
        if self.history.is_empty() {
            lines.push(String::new());
            lines.push(if self.hist_loading { format!("  {} trayendo tus partidas…", spinner_now()) } else { fg(soft(), "  Todavía no hay partidas") });
        }
        let top = if self.history.len() <= room { 0 } else { self.hist_sel.saturating_sub(room / 2).min(self.history.len() - room) };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        for (i, g) in self.history.iter().enumerate().skip(top).take(room) {
            let selected = i == self.hist_sel;
            let (opp, rating) = if g.mine_white { (&g.black, g.black_rating) } else { (&g.white, g.white_rating) };
            let (word, color) = match (g.won(), g.status.as_str()) {
                (_, "aborted" | "noStart") => ("anulada", soft()),
                (_, "started" | "created") => ("en juego", accent),
                (Some(true), _) => ("ganaste", accent),
                (Some(false), _) => ("perdiste", RED),
                (None, _) => ("tablas", txt()),
            };
            let diff = g.diff.map_or(String::new(), |d| format!("{d:+}"));
            let dot = if g.mine_white { "○" } else { "●" };
            let rating = rating.map_or(String::new(), |r| format!(" {r}"));
            let left = format!("{} {} {}{} {}", fg(color, "▌"), fg(soft(), dot), fg(if selected { strong() } else { txt() }, &cell(&format!("{opp}{rating}"), 26)), fg(color, &cell(word, 9)), fg(if g.diff.unwrap_or(0) >= 0 { accent } else { RED }, &cell(&diff, 4)));
            let when = ago(now - g.created, g.created);
            let right = format!("{}  {}  {} ", fg(soft(), &format!("{} {}{}", g.speed, g.clock, if g.rated { "" } else { " amistosa" })), fg(soft(), &format!("{:>3} jug.", g.moves.len().div_ceil(2))), fg(soft(), &cell(&when, 11)));
            let middle_room = inner.saturating_sub(width(&plain(&left)) + width(&plain(&right)) + 2);
            let opening = if middle_room > 8 { fg(soft(), &format!("  {}", cut(&g.opening, middle_room))) } else { String::new() };
            let line = ends(&format!("{left}{opening}"), &right, inner);
            self.hits.rows.push((lines.len() + 2, 0, w, 0, i));
            lines.push(if selected { format!("{}{}", bgc(rib()), fit(&line, inner).replace(RESET, &format!("{RESET}{}", bgc(rib())))) } else { line });
        }
        if self.hist_loading && !self.history.is_empty() && lines.len() < room {
            lines.push(fg(soft(), &format!("  {} trayendo más…", spinner_now())));
        }
        let who = self.me.as_ref().map_or(String::new(), |m| format!(" · {}", m.name));
        pane(&format!("Historial{who}"), accent, &lines, w, h, accent)
    }

    // ── Análisis ─────────────────────────────────────────────────────────────────────────────────────────────────

    fn analysis_view(&mut self, w: usize, h: usize) -> Vec<String> {
        let Some(a) = &self.analysis else { return vec![] };
        let accent = self.accent();
        let pos = a.current().clone();
        let typed = self.entry_moves();
        let (sources, typed_targets): (Vec<_>, Vec<_>) = typed.iter().map(|(m, _)| (m.from().unwrap_or(m.to()), App::dest(m))).unzip();
        let marks = Marks {
            cursor: (self.input() != "notación" || self.entry_focus).then_some(self.cursor),
            selected: self.selected,
            sources,
            targets: if !typed_targets.is_empty() { typed_targets } else { self.analysis_targets() },
            last: a.last_move(),
            // the engine's best move, in the premove's blue; on a puzzle, the hint once it shows the move
            premove: match &a.puzzle {
                Some(r) if !r.done => (r.hint >= 2).then(|| r.hint_squares(&pos)).flatten(),
                _ => a.lines.first().filter(|_| a.engine_on).and_then(|l| l.first),
            },
            check: pos.is_check().then(|| pos.board().king_of(pos.turn())).flatten(),
        };
        let share = a.lines.first().filter(|_| a.engine_on).map_or(0.5, |l| l.score.white_share());
        let wb = a.white_bottom;
        let title = if a.puzzle.is_some() { a.title.clone() } else { format!("Análisis · {}", a.title) };
        let shown = pos.board().clone();
        let slide = self.anim();
        // the evaluation bar, left of the board
        self.board_x0 = 3;
        let (boxed, beside, style) = self.board_area(&shown, &marks, wb, slide, &title, accent, w.saturating_sub(3), h);
        self.board_x0 = 0;
        let rows_n = boxed.len();
        let white_near = if self.three_d() { self.cam.yaw.to_radians().cos() >= 0.0 } else { wb };
        let halves = rows_n.saturating_sub(2) * 2;
        let white_halves = (share * halves as f64).round() as usize;
        let bar = |row: usize| -> String {
            if row == 0 || row + 1 >= rows_n {
                return spaces(3);
            }
            // half rows counted from white's end
            let at = |half: usize| {
                let from_white = if white_near { halves - 1 - half } else { half };
                if from_white < white_halves { [236, 236, 230] } else { [44, 44, 48] }
            };
            let (top, bottom) = (at((row - 1) * 2), at((row - 1) * 2 + 1));
            format!("{}{}▀▀{RESET} ", fgc(top), bgc(bottom))
        };
        let a = self.analysis.as_ref().expect("open");
        let bw = boxed.first().map_or(0, |r| width(&plain(r))) + 3;
        let boxed: Vec<String> = boxed.iter().enumerate().map(|(i, r)| format!("{}{r}", bar(i))).collect();
        if beside {
            let pw = w.saturating_sub(bw);
            let panel = self.analysis_panel(a, pw, h, style);
            (0..h).map(|i| format!("{}{}", boxed.get(i).cloned().unwrap_or_else(|| spaces(bw)), panel.get(i).cloned().unwrap_or_else(|| spaces(pw)))).collect()
        } else {
            let mut out: Vec<String> = boxed.into_iter().map(|r| fit(&r, w)).collect();
            let ph = h.saturating_sub(out.len());
            out.extend(self.analysis_panel(a, w, ph, style));
            out
        }
    }

    fn analysis_panel(&self, a: &crate::analysis::Analysis, w: usize, h: usize, _style: Style) -> Vec<String> {
        let accent = self.accent();
        let n = self.notation();
        let inner = w.saturating_sub(2);
        let mut out = vec![fg(strong(), &bold(&format!(" {}", cut(&a.title, inner.saturating_sub(1))))), fg(soft(), &format!(" {}", cut(&a.sub, inner.saturating_sub(1))))];
        out.push(String::new());
        // the evaluation, big when there is room
        let score = a.lines.first().map(|l| l.score.clone());
        let text = score.as_ref().map_or("…".to_string(), |s| s.text());
        let tone = match &score {
            Some(s) if s.white_share() > 0.55 => strong(),
            Some(s) if s.white_share() < 0.45 => soft(),
            _ => txt(),
        };
        // the evaluation keeps its height whether it is there yet, thinking or off
        let big = h >= 26 && inner >= 24;
        if let Some(r) = &a.puzzle {
            out.extend(self.puzzle_block(r, a, inner));
        }
        let mut eval: Vec<String> = if a.puzzle.as_ref().is_some_and(|r| !r.done) {
            vec![fg(soft(), " motor apagado hasta resolverlo")]
        } else if !a.engine_on {
            vec![fg(soft(), " motor apagado · ^s lo enciende")]
        } else if big && score.is_some() && a.puzzle.is_none() {
            let mut rows: Vec<String> = big_digits(&text).iter().map(|d| format!("  {}", fg(tone, d))).collect();
            rows.push(fg(soft(), &format!("  {} · profundidad {}", cut(&a.source, inner.saturating_sub(20)), a.depth)));
            rows
        } else if score.is_some() {
            vec![format!(" {}  {}", fg(tone, &bold(&text)), fg(soft(), &cut(&format!("{} · prof. {}", a.source, a.depth), inner.saturating_sub(10))))]
        } else {
            vec![fg(soft(), &format!(" {} pensando… {}", spinner_now(), cut(&a.source, inner.saturating_sub(14))))]
        };
        eval.resize(if big && a.puzzle.is_none() { 4 } else { 1 }, String::new());
        out.extend(eval);
        // the engine's lines: always three rows (one on a puzzle)
        for i in 0..if a.puzzle.is_some() { 1 } else { 3 } {
            out.push(match a.lines.get(i).filter(|_| a.engine_on) {
                Some(l) => {
                    let moves: Vec<String> = l.sans.iter().map(|s| game::show(s, n)).collect();
                    format!(" {} {}", fg(accent, &cell(&l.score.text(), 6)), fg(txt(), &cut(&moves.join(" "), inner.saturating_sub(9))))
                }
                None => String::new(),
            });
        }
        out.push(fg(gray(), &"─".repeat(inner)));
        let mut tail: Vec<String> = vec![];
        // a row kept for "your line", there or not
        let key = if self.input() == "cursor" { "r" } else { ":volver" };
        tail.push(if a.exploring() && a.puzzle.is_none() { fg(accent, &format!(" tu línea · {key} vuelve a la partida")) } else { String::new() });
        if !self.entry_active() {
            tail.extend([fg(gray(), &format!("─ jugada {}", "─".repeat(inner.saturating_sub(9)))), fg(soft(), "   / escribe una jugada"), String::new()]);
        }
        if self.entry_active() {
            let ghost = self.entry_ghost();
            tail.push(fg(gray(), &format!("─ jugada {}", "─".repeat(inner.saturating_sub(10)))));
            tail.push(format!(" {}› {}{}\x1b[7m \x1b[27m{}{}{RESET}", fgc(accent), fgc(strong()), cut(&self.entry, inner.saturating_sub(8)), fgc(soft()), ghost));
            let moves = self.entry_moves();
            let empty = match &a.puzzle {
                Some(r) if !r.done => "tu jugada · :pista · :solución · :otro",
                Some(_) => "prueba líneas · :otro reto · :hoy",
                None => "escribe una jugada para cualquier lado, o :fen …",
            };
            let hint = if self.entry.is_empty() { empty.to_string() } else { moves.iter().take(10).map(|(_, s)| game::show(s, n)).collect::<Vec<_>>().join(" ") };
            tail.push(fg(soft(), &format!("   {}", cut(&hint, inner.saturating_sub(4)))));
        }
        let room = h.saturating_sub(2 + out.len() + tail.len());
        let sans: Vec<String> = a.sans.iter().map(|s| game::show(s, n)).collect();
        out.extend(move_rows(&sans, a.start_turn() == Color::Black, a.first_number(), a.ply, inner, room, accent));
        while out.len() + tail.len() < h.saturating_sub(2) {
            out.push(String::new());
        }
        out.extend(tail);
        let title = match &a.puzzle {
            Some(r) if !r.done => {
                let (all, done) = r.progress();
                format!("Jugada {} de {}", (done + 1).min(all), all)
            }
            _ => format!("Jugada {} de {}", a.ply, a.moves.len()),
        };
        pane(&title, txt(), &out, w, h, gray())
    }

    // What a puzzle says, always seven rows: how it is going, your moves so far, how hard, its themes, its game.
    fn puzzle_block(&self, r: &crate::puzzle::Run, a: &crate::analysis::Analysis, inner: usize) -> Vec<String> {
        let accent = self.accent();
        let side = if r.color == shakmaty::Color::White { "blancas" } else { "negras" };
        let status = if r.done {
            match r.result() {
                "resuelto" => fg(accent, &bold(" Resuelto")),
                "visto" => fg(txt(), &bold(" Esta era la solución")),
                _ => fg(accent, &bold(" Resuelto con ayuda")),
            }
        } else if r.next.is_some_and(|(_, n)| n == crate::puzzle::Next::Undo) {
            fg(ui::RED, &bold(" No es esa · prueba otra"))
        } else if r.next.is_some() || a.current().turn() != r.color {
            fg(soft(), &format!(" {} responde…", spinner_now()))
        } else if r.step == 0 {
            fg(strong(), &bold(&format!(" Juegas con {side}: la mejor jugada")))
        } else {
            fg(strong(), &bold(" Bien · ¿y ahora?"))
        };
        let (all, done) = r.progress();
        let dots: String = (0..all).map(|i| if i < done { "●" } else { "○" }).collect::<Vec<_>>().join(" ");
        let mut extra = vec![];
        if r.mistakes > 0 {
            extra.push(format!("{} {}", r.mistakes, if r.mistakes == 1 { "error" } else { "errores" }));
        }
        if r.hints > 0 {
            extra.push(format!("{} {}", r.hints, if r.hints == 1 { "pista" } else { "pistas" }));
        }
        let extra = if extra.is_empty() { String::new() } else { format!("  {}", extra.join(" · ")) };
        let plays = r.p.plays.to_string().as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap_or("")).collect::<Vec<_>>().join(".");
        let themes: Vec<String> = r.p.themes.iter().map(|t| crate::puzzle::theme(t)).collect();
        let mut theme_rows = wrap(&themes.join(" · "), inner.saturating_sub(2));
        theme_rows.truncate(2);
        theme_rows.resize(2, String::new());
        let mut rows = vec![
            status,
            format!(" {}{}", fg(accent, &dots), fg(soft(), &extra)),
            fg(txt(), &format!(" Dificultad {} · {} intentos", r.p.rating, plays)),
        ];
        rows.extend(theme_rows.iter().map(|t| fg(soft(), &format!(" {t}"))));
        rows.push(fg(soft(), &format!(" {}", cut(&format!("{} · {}", r.p.players, r.p.speed), inner.saturating_sub(1)))));
        rows.push(String::new());
        rows
    }

    // ── Config ───────────────────────────────────────────────────────────────────────────────────────────────────

    fn config_view(&mut self, w: usize, h: usize) -> Vec<String> {
        let accent = self.accent();
        let inner = w.saturating_sub(2);
        let mut lines: Vec<String> = vec![];
        let mut group = "";
        let mut at = 0;
        for (i, s) in SETTINGS.iter().enumerate() {
            if s.group != group {
                if !group.is_empty() {
                    lines.push(String::new());
                }
                group = s.group;
                lines.push(fg(soft(), &format!(" {}", bold(group))));
            }
            let selected = i == self.cfg_row;
            if selected {
                at = lines.len();
            }
            self.hits.settings.push((lines.len() + 2, i));
            let value = if s.choices.is_empty() {
                if selected { format!("{}{} {} {RESET}", bgc(RED), fgc(ui::on_accent()), s.label) } else { fg(RED, &format!(" {} ", s.label)) }
            } else if selected {
                fg(accent, &format!("‹ {} ›", self.cfg.get(s.key)))
            } else {
                fg(txt(), &format!("  {}  ", self.cfg.get(s.key)))
            };
            let label = if s.choices.is_empty() { String::new() } else { s.label.to_string() };
            let mark = if selected { fg(accent, "▌") } else { " ".into() };
            let label = if selected { fg(strong(), &label) } else { fg(txt(), &label) };
            lines.push(format!("{mark} {}{value}", fit(&label, 20)));
        }
        let hint = SETTINGS[self.cfg_row].hint;
        let room = h.saturating_sub(5);
        let top = if lines.len() <= room { 0 } else { at.saturating_sub(room / 2).min(lines.len() - room) };
        for s in &mut self.hits.settings {
            s.0 = s.0.wrapping_sub(top);
        }
        let mut shown: Vec<String> = lines.into_iter().skip(top).take(room).collect();
        while shown.len() < room {
            shown.push(String::new());
        }
        let mut hint_lines = wrap(hint, inner.saturating_sub(2)).into_iter();
        shown.push(fg(soft(), &format!(" {}", hint_lines.next().unwrap_or_default())));
        shown.push(fg(soft(), &format!(" {}", hint_lines.next().unwrap_or_default())));
        let who = self.me.as_ref().map_or(String::new(), |m| format!(" · {}", m.name));
        pane(&format!("Config{who}"), accent, &shown, w, h, accent)
    }
}

// The chat as lines `w` wide: who in colour (you in the accent, Lichess dimmed), then what was said, wrapped.
fn chat_lines(chat: &[crate::app::ChatLine], w: usize, accent: Rgb) -> Vec<String> {
    let mut out = vec![];
    for l in chat {
        let who = if l.system { String::new() } else { format!("{}: ", l.user) };
        let body = wrap(&l.text, w.saturating_sub(width(&who)).max(8));
        for (i, part) in body.iter().enumerate() {
            let lead = if i == 0 { who.clone() } else { spaces(width(&who)) };
            out.push(if l.system {
                fg(soft(), &cut(part, w))
            } else {
                format!("{}{}", fg(if l.mine { accent } else { strong() }, &lead), fg(txt(), &cut(part, w.saturating_sub(width(&lead)))))
            });
        }
    }
    out
}

// When a game was: minutes, hours or days ago, or its date.
fn ago(ms: i64, at: i64) -> String {
    let min = ms / 60_000;
    match min {
        i64::MIN..=0 => "ahora".into(),
        1..=59 => format!("hace {min} min"),
        60..=1439 => format!("hace {} h", min / 60),
        1440..=10079 => format!("hace {} días", min / 1440),
        _ => {
            // the civil date from days since 1970 (Howard Hinnant's algorithm)
            let z = at / 86_400_000 + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let y = yoe + era * 400 + i64::from(m <= 2);
            format!("{d:02}/{m:02}/{:02}", y % 100)
        }
    }
}

fn image_key(what: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    what.hash(&mut h);
    h.finish()
}

// Sends a new picture of the board when what it shows changed; it is shown on the next frame (see render).
#[allow(clippy::too_many_arguments)]
fn show_image(state: &mut (Option<(u64, u32)>, u32, Option<crate::image::Pending>), out: &mut Vec<String>, used: &mut bool, key: u64, draw: impl FnOnce() -> crate::image::Img, row: usize, col: usize, cols: usize, rows: usize) {
    *used = true;
    let (shown, seq, pending) = state;
    if pending.map(|p| p.key).or(shown.map(|s| s.0)) == Some(key) {
        return;
    }
    let png = draw().png();
    *seq = seq.wrapping_add(1);
    let id = 1 + *seq % 1000;
    out.push(crate::image::transmit(&png, id));
    if let Some(old) = pending.take() {
        out.push(crate::image::delete(old.id)); // overtaken before it was shown
    }
    *pending = Some(crate::image::Pending { key, id, row, col, cols, rows });
}

fn spinner_now() -> char {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    SPINNER[(ms / 90) as usize % SPINNER.len()]
}

fn game_title(g: &Game) -> String {
    let clock = g.clock.map_or("sin reloj".to_string(), |(i, inc)| {
        let m = i / 60_000;
        if m == 0 { format!("{}s+{}", i / 1000, inc / 1000) } else { format!("{m}+{}", inc / 1000) }
    });
    let ai = g.opponent().ai.is_some();
    let kind = if ai { "Stockfish".to_string() } else { crate::lichess::speed_name(&g.speed) };
    format!("{kind} {clock}{}", if ai { "" } else if g.rated { " · con puntos" } else { " · amistosa" })
}

// The moves in pairs ("12. Nf3  Nc6"), the window that holds the one on the board.
fn moves_list(g: &Game, w: usize, room: usize, accent: Rgb, n: Notation) -> Vec<String> {
    let mut sans: Vec<String> = g.sans.iter().map(|s| game::show(s, n)).collect();
    if let Some(p) = &g.pending {
        sans.push(game::show(&p.san, n));
    }
    move_rows(&sans, g.positions[0].turn() == Color::Black, g.positions[0].fullmoves().get() as usize, g.shown_ply(), w, room, accent)
}
// Moves in pairs from any start (black first, a move number), the one at `ply` lit.
fn move_rows(sans: &[String], black_first: bool, first_number: usize, ply: usize, w: usize, room: usize, accent: Rgb) -> Vec<String> {
    let mut cells: Vec<Option<String>> = sans.iter().cloned().map(Some).collect();
    if black_first {
        cells.insert(0, None);
    }
    let shown = ply + usize::from(black_first);
    let pairs: Vec<String> = cells
        .chunks(2)
        .enumerate()
        .map(|(n, pair)| {
            let cell = |k: usize| -> String {
                let index = n * 2 + k;
                let san = pair.get(k).cloned().flatten().unwrap_or_else(|| if k == 0 && pair.len() > 1 { "…".into() } else { String::new() });
                let text = format!(" {san:<8}");
                if index + 1 == shown { format!("{}{}{text}{RESET}", bgc(rib()), fgc(accent)) } else { fg(txt(), &text) }
            };
            format!("{} {}{}", fg(soft(), &format!("{:>4}.", first_number + n)), cell(0), cell(1))
        })
        .collect();
    if room == 0 {
        return vec![];
    }
    let current = shown.saturating_sub(1) / 2;
    let top = if pairs.len() <= room { 0 } else { (current + 1).saturating_sub(room).min(pairs.len() - room) };
    let mut out: Vec<String> = pairs.into_iter().skip(top).take(room).map(|p| fit(&p, w)).collect();
    if out.is_empty() {
        out.push(fg(soft(), "  todavía no hay jugadas"));
    }
    out
}

// A clock in digits three rows tall, drawn with half blocks.
fn big_digits(text: &str) -> [String; 3] {
    let mut rows = [String::new(), String::new(), String::new()];
    for c in text.chars() {
        let glyph: [&str; 3] = match c {
            '0' => ["█▀█", "█ █", "▀▀▀"],
            '1' => ["▀█ ", " █ ", "▀▀▀"],
            '2' => ["▀▀█", "█▀▀", "▀▀▀"],
            '3' => ["▀▀█", " ▀█", "▀▀▀"],
            '4' => ["█ █", "▀▀█", "  ▀"],
            '5' => ["█▀▀", "▀▀█", "▀▀▀"],
            '6' => ["█▀▀", "█▀█", "▀▀▀"],
            '7' => ["▀▀█", "  █", "  ▀"],
            '8' => ["█▀█", "█▀█", "▀▀▀"],
            '9' => ["█▀█", "▀▀█", "▀▀▀"],
            ':' => ["▄", "▄", " "],
            '.' => [" ", " ", "▀"],
            '+' => ["   ", "▄█▄", " ▀ "],
            '-' => ["   ", "▀▀▀", "   "],
            '#' => ["█ █", "███", "█ █"],
            _ => [" ", " ", " "],
        };
        for (row, g) in rows.iter_mut().zip(glyph) {
            row.push_str(g);
            row.push(' ');
        }
    }
    rows
}

fn wrap(text: &str, w: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let last = lines.last_mut().expect("one line");
        if !last.is_empty() && width(last) + 1 + width(word) > w {
            lines.push(word.to_string());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    lines
}

fn help_lines() -> Vec<String> {
    let k = |key: &str, what: &str| format!("{}{}", fit(&format!("  {key}"), 16), what);
    vec![
        bold("Siempre"),
        k("1–6 · Tab", "pestañas: Inicio, Partida, Historial, Análisis o Reto, Config"),
        k("?", "estas teclas"),
        k("q · Ctrl C", "salir"),
        k("Cmd Shift R", "reiniciar jaque, de vuelta en esta pestaña"),
        String::new(),
        bold("Inicio"),
        k("↑ ↓ ⏎", "elegir: buscar rival, jugar, abrir, aceptar"),
        k("← →", "cambiar un valor, o de columna"),
        k("x · r · n", "rechazar un desafío · actualizar · otra igual"),
        String::new(),
        bold("Partida, con notación (Config → Entrada)"),
        k("e4 Nf3 O-O", "escribe la jugada y ⏎; Tab completa"),
        k("e2 · N · e8", "marca en el tablero lo que puede ser"),
        k(":tablas …", "comandos: tablas no deshacer rendirse girar vista"),
        k("Ctrl + letra", "e chat · f girar · v vista · d tablas · x rechazar"),
        k(":chat hola", "dice «hola» en el chat sin abrirlo"),
        k("", "t deshacer · r rendirse · a abortar · o Lichess"),
        k("← → · Inicio Fin", "repasar las jugadas (en mixta: ⇧← ⇧→)"),
        k("fuera de turno", "premove: escríbela, o pieza y destino con clic o ⏎"),
        k("", "se juega al instante si es legal; Esc o clic derecho la borran"),
        String::new(),
        bold("Partida, con cursor"),
        k("←↑↓→ · hjkl ⏎", "elegir la pieza y su destino (o clic)"),
        k("/ · :", "escribir la jugada · un comando"),
        k("m", "chat con tu rival"),
        k("f v d x t r a o", "girar, vista, tablas, rechazar, deshacer…"),
        String::new(),
        bold("Historial y análisis"),
        k("↑ ↓ ⏎", "elegir una partida y abrirla en el análisis"),
        k("← → · ↑ ↓", "jugada a jugada · principio, final"),
        k("e4 · clic", "una jugada tuya, para cualquier lado"),
        k("^s · s", "Stockfish encendido o apagado"),
        k(":volver · r", "de tu línea a la partida"),
        k(":fen …", "analizar una posición"),
        k("a · ^y", "al terminar una partida: analizarla"),
        String::new(),
        bold("Retos (ejercicios de Lichess)"),
        k("Inicio → Entrenar", "el reto del día, o uno al azar"),
        k("e4 · clic", "tu jugada: si no es, se deshace y pruebas otra"),
        k("^p · p", "pista: la pieza, y otra vez la jugada"),
        k("^g · g", "ver la solución"),
        k("^n · n", "otro reto al azar (:otro · :hoy el del día)"),
        k("← →", "repasar la partida de donde salió"),
        String::new(),
        bold("Vista 3D"),
        k("arrastrar", "con el mouse: girar e inclinar la cámara"),
        k("< >", "vistas: detrás, esquina, lateral, a ras, desde arriba"),
        k("+ - · =", "acercar, alejar · volver a la vista normal"),
        k("[ ] · { }", "girar de a 15° · inclinar"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::store::Config;

    fn app() -> App {
        let (tx, _rx) = std::sync::mpsc::channel();
        App::new(tx, Config::default())
    }
    fn exact(app: &mut App, w: usize, h: usize) {
        let frame = app.render(w, h);
        let lines: Vec<&str> = frame.trim_start_matches("\x1b[H").split("\r\n").collect();
        assert_eq!(lines.len(), h, "{w}x{h} rows");
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(width(&plain(l)), w, "{w}x{h} row {i}: {:?}", plain(l));
        }
    }
    const SIZES: [(usize, usize); 9] = [(240, 70), (200, 60), (160, 45), (120, 40), (100, 30), (80, 24), (60, 20), (40, 14), (30, 10)];

    #[test]
    fn every_view_fills_the_screen_exactly() {
        let mut a = app();
        for (w, h) in SIZES {
            exact(&mut a, w, h); // signing in
        }
        a.api = Some(crate::lichess::Api::new("x"));
        a.me = Some(crate::lichess::Account { id: "yo".into(), name: "Yo".into(), ratings: vec![("Rápida".into(), 1500, false)] });
        a.game = Some(crate::game::sample("e2e4 e7e5 g1f3 b8c6 f1c4 g8f6 d2d3 f8c5", "started"));
        for tab in [Tab::Home, Tab::Game, Tab::Config] {
            a.tab = tab;
            for (w, h) in SIZES {
                exact(&mut a, w, h);
            }
        }
        a.chat = vec![
            crate::app::ChatLine { user: "Rival".into(), text: "hola! buena suerte, que sea una partida larga y bonita de verdad".into(), mine: false, system: false },
            crate::app::ChatLine { user: "Yo".into(), text: "igualmente".into(), mine: true, system: false },
            crate::app::ChatLine { user: "lichess".into(), text: "Takeback sent".into(), mine: false, system: true },
        ];
        a.tab = Tab::Game;
        for (w, h) in SIZES {
            exact(&mut a, w, h);
        }
        a.field = Some(crate::app::Field { label: "Chat", text: "una respuesta muy larga ".repeat(5), purpose: FieldFor::Chat });
        for (w, h) in SIZES {
            exact(&mut a, w, h);
        }
        a.field = None;
        // the history and the analysis board
        let past = serde_json::json!({"id": "g1", "rated": true, "speed": "rapid", "createdAt": 1_700_000_000_000i64, "status": "mate", "winner": "white",
            "players": {"white": {"user": {"name": "Yo", "id": "yo"}, "rating": 1500, "ratingDiff": 8}, "black": {"user": {"name": "Rival con un nombre largo", "id": "rival"}, "rating": 1600, "ratingDiff": -8}},
            "moves": "e4 e5 Bc4 Nc6 Qh5 Nf6 Qxf7#", "opening": {"name": "Italian Game: Some Very Long Variation Name"}, "clock": {"initial": 600, "increment": 0}});
        a.history = (0..40).map(|_| crate::lichess::Past::from(&past, "yo").unwrap()).collect();
        a.tab = Tab::History;
        for (w, h) in SIZES {
            exact(&mut a, w, h);
        }
        let g = &a.history[0];
        assert_eq!((g.won(), g.diff, g.moves.len()), (Some(true), Some(8), 7));
        let mut an = crate::analysis::Analysis::from_sans(shakmaty::Chess::default(), &g.moves, "Yo vs Rival".into(), "Rápida 10+0 · ganaste".into());
        an.take_line(1, 20, Some(-30000), None, &[], false);
        an.go(4);
        an.take_line(1, 20, Some(35), None, &["g1f3".into(), "g8f6".into()], false);
        a.analysis = Some(an);
        a.tab = Tab::Analysis;
        for view in ["plana", "3d"] {
            a.cfg.set_raw("view", view);
            for (w, h) in SIZES {
                exact(&mut a, w, h);
            }
        }
        // a puzzle, being solved and solved
        a.daily = Some(crate::puzzle::tests::daily());
        a.tab = Tab::Home;
        exact(&mut a, 110, 30);
        a.open_puzzle(&crate::puzzle::tests::daily(), true);
        for view in ["plana", "3d"] {
            a.cfg.set_raw("view", view);
            for (w, h) in SIZES {
                exact(&mut a, w, h);
            }
        }
        a.analysis.as_mut().unwrap().puzzle.as_mut().unwrap().done = true;
        for (w, h) in SIZES {
            exact(&mut a, w, h);
        }
        a.cfg.set_raw("view", "plana");
        a.tab = Tab::Game;
        a.selected = Some(shakmaty::Square::E1);
        a.help = true;
        exact(&mut a, 100, 40);
        a.help = false;
        a.game = Some(crate::game::sample("f2f3 e7e5 g2g4 d8h4", "mate"));
        for (w, h) in SIZES {
            exact(&mut a, w, h);
        }
    }

    #[test]
    fn a_new_board_image_never_leaves_a_gap_or_a_ghost() {
        let mut a = app();
        a.api = Some(crate::lichess::Api::new("x"));
        a.game = Some(crate::game::sample("e2e4 e7e5", "started"));
        a.tab = Tab::Game;
        a.cfg.set_raw("graphics", "imagen");
        a.cfg.set_raw("view", "3d");
        a.cell_px = Some((8.0, 16.0));
        let frame = |a: &mut App| {
            a.render(120, 40);
            a.out.drain(..).collect::<Vec<String>>()
        };
        let has = |f: &[String], s: &str| f.iter().any(|o| o.contains(s));
        // first sent, not shown; shown on the next frame
        let f1 = frame(&mut a);
        assert!(has(&f1, "a=t,") && !has(&f1, "a=p,"));
        let f2 = frame(&mut a);
        assert!(has(&f2, "a=p,i=2") && !has(&f2, "a=d"));
        // the board changes: sent first, and the old one stays until the new one is shown in its place
        a.selected = Some(shakmaty::Square::G1);
        let f3 = frame(&mut a);
        assert!(has(&f3, "a=t,f=100,i=3") && !has(&f3, "a=d"), "the old one still shows");
        let f4 = frame(&mut a);
        let (shown, gone) = (f4.iter().position(|o| o.contains("a=p,i=3")), f4.iter().position(|o| o.contains("a=d,d=I,i=2")));
        assert!(shown.is_some() && gone.is_some() && shown < gone, "the new one in, then the old one out, in the same frame: {f4:?}");
        // nothing changes: nothing is sent
        assert!(!has(&frame(&mut a), "_G"));
    }

    #[test]
    fn clocks_read_well() {
        assert_eq!(clock_text(600_000), "10:00");
        assert_eq!(clock_text(9_450), "9.4");
        assert_eq!(clock_text(3_723_000), "1:02:03");
    }
}

// `JAQUE_DUMP=dir cargo test dump -- --ignored` writes a few screens as ANSI, to look at them.
#[cfg(test)]
mod dump {
    use crate::app::{App, Tab};
    use crate::store::Config;

    #[test]
    #[ignore]
    fn dump() {
        let dir = std::env::var("JAQUE_DUMP").expect("JAQUE_DUMP");
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut a = App::new(tx, Config::default());
        let save = |a: &mut App, name: &str, w: usize, h: usize| std::fs::write(format!("{dir}/{name}.ans"), a.render(w, h)).unwrap();
        save(&mut a, "login", 100, 30);
        a.api = Some(crate::lichess::Api::new("x"));
        a.me = Some(crate::lichess::Account { id: "yo".into(), name: "allison".into(), ratings: vec![("Relámpago".into(), 1432, false), ("Rápida".into(), 1520, false), ("Clásica".into(), 1610, true)] });
        a.playing = vec![crate::lichess::Ongoing { id: "x".into(), opponent: "magnus_fan".into(), rating: Some(1550), my_turn: true, white: true, speed: "Rápida".into(), seconds_left: Some(431) }];
        a.challenges = vec![crate::lichess::Challenge { id: "c".into(), from: "amiga".into(), rating: Some(1480), clock: "10+5".into(), rated: false, variant: "standard".into() }];
        save(&mut a, "home", 110, 30);
        let mut g = crate::game::sample("e2e4 e7e5 g1f3 b8c6 f1c4 g8f6 d2d3 f8c5 c2c3 d7d6 e1g1 a7a6 b1d2 c8g4", "started");
        g.draw_offer = Some(shakmaty::Color::Black);
        a.game = Some(g);
        a.tab = Tab::Game;
        a.cursor = shakmaty::Square::F3;
        a.selected = Some(shakmaty::Square::F3);
        a.entry = "N".into();
        save(&mut a, "game-pixel", 120, 44);
        a.entry.clear();
        save(&mut a, "game-symbols", 90, 30);
        a.chat = vec![
            crate::app::ChatLine { user: "FM Rival".into(), text: "hola! buena suerte".into(), mine: false, system: false },
            crate::app::ChatLine { user: "allison".into(), text: "igualmente :)".into(), mine: true, system: false },
            crate::app::ChatLine { user: "lichess".into(), text: "Takeback sent".into(), mine: false, system: true },
        ];
        save(&mut a, "chat-panel", 120, 44);
        a.field = Some(crate::app::Field { label: "Chat", text: "bien jugado".into(), purpose: crate::app::FieldFor::Chat });
        save(&mut a, "chat-box", 120, 44);
        a.field = None;
        let past = serde_json::json!({"id": "g1", "rated": true, "speed": "rapid", "createdAt": 1_700_000_000_000i64, "status": "mate", "winner": "white",
            "players": {"white": {"user": {"name": "allison", "id": "yo"}, "rating": 1520, "ratingDiff": 7}, "black": {"user": {"name": "magnus_fan", "id": "rival"}, "rating": 1580, "ratingDiff": -7}},
            "moves": "e4 e5 Nf3 Nc6 Bc4 Bc5 c3 Nf6 d3 d6 O-O O-O Re1 a6 Bb3 Ba7 h3 h6 Nbd2 Re8", "opening": {"name": "Italian Game: Giuoco Pianissimo"}, "clock": {"initial": 600, "increment": 5}});
        let lost = serde_json::json!({"id": "g2", "rated": false, "speed": "blitz", "createdAt": 1_764_000_000_000i64, "status": "resign", "winner": "white",
            "players": {"white": {"user": {"name": "amiga", "id": "amiga"}, "rating": 1490}, "black": {"user": {"name": "allison", "id": "yo"}, "rating": 1432}},
            "moves": "d4 d5 c4 e6", "opening": {"name": "Queen's Gambit Declined"}, "clock": {"initial": 180, "increment": 2}});
        a.history = (0..14).map(|i| crate::lichess::Past::from(if i % 3 == 1 { &lost } else { &past }, "yo").unwrap()).collect();
        a.hist_sel = 2;
        a.tab = Tab::History;
        save(&mut a, "history", 130, 30);
        let g = a.history[0].clone();
        let mut an = crate::analysis::Analysis::from_sans(shakmaty::Chess::default(), &g.moves, "allison vs magnus_fan".into(), "Rápida 10+5 · ganaste · Italian Game: Giuoco Pianissimo".into());
        an.go(12);
        an.source = "Stockfish 19".into();
        an.take_line(1, 22, Some(31), None, &["c3c4".into(), "d6d5".into()].map(|s: String| s).to_vec(), true);
        an.take_line(1, 22, Some(31), None, &["f1e1".into(), "a7a6".into(), "b2b4".into()], true);
        an.take_line(2, 22, Some(18), None, &["h2h3".into(), "h7h6".into()], true);
        an.take_line(3, 22, Some(-5), None, &["c1g5".into(), "h7h6".into(), "g5h4".into()], true);
        a.analysis = Some(an);
        a.tab = Tab::Analysis;
        save(&mut a, "analysis", 130, 44);
        let keep = a.analysis.take();
        a.daily = Some(crate::puzzle::tests::daily());
        a.solved = vec![("fbwGb".into(), 1392, "resuelto"), ("WKgLD".into(), 2152, "con ayuda")];
        a.tab = Tab::Home;
        a.sel = [21, 1];
        save(&mut a, "home-puzzles", 110, 34);
        a.open_puzzle(&crate::puzzle::tests::daily(), true);
        {
            let an = a.analysis.as_mut().unwrap();
            an.go(an.moves.len());
            let r = an.puzzle.as_mut().unwrap();
            r.next = None;
            r.mistakes = 1;
        }
        save(&mut a, "puzzle", 130, 44);
        a.analysis = keep;
        a.tab = Tab::Analysis;
        a.cfg.set_raw("view", "3d");
        a.entry = "Bx".into();
        save(&mut a, "game-3d", 130, 44);
        a.entry.clear();
        a.cam.yaw = 35.0;
        a.cam.pitch = 40.0;
        save(&mut a, "game-3d-turned", 130, 44);
        a.cfg.set_raw("pieces", "letras");
        a.cam.yaw = 0.0;
        a.cam.pitch = 52.0;
        save(&mut a, "game-3d-ascii", 130, 44);
        a.cam.yaw = 210.0;
        save(&mut a, "game-3d-ascii-turned", 110, 36);
        a.cfg.set_raw("view", "plana");
        a.cfg.set_raw("pieces", "dibujo");
        // the images the terminal would get, as PNG files
        a.cfg.set_raw("graphics", "imagen");
        a.cell_px = Some((10.0, 20.0));
        a.entry = "N".into();
        a.cam.yaw = 0.0;
        for (name, view, pitch, yaw, zoom) in [("image-flat", "plana", 52.0, 0.0, 1.0), ("image-3d", "3d", 52.0, 0.0, 1.0), ("image-3d-low", "3d", 22.0, 0.0, 1.25), ("image-3d-top", "3d", 86.0, 0.0, 0.95), ("image-3d-side", "3d", 32.0, 90.0, 1.1)] {
            a.cfg.set_raw("view", view);
            a.cam = crate::view3d::Camera { yaw, pitch, zoom };
            a.img = None;
            a.out.clear();
            a.render(150, 50);
            let b64: String = a.out.iter().filter(|o| o.contains("a=T")).flat_map(|o| o.split("\x1b_G").skip(1).filter_map(|c| c.split_once(';').map(|(_, d)| d.trim_end_matches("\x1b\\").to_string()))).collect();
            use base64::Engine;
            std::fs::write(format!("{dir}/{name}.png"), base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap();
        }
        // a capture half way, flat and in 3D
        a.game = Some(crate::game::sample("e2e4 d7d5 e4d5", "started"));
        a.entry.clear();
        a.selected = None;
        a.tab = Tab::Game;
        let g = a.game.as_ref().unwrap();
        let m = g.last_motion().unwrap();
        for (name, view) in [("anim-flat", "plana"), ("anim-3d", "3d")] {
            a.cfg.set_raw("view", view);
            a.cam = crate::view3d::Camera { yaw: 0.0, pitch: 45.0, zoom: 1.0 };
            a.slide = Some((m, std::time::Instant::now() - std::time::Duration::from_millis(150)));
            a.img = None;
            a.out.clear();
            a.render(150, 50);
            let b64: String = a.out.iter().filter(|o| o.contains("a=T")).flat_map(|o| o.split("\x1b_G").skip(1).filter_map(|c| c.split_once(';').map(|(_, d)| d.trim_end_matches("\x1b\\").to_string()))).collect();
            use base64::Engine;
            std::fs::write(format!("{dir}/{name}.png"), base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap();
        }
        a.slide = None;
        a.cell_px = None;
        a.cfg.set_raw("graphics", "auto");
        a.cfg.set_raw("view", "plana");
        a.entry.clear();
        a.cam.yaw = 0.0;
        for (w, h) in [(220, 66), (160, 48), (100, 30), (80, 24), (60, 20)] {
            save(&mut a, &format!("size-{w}x{h}"), w, h);
        }
        a.cfg.set_raw("view", "3d");
        a.cam.pitch = 48.0;
        save(&mut a, "size-3d-220x66", 220, 66);
        a.cfg.set_raw("view", "plana");
        a.tab = Tab::Config;
        save(&mut a, "config", 100, 30);
    }
}
