//! A tiny HTTP/1.1 server for the tests: serves files with `Range`,
//! redirects `/r/<path>` to `/<path>`, and can drop a connection partway.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct State {
    files: HashMap<String, Vec<u8>>,
    /// path -> bytes of body to send once before closing the connection
    drop_once: HashMap<String, usize>,
    requests: Vec<String>,
}

#[derive(Clone)]
pub struct Server {
    pub base: String,
    state: Arc<Mutex<State>>,
}

impl Server {
    pub fn start(files: &[(&str, &[u8])]) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            files: files.iter().map(|(p, b)| (p.to_string(), b.to_vec())).collect(),
            ..Default::default()
        }));
        let s = state.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let s = s.clone();
                std::thread::spawn(move || handle(conn, &s));
            }
        });
        Server { base, state }
    }
    pub fn drop_once_after(&self, path: &str, bytes: usize) {
        self.state.lock().unwrap().drop_once.insert(path.into(), bytes);
    }
    /// "GET /path" or "GET /path bytes=N-", one per request.
    pub fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }
}

fn handle(mut conn: TcpStream, state: &Mutex<State>) {
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let mut first = String::new();
    if reader.read_line(&mut first).is_err() {
        return;
    }
    let mut range: Option<u64> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            range = v.trim().trim_end_matches('-').parse().ok();
        }
    }
    let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    let (body, cut) = {
        let mut st = state.lock().unwrap();
        st.requests.push(match range {
            Some(r) => format!("GET {path} bytes={r}-"),
            None => format!("GET {path}"),
        });
        let cut = st.drop_once.remove(&path);
        (st.files.get(&path).cloned(), cut)
    };
    let mut out = Vec::new();
    if let Some(rest) = path.strip_prefix("/r/") {
        write!(out, "HTTP/1.1 302 Found\r\nLocation: /{rest}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let _ = conn.write_all(&out);
        return;
    }
    let Some(body) = body else {
        write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let _ = conn.write_all(&out);
        return;
    };
    let len = body.len() as u64;
    let start = match range {
        Some(r) if r >= len => {
            write!(out, "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let _ = conn.write_all(&out);
            return;
        }
        Some(r) => {
            write!(
                out,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {r}-{}/{len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                len - 1,
                len - r
            )
            .unwrap();
            r as usize
        }
        None => {
            write!(out, "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n").unwrap();
            0
        }
    };
    let rest = &body[start..];
    let send = cut.map_or(rest.len(), |c| c.min(rest.len()));
    out.extend_from_slice(&rest[..send]);
    let _ = conn.write_all(&out);
    let _ = conn.flush();
    let _ = conn.shutdown(std::net::Shutdown::Both);
}
