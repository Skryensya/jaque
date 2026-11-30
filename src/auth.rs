// Signing in with Lichess (OAuth with PKCE): the browser opens Lichess's own page, you allow jaque there, and Lichess
// sends the browser back to a tiny server on this computer that only waits for that one answer. No password ever
// passes through jaque, and no app has to be registered: Lichess takes any client id with PKCE.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CLIENT_ID: &str = "jaque";
const SCOPES: &str = "board:play challenge:read challenge:write";
const WAIT: Duration = Duration::from_secs(300);

pub struct Login {
    pub url: String,
    listener: TcpListener,
    verifier: String,
    state: String,
    redirect: String,
}

fn random(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    getrandom::getrandom(&mut bytes).expect("system randomness");
    URL_SAFE_NO_PAD.encode(bytes)
}
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(b'?'));
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn begin() -> std::io::Result<Login> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let redirect = format!("http://127.0.0.1:{}/", listener.local_addr()?.port());
    let verifier = random(32);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random(16);
    let url = format!(
        "{}/oauth?response_type=code&client_id={CLIENT_ID}&redirect_uri={}&code_challenge_method=S256&code_challenge={challenge}&scope={}&state={state}",
        crate::lichess::base(),
        encode(&redirect),
        encode(SCOPES)
    );
    Ok(Login { url, listener, verifier, state, redirect })
}

pub fn open_browser(url: &str) {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(opener).arg(url).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}

fn answer(mut stream: TcpStream, ok: bool, text: &str) {
    let color = if ok { "#a6d189" } else { "#e84848" };
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>jaque</title><body style=\"background:#1c1c1c;color:#d0d0d0;font:18px -apple-system,system-ui,sans-serif;display:grid;place-items:center;height:100vh;margin:0\"><div style=\"text-align:center\"><div style=\"font-size:56px;color:{color}\">♞</div><p>{text}</p><p style=\"color:#888;font-size:14px\">Puedes cerrar esta pestaña.</p></div>"
    );
    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
}

impl Login {
    // Waits for the browser to come back (at most five minutes, or until `cancel`), then trades the code for a token.
    pub fn wait(self, cancel: Arc<AtomicBool>) -> Result<String, String> {
        let until = Instant::now() + WAIT;
        let code = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelado".into());
            }
            if Instant::now() > until {
                return Err("pasaron cinco minutos sin respuesta del navegador".into());
            }
            let stream = match self.listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut first = String::new();
            let _ = BufReader::new(&stream).read_line(&mut first);
            // GET /?code=…&state=… HTTP/1.1
            let target = first.split_whitespace().nth(1).unwrap_or("");
            let Some(query) = target.strip_prefix("/?") else {
                let mut s = stream;
                let _ = write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue; // the favicon, or anything else
            };
            let param = |name: &str| query.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| decode(v)));
            if param("state").as_deref() != Some(self.state.as_str()) {
                answer(stream, false, "Esta respuesta no era para jaque.");
                continue;
            }
            if let Some(error) = param("error") {
                answer(stream, false, "No diste acceso a jaque.");
                return Err(if error == "access_denied" { "no diste acceso en Lichess".into() } else { error });
            }
            match param("code") {
                Some(code) => {
                    answer(stream, true, "Listo. Vuelve a la terminal.");
                    break code;
                }
                None => answer(stream, false, "Lichess no mandó el código."),
            }
        };
        let response = ureq::post(&format!("{}/api/token", crate::lichess::base()))
            .timeout(Duration::from_secs(20))
            .send_form(&[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &self.verifier), ("redirect_uri", &self.redirect), ("client_id", CLIENT_ID)])
            .map_err(|e| format!("Lichess no dio el token: {e}"))?;
        let v: serde_json::Value = response.into_json().map_err(|e| e.to_string())?;
        v["access_token"].as_str().map(String::from).ok_or_else(|| "Lichess no dio el token".into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_values_are_decoded() {
        assert_eq!(super::decode("a%20b+c%3D"), "a b c=");
        assert_eq!(super::encode("board:play x"), "board%3Aplay%20x");
        let login = super::begin().unwrap();
        assert!(login.url.contains("code_challenge_method=S256") && login.url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"));
    }
}
