//! The core's REST API on 127.0.0.1: plain HTTP/1.1 over a socket, enough for Mihomo's JSON
//! answers (with or without chunked encoding). No HTTP library: this is all it needs, and the
//! program stays small.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::Value;

pub struct Api<'a> {
    port: u16,
    secret: &'a str,
}

impl<'a> Api<'a> {
    pub fn new(port: u16, secret: &'a str) -> Self {
        Self { port, secret }
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        self.call("GET", path, None)
    }

    pub fn send(&self, method: &str, path: &str, body: &Value) -> Result<Value, String> {
        self.call(method, path, (!body.is_null()).then_some(body))
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
            .map_err(|_| "OpenClash's core isn't answering.".to_owned())?;
        s.set_read_timeout(Some(Duration::from_secs(8))).ok();
        s.set_write_timeout(Some(Duration::from_secs(4))).ok();
        let body = body.map(Value::to_string).unwrap_or_default();
        let auth = if self.secret.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {}\r\n", self.secret)
        };
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            body.len()
        );
        s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).map_err(|e| e.to_string())?;
        let (status, payload) = parse(&raw)?;
        if !(200..300).contains(&status) {
            let msg = serde_json::from_slice::<Value>(&payload)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("status {status}"));
            return Err(format!("OpenClash said no: {msg}"));
        }
        if payload.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&payload).map_err(|e| e.to_string())
    }
}

/// (status, body) of a whole response.
fn parse(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("A broken answer.")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("A broken answer.")?;
    let body = &raw[split + 4..];
    let chunked = head.lines().any(|l| {
        l.to_ascii_lowercase().starts_with("transfer-encoding:")
            && l.to_ascii_lowercase().contains("chunked")
    });
    Ok((
        status,
        if chunked {
            dechunk(body)?
        } else {
            body.to_vec()
        },
    ))
}

fn dechunk(mut b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let line_end = b
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("A broken chunk.")?;
        let size_text = String::from_utf8_lossy(&b[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "A broken chunk.")?;
        b = &b[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if b.len() < size {
            return Err("A short chunk.".into());
        }
        out.extend_from_slice(&b[..size]);
        b = b.get(size + 2..).unwrap_or_default();
    }
}

/// A path segment, percent-encoded (group and node names are any text: emoji, CJK, spaces).
pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(parse(plain).unwrap(), (200, b"{}".to_vec()));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        assert_eq!(parse(chunked).unwrap().1, b"{\"a\":1}".to_vec());
        let none = b"HTTP/1.1 204 No Content\r\n\r\n";
        assert_eq!(parse(none).unwrap(), (204, Vec::new()));
    }

    #[test]
    fn encodes_names() {
        assert_eq!(encode("Proxy"), "Proxy");
        assert_eq!(
            encode("🇭🇰 香港 01"),
            "%F0%9F%87%AD%F0%9F%87%B0%20%E9%A6%99%E6%B8%AF%2001"
        );
        assert_eq!(encode("a/b"), "a%2Fb");
    }
}
