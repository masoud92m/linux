use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct ServeConfig {
    pub root_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub spa: bool,
    pub basic_auth_b64: Option<String>,
}

/// Built-in ultra-lightweight HTTP/1.1 static file & SPA server (`pm3 serve <path> <port> --spa`).
/// Eliminates any need for Node.js `serve` or external web servers!
pub fn run_static_server(cfg: ServeConfig) -> Result<(), String> {
    let root = fs::canonicalize(&cfg.root_dir)
        .map_err(|e| format!("Cannot resolve serve directory {}: {e}", cfg.root_dir.display()))?;
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = TcpListener::bind(&addr)
        .map_err(|e| format!("Failed binding HTTP server on {addr}: {e}"))?;
    println!(
        "[PM3 Serve] Serving {} at http://{addr} (spa={})",
        root.display(),
        cfg.spa
    );

    let shared = Arc::new(ServeConfig {
        root_dir: root,
        ..cfg
    });

    for stream in listener.incoming().flatten() {
        let sc = Arc::clone(&shared);
        // Tiny 64KB stack worker per request -> near-zero RAM
        let _ = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                let _ = handle_http_client(stream, &sc);
            });
    }
    Ok(())
}

fn handle_http_client(mut stream: TcpStream, cfg: &ServeConfig) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut reader = BufReader::with_capacity(4096, stream.try_clone()?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(());
    }
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_uri = parts.next().unwrap_or("/");

    let mut auth_header: Option<String> = None;
    loop {
        let mut hline = String::new();
        if reader.read_line(&mut hline)? == 0 || hline == "\r\n" || hline == "\n" {
            break;
        }
        if let Some((k, v)) = hline.split_once(':') {
            if k.trim().eq_ignore_ascii_case("authorization") {
                auth_header = Some(v.trim().to_string());
            }
        }
    }

    if let Some(ref expected_b64) = cfg.basic_auth_b64 {
        let expected_hdr = format!("Basic {expected_b64}");
        if auth_header.as_deref() != Some(expected_hdr.as_str()) {
            let body = b"401 Unauthorized\n";
            write!(
                stream,
                "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"PM3 Serve\"\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )?;
            stream.write_all(body)?;
            return Ok(());
        }
    }

    if method != "GET" && method != "HEAD" {
        let body = b"405 Method Not Allowed\n";
        write!(
            stream,
            "HTTP/1.1 405 Method Not Allowed\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        stream.write_all(body)?;
        return Ok(());
    }

    let path_only = raw_uri.split('?').next().unwrap_or("/");
    let decoded = percent_decode(path_only);
    let safe_rel = sanitize_relative_url_path(&decoded);

    let mut candidate = cfg.root_dir.join(&safe_rel);
    if candidate.is_dir() {
        candidate = candidate.join("index.html");
    }
    if !candidate.is_file() && cfg.spa {
        candidate = cfg.root_dir.join("index.html");
    }

    // Security check: verify resolved target stays inside root_dir
    let real_file = match fs::canonicalize(&candidate) {
        Ok(p) if p.starts_with(&cfg.root_dir) && p.is_file() => p,
        _ => {
            let body = b"404 Not Found\n";
            write!(
                stream,
                "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )?;
            if method != "HEAD" {
                stream.write_all(body)?;
            }
            return Ok(());
        }
    };

    let mut file = File::open(&real_file)?;
    let len = file.metadata()?.len();
    let mime = guess_mime_type(&real_file);
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {len}\r\nCache-Control: public, max-age=60\r\nConnection: close\r\n\r\n"
    )?;

    if method != "HEAD" {
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            stream.write_all(&buf[..n])?;
        }
    }
    Ok(())
}

fn sanitize_relative_url_path(decoded: &str) -> PathBuf {
    let mut clean = PathBuf::new();
    for comp in Path::new(decoded.trim_start_matches('/')).components() {
        if let Component::Normal(seg) = comp {
            clean.push(seg);
        }
    }
    clean
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn guess_mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "application/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "pdf" => "application/pdf",
        "xml" => "application/xml",
        "txt" | "log" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
