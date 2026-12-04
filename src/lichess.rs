// Lichess over HTTP, blocking (each call runs on its own thread). Streams are NDJSON: one JSON object per line, and
// empty lines every few seconds to keep the connection open, which is also when a stream can be told to stop.
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::time::Duration;

pub const BASE: &str = "https://lichess.org";

pub fn base() -> String {
    std::env::var("JAQUE_LICHESS").unwrap_or_else(|_| BASE.to_string())
}

#[derive(Debug)]
pub struct ApiError {
    pub code: u16, // 0 when Lichess was not reached
    pub message: String,
}
impl ApiError {
    pub fn unauthorized(&self) -> bool {
        self.code == 401
    }
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

// Lichess explains a refusal in {"error": "…"}, or {"error": {"field": ["…"]}} for a form.
fn explain(e: ureq::Error) -> ApiError {
    match e {
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let message = match &v["error"] {
                Value::String(s) => s.clone(),
                Value::Object(o) => o.values().flat_map(|m| m.as_array().cloned().unwrap_or_default()).filter_map(|m| m.as_str().map(String::from)).collect::<Vec<_>>().join(" · "),
                _ => match code {
                    401 => "la sesión ya no vale: entra otra vez".into(),
                    404 => "no existe en Lichess".into(),
                    429 => "Lichess pide esperar un minuto (demasiadas peticiones)".into(),
                    _ => format!("Lichess respondió {code}"),
                },
            };
            ApiError { code, message }
        }
        ureq::Error::Transport(t) => ApiError { code: 0, message: format!("sin conexión con Lichess: {}", t.kind()) },
    }
}

#[derive(Clone)]
pub struct Api {
    agent: ureq::Agent,
    auth: String,
    base: String,
}

impl Api {
    pub fn new(token: &str) -> Api {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).user_agent(concat!("jaque/", env!("CARGO_PKG_VERSION"))).build();
        Api { agent, auth: format!("Bearer {token}"), base: base() }
    }
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
    pub fn get(&self, path: &str) -> Result<Value, ApiError> {
        let r = self.agent.get(&self.url(path)).set("Authorization", &self.auth).timeout(Duration::from_secs(20)).call().map_err(explain)?;
        r.into_json().map_err(|e| ApiError { code: 0, message: e.to_string() })
    }
    pub fn post(&self, path: &str, form: &[(&str, &str)]) -> Result<Value, ApiError> {
        let r = self.agent.post(&self.url(path)).set("Authorization", &self.auth).timeout(Duration::from_secs(20)).send_form(form).map_err(explain)?;
        Ok(r.into_json().unwrap_or(Value::Null))
    }
    pub fn delete(&self, path: &str) -> Result<(), ApiError> {
        self.agent.delete(&self.url(path)).set("Authorization", &self.auth).timeout(Duration::from_secs(10)).call().map_err(explain)?;
        Ok(())
    }
    // Reads a stream line by line. `each` gets every object, and None for every keepalive; it returns false to stop.
    // A POST with a form (a seek) stays open as long as it is read.
    pub fn stream(&self, path: &str, form: Option<&[(&str, &str)]>, mut each: impl FnMut(Option<Value>) -> bool) -> Result<(), ApiError> {
        let request = match form {
            Some(_) => self.agent.post(&self.url(path)),
            None => self.agent.get(&self.url(path)),
        }
        .set("Authorization", &self.auth);
        let response = match form {
            Some(f) => request.send_form(f),
            None => request.call(),
        }
        .map_err(explain)?;
        for line in BufReader::new(response.into_reader()).lines() {
            let line = line.map_err(|e| ApiError { code: 0, message: format!("se cortó la conexión: {e}") })?;
            let item = if line.trim().is_empty() { None } else { serde_json::from_str(&line).ok() };
            if !each(item) {
                break;
            }
        }
        Ok(())
    }
}

