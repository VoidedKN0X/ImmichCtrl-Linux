// SPDX-License-Identifier: GPL-3.0-only
//! A made-up server for tests: answers what it is told to, or hangs up halfway.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

pub enum Answer {
    Json(u16, String),
    /// What it says it is (nothing when empty), the number, and what it sends.
    Of(&'static str, u16, String),
    /// Says it sends more than it does, then hangs up.
    Cut(Vec<u8>),
    HangUp,
}

pub struct Fake {
    pub client: super::Client,
    /// "METHOD path body", in the order they came.
    pub asked: Arc<Mutex<Vec<String>>>,
}

pub fn serve(answer: impl Fn(&str, &str, &str) -> Answer + Send + Sync + 'static) -> Fake {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", l.local_addr().unwrap());
    let asked: Arc<Mutex<Vec<String>>> = Default::default();
    let log = asked.clone();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (log, answer) = (log.clone(), answer.clone());
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = vec![];
                let mut part = [0u8; 65536];
                let head = loop {
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match s.read(&mut part) {
                        Ok(n) if n > 0 => buf.extend_from_slice(&part[..n]),
                        _ => return,
                    }
                };
                let text = String::from_utf8_lossy(&buf[..head]).to_string();
                let len = text.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
                while len.map_or(text.to_lowercase().contains("chunked") && !buf.ends_with(b"0\r\n\r\n"), |n| buf.len() < head + n) {
                    match s.read(&mut part) {
                        Ok(n) if n > 0 => buf.extend_from_slice(&part[..n]),
                        _ => return,
                    }
                }
                let mut w = text.split_whitespace();
                let (method, path) = (w.next().unwrap_or(""), w.next().unwrap_or(""));
                let body = String::from_utf8_lossy(&buf[head..]).to_string();
                log.lock().unwrap().push(format!("{method} {path} {body}"));
                match answer(method, path, &body) {
                    Answer::Json(code, b) => {
                        let _ = write!(s, "HTTP/1.1 {code} x\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}", b.len());
                    }
                    Answer::Of(kind, code, b) => {
                        let kind = if kind.is_empty() { String::new() } else { format!("content-type: {kind}\r\n") };
                        let _ = write!(s, "HTTP/1.1 {code} x\r\n{kind}content-length: {}\r\nconnection: close\r\n\r\n{b}", b.len());
                    }
                    Answer::Cut(b) => {
                        let _ = write!(s, "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", b.len() + 1000);
                        let _ = s.write_all(&b);
                    }
                    Answer::HangUp => {}
                }
            });
        }
    });
    Fake { client: super::Client::new(&base, None).unwrap(), asked }
}
