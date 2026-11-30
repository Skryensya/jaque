// What jaque keeps on disk, in ~/.jaque (JAQUE_HOME points it elsewhere): the Lichess token (only you can read it)
// and the settings, one `key = value` per line.
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

pub fn home() -> PathBuf {
    if let Some(dir) = std::env::var_os("JAQUE_HOME") {
        return PathBuf::from(dir);
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(".jaque")
}

// LICHESS_TOKEN wins over the saved one, for a quick try with another account.
pub fn token() -> Option<String> {
    let from_env = std::env::var("LICHESS_TOKEN").ok().filter(|t| !t.trim().is_empty());
    from_env.or_else(|| std::fs::read_to_string(home().join("token")).ok()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}
pub fn save_token(token: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(home())?;
    let mut f = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(home().join("token"))?;
    writeln!(f, "{}", token.trim())
}
pub fn forget_token() {
    let _ = std::fs::remove_file(home().join("token"));
}

// What a restart (Cmd Shift R) brings back: written just before it, read once and removed after it.
pub fn save_restart(state: &BTreeMap<String, String>) {
    if cfg!(test) {
        return; // tests never touch your files
    }
    let _ = std::fs::create_dir_all(home());
    let text: String = state.iter().map(|(k, v)| format!("{k}={}\n", v.replace('\n', " "))).collect();
    let _ = std::fs::write(home().join("restart"), text);
}
pub fn take_restart() -> Option<BTreeMap<String, String>> {
    let path = home().join("restart");
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(path);
    Some(text.lines().filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect())
}

pub struct Setting {
    pub key: &'static str,
    pub label: &'static str,
    pub choices: &'static [&'static str],
    pub hint: &'static str,
    pub group: &'static str,
}

// The first choice is the default. A setting without choices is a button.
pub const SETTINGS: [Setting; 16] = [
    Setting { key: "input", label: "Entrada", choices: &["notación", "cursor", "mixta"], hint: "notación: escribes la jugada (e4, Nf3, O-O) y los comandos van con Ctrl o con : · cursor: flechas y ⏎, una letra por comando · mixta: escribes y también mueves el cursor", group: "Jugar" },
    Setting { key: "notation", label: "Notación", choices: &["inglesa", "española", "figuras"], hint: "cómo se escriben y se leen las jugadas: Nf3 (K Q R B N), Cf3 (R D T A C: rey, dama, torre, alfil, caballo) o ♞f3", group: "Jugar" },
    Setting { key: "view", label: "Vista", choices: &["plana", "3d"], hint: "el tablero visto desde arriba, o en perspectiva: [ ] lo giran, { } lo inclinan (también Ctrl V)", group: "Tablero" },
    Setting { key: "pieces", label: "Piezas", choices: &["dibujo", "símbolos", "letras"], hint: "dibujo: piezas en pixel art cuando el tablero tiene espacio · símbolos: ♚ ♛ ♜ · letras: K Q R · en 3D, símbolos y letras lo dibujan todo en ASCII", group: "Tablero" },
    Setting { key: "board", label: "Colores", choices: &["verde", "marrón", "azul", "gris", "morado"], hint: "los colores de las casillas", group: "Tablero" },
    Setting { key: "size", label: "Tamaño", choices: &["el mayor", "mediano", "pequeño"], hint: "el mayor que quepa en la ventana, o uno más chico; las piezas dibujadas son pixel art en casillas medianas y formas nítidas en las grandes", group: "Tablero" },
    Setting { key: "coords", label: "Coordenadas", choices: &["sí", "no"], hint: "las letras y números alrededor del tablero", group: "Tablero" },
    Setting { key: "targets", label: "Destinos", choices: &["sí", "no"], hint: "marca las casillas a las que puede ir la pieza elegida", group: "Tablero" },
    Setting { key: "clocks", label: "Relojes", choices: &["grandes", "pequeños"], hint: "los relojes en números grandes cuando hay sitio al lado del tablero", group: "Tablero" },
    Setting { key: "graphics", label: "Gráficos", choices: &["auto", "imagen", "texto"], hint: "imagen: el tablero como una imagen de verdad, con la resolución de tu pantalla (Ghostty, kitty, WezTerm) · texto: con caracteres, en cualquier terminal · auto: imagen donde se puede", group: "Aspecto" },
    Setting { key: "mode", label: "Modo", choices: &["oscuro", "claro"], hint: "como el fondo de tu terminal: cada color se elige para leerse bien sobre él", group: "Aspecto" },
    Setting { key: "accent", label: "Color", choices: &["verde", "lima", "amarillo", "naranja", "coral", "rojo", "rosa", "magenta", "morado", "azul", "cian", "turquesa", "blanco"], hint: "el color de los marcos, la selección y el cursor", group: "Aspecto" },
    Setting { key: "border", label: "Bordes", choices: &["redondos", "rectos", "gruesos", "dobles", "punteados", "ascii"], hint: "cómo se dibujan los marcos", group: "Aspecto" },
    Setting { key: "notify", label: "Avisos", choices: &["sí", "no"], hint: "una notificación cuando te toca, empieza o termina una partida, o te retan, si la ventana no está al frente", group: "Partida" },
    Setting { key: "sounds", label: "Campana", choices: &["no", "sí"], hint: "la campana de la terminal suena cuando el rival juega", group: "Partida" },
    Setting { key: "logout", label: "Salir de la cuenta", choices: &[], hint: "borra el token de este equipo y lo revoca en Lichess", group: "Cuenta" },
];

pub fn accent_rgb(name: &str) -> crate::ui::Rgb {
    match name {
        "lima" => [190, 220, 90],
        "amarillo" => [236, 204, 96],
        "naranja" => [240, 150, 70],
        "coral" => [240, 120, 110],
        "rojo" => [232, 72, 72],
        "rosa" => [240, 150, 190],
        "magenta" => [214, 100, 210],
        "morado" => [170, 130, 240],
        "azul" => [110, 150, 240],
        "cian" => [100, 200, 230],
        "turquesa" => [80, 200, 170],
        "blanco" => [230, 230, 230],
        _ => [166, 209, 137],
    }
}

#[derive(Default)]
pub struct Config {
    values: BTreeMap<String, String>,
    path: Option<PathBuf>, // None in tests: nothing is written
}

impl Config {
    pub fn load() -> Config {
        let path = home().join("config");
        let values = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
            .collect();
        Config { values, path: Some(path) }
    }
    fn setting(key: &str) -> &'static Setting {
        SETTINGS.iter().find(|s| s.key == key).expect("known setting")
    }
    // The stored choice, or the default when there is none (or it is no longer offered).
    pub fn get(&self, key: &str) -> &'static str {
        let s = Config::setting(key);
        let stored = self.values.get(key);
        s.choices.iter().find(|c| Some(**c) == stored.map(String::as_str)).copied().unwrap_or(s.choices.first().copied().unwrap_or(""))
    }
    pub fn index(&self, key: &str) -> usize {
        let s = Config::setting(key);
        s.choices.iter().position(|c| *c == self.get(key)).unwrap_or(0)
    }
    pub fn on(&self, key: &str) -> bool {
        self.get(key) == "sí"
    }
    // The next (dir 1) or previous (-1) choice, wrapping around, saved.
    pub fn step(&mut self, key: &str, dir: i64) {
        let s = Config::setting(key);
        let n = s.choices.len() as i64;
        if n == 0 {
            return;
        }
        let i = (self.index(key) as i64 + dir).rem_euclid(n) as usize;
        self.values.insert(key.to_string(), s.choices[i].to_string());
        self.save();
    }
    pub fn get_raw(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }
    pub fn set_raw(&mut self, key: &str, value: &str) {
        self.values.insert(key.to_string(), value.to_string());
        self.save();
    }
    fn save(&self) {
        let Some(path) = &self.path else { return };
        let _ = std::fs::create_dir_all(home());
        let text: String = self.values.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        let _ = std::fs::write(path, text);
    }
}