impl Api {
    // A finite NDJSON answer (a list of games), read whole.
    pub fn lines(&self, path: &str) -> Result<Vec<Value>, ApiError> {
        let r = self.agent.get(&self.url(path)).set("Authorization", &self.auth).set("Accept", "application/x-ndjson").timeout(Duration::from_secs(30)).call().map_err(explain)?;
        let text = r.into_string().map_err(|e| ApiError { code: 0, message: e.to_string() })?;
        Ok(text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect())
    }
}

// One finished (or ongoing) game of yours, as the history lists it.
#[derive(Clone, Debug)]
pub struct Past {
    pub id: String,
    pub white: String,
    pub black: String,
    pub white_rating: Option<i64>,
    pub black_rating: Option<i64>,
    pub mine_white: bool,
    pub diff: Option<i64>, // your rating change
    pub winner: Option<bool>, // Some(true): white won
    pub status: String,
    pub speed: String,
    pub clock: String,
    pub opening: String,
    pub moves: Vec<String>, // SAN
    pub initial_fen: Option<String>,
    pub created: i64, // ms
    pub rated: bool,
    pub evals: Vec<(Option<i64>, Option<i64>, Option<String>)>, // Lichess's analysis, after each move: cp, mate, the better move
    pub accuracy: (Option<i64>, Option<i64>),
}
impl Past {
    pub fn from(g: &Value, me: &str) -> Option<Past> {
        let side = |c: &str| {
            let p = &g["players"][c];
            let name = match p["aiLevel"].as_i64() {
                Some(l) => format!("Stockfish nivel {l}"),
                None => p["user"]["name"].as_str().unwrap_or("Anónimo").to_string(),
            };
            (name, p["user"]["id"].as_str().unwrap_or("").to_string(), p["rating"].as_i64(), p["ratingDiff"].as_i64())
        };
        let (white, wid, white_rating, wdiff) = side("white");
        let (black, _, black_rating, bdiff) = side("black");
        let mine_white = wid.eq_ignore_ascii_case(me);
        let clock = match (g["clock"]["initial"].as_i64(), g["clock"]["increment"].as_i64()) {
            (Some(i), Some(inc)) if i >= 60 => format!("{}+{inc}", i / 60),
            (Some(i), Some(inc)) => format!("{i}s+{inc}"),
            _ => match g["daysPerTurn"].as_i64() {
                Some(d) => format!("{d} días"),
                None => "sin reloj".into(),
            },
        };
        Some(Past {
            id: g["id"].as_str()?.to_string(),
            white,
            black,
            white_rating,
            black_rating,
            mine_white,
            diff: if mine_white { wdiff } else { bdiff },
            winner: g["winner"].as_str().map(|w| w == "white"),
            status: str_of(&g["status"]),
            speed: speed_name(g["speed"].as_str().unwrap_or("")),
            clock,
            opening: g["opening"]["name"].as_str().unwrap_or("").to_string(),
            moves: g["moves"].as_str().unwrap_or("").split_whitespace().map(String::from).collect(),
            initial_fen: g["initialFen"].as_str().map(String::from),
            created: g["createdAt"].as_i64().unwrap_or(0),
            rated: g["rated"].as_bool().unwrap_or(false),
            evals: g["analysis"].as_array().map_or(vec![], |a| a.iter().map(|e| (e["eval"].as_i64(), e["mate"].as_i64(), e["best"].as_str().map(String::from))).collect()),
            accuracy: (g["players"]["white"]["analysis"]["accuracy"].as_i64(), g["players"]["black"]["analysis"]["accuracy"].as_i64()),
        })
    }
    pub fn over(&self) -> bool {
        !matches!(self.status.as_str(), "created" | "started")
    }
    // From your side: Some(true) won, Some(false) lost, None a draw (or not over).
    pub fn won(&self) -> Option<bool> {
        self.winner.map(|w| w == self.mine_white)
    }
}

// Lichess's cloud evaluation of a position, when it has one: (depth, lines of (centipawns or mate for white, UCI moves)).
pub fn cloud_eval(fen: &str) -> Result<(u32, Vec<(Option<i64>, Option<i64>, Vec<String>)>), ApiError> {
    let url = format!("{}/api/cloud-eval?multiPv=3&fen={}", base(), fen.replace(' ', "%20"));
    let r = ureq::get(&url).set("User-Agent", concat!("jaque/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(10)).call().map_err(explain)?;
    let v: Value = r.into_json().map_err(|e| ApiError { code: 0, message: e.to_string() })?;
    let lines = v["pvs"].as_array().map_or(vec![], |a| a.iter().map(|p| (p["cp"].as_i64(), p["mate"].as_i64(), p["moves"].as_str().unwrap_or("").split_whitespace().map(String::from).collect())).collect());
    Ok((v["depth"].as_u64().unwrap_or(0) as u32, lines))
}

// A public answer, asked without the token (puzzles: the token has no puzzle scope, and needs none).
pub fn public(path: &str) -> Result<Value, ApiError> {
    let r = ureq::get(&format!("{}{path}", base())).set("User-Agent", concat!("jaque/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(15)).call().map_err(explain)?;
    r.into_json().map_err(|e| ApiError { code: 0, message: e.to_string() })
}

// The pieces of Lichess's JSON that jaque shows.
pub fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

#[derive(Clone, Debug)]
pub struct Ongoing {
    pub id: String,
    pub opponent: String,
    pub rating: Option<i64>,
    pub my_turn: bool,
    pub white: bool,
    pub speed: String,
    pub seconds_left: Option<i64>,
}
impl Ongoing {
    pub fn from(g: &Value) -> Option<Ongoing> {
        let id = g["gameId"].as_str()?.to_string();
        let opp = &g["opponent"];
        let opponent = match opp["ai"].as_i64() {
            Some(level) => format!("Stockfish nivel {level}"),
            None => opp["username"].as_str().unwrap_or("?").to_string(),
        };
        Some(Ongoing { id, opponent, rating: opp["rating"].as_i64(), my_turn: g["isMyTurn"].as_bool().unwrap_or(false), white: g["color"] == "white", speed: speed_name(g["speed"].as_str().unwrap_or("")), seconds_left: g["secondsLeft"].as_i64() })
    }
}

#[derive(Clone, Debug)]
pub struct Challenge {
    pub id: String,
    pub from: String,
    pub rating: Option<i64>,
    pub clock: String,
    pub rated: bool,
    pub variant: String,
}
impl Challenge {
    pub fn from(c: &Value) -> Option<Challenge> {
        let tc = &c["timeControl"];
        let clock = match tc["type"].as_str() {
            Some("clock") => tc["show"].as_str().unwrap_or("").to_string(),
            Some("correspondence") => format!("{} días por jugada", tc["daysPerTurn"].as_i64().unwrap_or(1)),
            _ => "sin reloj".into(),
        };
        Some(Challenge {
            id: c["id"].as_str()?.to_string(),
            from: c["challenger"]["name"].as_str().unwrap_or("?").to_string(),
            rating: c["challenger"]["rating"].as_i64(),
            clock,
            rated: c["rated"].as_bool().unwrap_or(false),
            variant: c["variant"]["key"].as_str().unwrap_or("standard").to_string(),
        })
    }
}

pub fn speed_name(speed: &str) -> String {
    match speed {
        "ultraBullet" | "bullet" => "Bala",
        "blitz" => "Relámpago",
        "rapid" => "Rápida",
        "classical" => "Clásica",
        "correspondence" => "Por correspondencia",
        other => other,
    }
    .to_string()
}

pub struct Account {
    pub id: String,
    pub name: String,
    pub ratings: Vec<(String, i64, bool)>, // the speed, its rating, provisional
}
impl Account {
    pub fn from(v: &Value) -> Account {
        let ratings = ["bullet", "blitz", "rapid", "classical", "correspondence"]
            .iter()
            .filter_map(|k| {
                let p = &v["perfs"][k];
                Some((speed_name(k), p["rating"].as_i64()?, p["prov"].as_bool().unwrap_or(false)))
            })
            .collect();
        Account { id: str_of(&v["id"]), name: str_of(&v["username"]), ratings }
    }
}
