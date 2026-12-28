use std::collections::HashMap;
use std::env;
use std::io::{self, Cursor, IsTerminal, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tinyasr::{Event, Models, Options, Session, Transcription, Word};

const ASR: &str = "/opt/tinyasr/model/en-ru-uk.tzf";
const VAD: &str = "/opt/tinyasr/model/silero_vad.onnx";
const LANG: &str = "ru";
const SR: usize = 16_000;
const STT_BIND: &str = "0.0.0.0:8090";
const LLAMA_URL: &str = "http://127.0.0.1:8080/v1";
const MAX_BODY: usize = 25 * 1024 * 1024;

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("--help" | "-h") => {
            println!("tinyasr-listen [--self-check] [--serve] [--chat] [audio-file]");
            println!("live Russian dictation, terminal chat with llama-server, or OpenAI-style STT");
            Ok(())
        }
        Some("--self-check") => self_check(),
        Some("--serve") => serve(),
        Some("--chat") => chat_mic(),
        Some(path) => transcribe_file(path),
        None => listen_mic(),
    }
}

fn load() -> Result<Models, String> {
    let asr = env::var("TINYASR_MODEL").unwrap_or_else(|_| ASR.into());
    let vad = env::var("TINYASR_VAD").unwrap_or_else(|_| VAD.into());
    let mut models = Models::load_file(&asr, &vad).map_err(|e| e.to_string())?;
    let threads = env::var("TINYASR_THREADS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get().min(4)).unwrap_or(1));
    models.set_threads(threads);
    if !models.langs().iter().any(|c| c.eq_ignore_ascii_case(LANG)) {
        return Err(format!("model has no {LANG}: {}", models.langs().join(", ")));
    }
    Ok(models)
}

fn default_lang() -> String {
    env::var("TINYASR_LANG").unwrap_or_else(|_| LANG.into())
}

fn resolve_lang(models: &Models, requested: Option<&str>) -> String {
    let fallback = default_lang();
    let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback;
    };
    let code = raw.split(['-', '_']).next().unwrap_or(raw);
    if models.langs().iter().any(|c| c.eq_ignore_ascii_case(raw) || c.eq_ignore_ascii_case(code)) {
        raw.to_string()
    } else {
        fallback
    }
}

fn words_text(words: &[Word]) -> String {
    let mut out = String::new();
    for w in words {
        if !out.is_empty() && !w.join {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out
}

fn transcribe_pcm(models: &Models, lang: &str, pcm: &[f32]) -> Result<String, String> {
    let mut t = Transcription::new(models, lang, tinyasr::DEFAULT_BEAM)?;
    let mut parts = Vec::new();
    for chunk in pcm.chunks(SR / 2) {
        t.push(chunk);
        for piece in t.by_ref() {
            let text = words_text(&piece);
            if !text.is_empty() {
                parts.push(text);
            }
        }
    }
    t.finish();
    for piece in t {
        let text = words_text(&piece);
        if !text.is_empty() {
            parts.push(text);
        }
    }
    Ok(parts.join(" "))
}

fn self_check() -> Result<(), String> {
    check_helpers()?;
    let models = load()?;
    let langs = models.langs().join(", ");
    let n = transcribe_pcm(&models, &default_lang(), &vec![0.0; SR / 2])?;
    println!(
        "tinyasr {} langs [{langs}] silence_text={n:?}",
        tinyasr::version()
    );
    Ok(())
}

fn check_helpers() -> Result<(), String> {
    let body = b"--abc\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nru-RU\r\n--abc\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF\r\n--abc--\r\n";
    let parts = parse_multipart("multipart/form-data; boundary=abc", body)?;
    if field(&parts, "language").as_deref() != Some("ru-RU") {
        return Err("multipart language parse failed".into());
    }
    if file_part(&parts).map(|p| p.data.as_slice()) != Some(b"RIFF".as_slice()) {
        return Err("multipart file parse failed".into());
    }
    let json = r#"{"choices":[{"message":{"role":"assistant","content":"Привет \"мир\""}}]}"#;
    if json_message_content(json).as_deref() != Some("Привет \"мир\"") {
        return Err("chat content parse failed".into());
    }
    let mut chunked = Vec::new();
    for piece in body.chunks(7) {
        chunked.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
        chunked.extend_from_slice(piece);
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    let decoded = decode_chunked(&mut Cursor::new(chunked), Vec::new())?;
    if decoded != body {
        return Err("chunked body decode failed".into());
    }
    Ok(())
}

fn transcribe_file(path: &str) -> Result<(), String> {
    let models = load()?;
    let pcm = decode_file(path)?;
    let text = transcribe_pcm(&models, &default_lang(), &pcm)?;
    if !text.is_empty() {
        println!("{text}");
    }
    Ok(())
}

fn listen_mic() -> Result<(), String> {
    let models = load()?;
    let lang = default_lang();
    eprintln!("tinyasr: {lang}, en-ru-uk, listening on the default microphone");
    mic_loop(&models, &lang, None, |text, tty, stdout| {
        if tty {
            write!(stdout, "\r\x1b[2K").map_err(|e| e.to_string())?;
        }
        writeln!(stdout, "{text}").map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())
    })
}

fn chat_mic() -> Result<(), String> {
    let models = load()?;
    let lang = default_lang();
    let llama = env::var("LLAMA_URL").unwrap_or_else(|_| LLAMA_URL.into());
    let model = llama_model(&llama)?;
    eprintln!("tinyasr chat: {lang} -> {llama} ({model})");
    eprintln!("speak, then pause; replies come from the local model");
    let mut history = vec![ChatMsg {
        role: "system".into(),
        content: "Отвечай кратко на языке пользователя.".into(),
    }];
    let busy = Arc::new(AtomicBool::new(false));
    mic_loop(&models, &lang, Some(Arc::clone(&busy)), |text, tty, stdout| {
        if tty {
            write!(stdout, "\r\x1b[2K").map_err(|e| e.to_string())?;
        }
        writeln!(stdout, "> {text}").map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())?;
        history.push(ChatMsg {
            role: "user".into(),
            content: text.to_string(),
        });
        busy.store(true, Ordering::Relaxed);
        let reply = llama_chat(&llama, &model, &history);
        busy.store(false, Ordering::Relaxed);
        let reply = reply?;
        writeln!(stdout, "{reply}").map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())?;
        history.push(ChatMsg {
            role: "assistant".into(),
            content: reply,
        });
        if history.len() > 21 {
            history.drain(1..3);
        }
        Ok(())
    })
}

fn mic_loop(
    models: &Models,
    lang: &str,
    busy: Option<Arc<AtomicBool>>,
    mut on_commit: impl FnMut(&str, bool, &mut io::Stdout) -> Result<(), String>,
) -> Result<(), String> {
    let rx = spawn_capture(busy)?;
    let mut session = Session::new(models, lang, Options::default())?;
    let mut stdout = io::stdout();
    let tty = stdout.is_terminal();
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(pcm) => {
                let events = session.push(&pcm);
                handle_events(&events, tty, &mut stdout, &mut on_commit)?;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    handle_events(&session.finish(), tty, &mut stdout, &mut on_commit)?;
    if tty {
        println!();
    }
    Ok(())
}

fn handle_events(
    events: &[Event],
    tty: bool,
    stdout: &mut io::Stdout,
    on_commit: &mut impl FnMut(&str, bool, &mut io::Stdout) -> Result<(), String>,
) -> Result<(), String> {
    for event in events {
        match event {
            Event::Commit(words) | Event::Replace(words) => {
                let text = words_text(words);
                if !text.is_empty() {
                    on_commit(&text, tty, stdout)?;
                }
            }
            Event::Partial { open, tail } if tty => {
                let mut words = open.clone();
                words.extend(tail.iter().cloned());
                let text = words_text(&words);
                write!(stdout, "\r\x1b[2K{text}").map_err(|e| e.to_string())?;
                stdout.flush().map_err(|e| e.to_string())?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn pulse_socket() -> Option<String> {
    let server = env::var("PULSE_SERVER").ok()?;
    let path = server.strip_prefix("unix:")?;
    std::path::Path::new(path).exists().then(|| server)
}

fn capture() -> Result<impl Read, String> {
    let mut cmd = if pulse_socket().is_some() {
        let mut c = Command::new("parec");
        c.args(["--raw", "--format=float32le", "--rate=16000", "--channels=1", "--latency-msec=40"]);
        c
    } else {
        let mut c = Command::new("arecord");
        c.args(["-q", "-f", "FLOAT_LE", "-r", "16000", "-c", "1", "-t", "raw"]);
        c
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = cmd.spawn().map_err(|e| format!("start capture: {e}"))?;
    child.stdout.take().ok_or_else(|| "capture produced no stdout".into())
}

fn spawn_capture(busy: Option<Arc<AtomicBool>>) -> Result<mpsc::Receiver<Vec<f32>>, String> {
    let mut cap = capture()?;
    let (tx, rx) = mpsc::sync_channel(16);
    thread::spawn(move || {
        let mut buf = vec![0u8; 320 * 4];
        loop {
            match cap.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if n % 4 == 0 => {
                    if busy.as_ref().is_some_and(|b| b.load(Ordering::Relaxed)) {
                        continue;
                    }
                    let pcm = buf[..n]
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                        .collect();
                    if tx.send(pcm).is_err() {
                        break;
                    }
                }
                Ok(_) | Err(_) => break,
            }
        }
    });
    Ok(rx)
}

fn decode_file(path: &str) -> Result<Vec<f32>, String> {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i", path, "-ac", "1", "-ar", "16000", "-f", "f32le", "-"])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    pcm_from_ffmpeg(out)
}

fn decode_bytes(data: &[u8], filename: &str) -> Result<Vec<f32>, String> {
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("wav");
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = format!("/tmp/tinyasr-upload-{stamp}.{ext}");
    std::fs::write(&path, data).map_err(|e| format!("write upload: {e}"))?;
    let pcm = decode_file(&path);
    let _ = std::fs::remove_file(&path);
    pcm
}

fn pcm_from_ffmpeg(out: std::process::Output) -> Result<Vec<f32>, String> {
    if !out.status.success() {
        return Err(format!("ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    if out.stdout.len() % 4 != 0 {
        return Err("ffmpeg output is not float32".into());
    }
    Ok(out
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect())
}

fn serve() -> Result<(), String> {
    let models = Arc::new(Mutex::new(load()?));
    let bind = env::var("TINYASR_BIND").unwrap_or_else(|_| STT_BIND.into());
    let listener = TcpListener::bind(&bind).map_err(|e| format!("bind {bind}: {e}"))?;
    eprintln!("tinyasr stt: http://{bind}/v1/audio/transcriptions");
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let models = Arc::clone(&models);
                thread::spawn(move || {
                    if let Err(e) = handle_client(stream, &models) {
                        eprintln!("stt: {e}");
                    }
                });
            }
            Err(e) => eprintln!("stt accept: {e}"),
        }
    }
    Ok(())
}

fn handle_client(mut stream: TcpStream, models: &Mutex<Models>) -> Result<(), String> {
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(30))).ok();
    let req = read_http(&mut stream)?;
    let (status, body) = route(&req, models);
    write_http(&mut stream, status, &body)
}

struct HttpReq {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_http(stream: &mut TcpStream) -> Result<HttpReq, String> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("empty request".into());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = find_header_end(&buf) {
            break i;
        }
        if buf.len() > 64 * 1024 {
            return Err("headers too large".into());
        }
    };
    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_text.split("\r\n");
    let start = lines.next().ok_or("missing request line")?;
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let pending = buf[header_end + 4..].to_vec();
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.split(',').any(|part| part.trim().eq_ignore_ascii_case("chunked")));
    let body = if chunked {
        decode_chunked(stream, pending)?
    } else {
        let len: usize = headers
            .get("content-length")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if len > MAX_BODY {
            return Err("body too large".into());
        }
        let mut body = pending;
        while body.len() < len {
            let n = stream.read(&mut tmp).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(len);
        body
    };
    Ok(HttpReq { method, path, headers, body })
}

fn read_more(stream: &mut impl Read, buf: &mut Vec<u8>) -> Result<bool, String> {
    let mut tmp = [0u8; 4096];
    let n = stream.read(&mut tmp).map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(false);
    }
    buf.extend_from_slice(&tmp[..n]);
    Ok(true)
}

fn read_crlf_line(stream: &mut impl Read, buf: &mut Vec<u8>) -> Result<Vec<u8>, String> {
    loop {
        if let Some(i) = buf.windows(2).position(|w| w == b"\r\n") {
            let line = buf[..i].to_vec();
            buf.drain(..i + 2);
            return Ok(line);
        }
        if buf.len() > 64 * 1024 {
            return Err("chunk header too large".into());
        }
        if !read_more(stream, buf)? {
            return Err("truncated chunked body".into());
        }
    }
}

fn decode_chunked(stream: &mut impl Read, mut pending: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    loop {
        let line = read_crlf_line(stream, &mut pending)?;
        let size_text = line.split(|b| *b == b';').next().unwrap_or(&line);
        if size_text.is_empty() || !size_text.iter().all(u8::is_ascii_hexdigit) {
            return Err("bad chunk size".into());
        }
        let size_str = std::str::from_utf8(size_text).map_err(|_| "bad chunk size")?;
        let size = usize::from_str_radix(size_str, 16).map_err(|_| "bad chunk size")?;
        if size == 0 {
            loop {
                if read_crlf_line(stream, &mut pending)?.is_empty() {
                    return Ok(body);
                }
            }
        }
        if body.len().saturating_add(size) > MAX_BODY {
            return Err("body too large".into());
        }
        while pending.len() < size + 2 {
            if !read_more(stream, &mut pending)? {
                return Err("truncated chunked body".into());
            }
        }
        if pending.get(size..size + 2) != Some(b"\r\n") {
            return Err("bad chunk ending".into());
        }
        body.extend_from_slice(&pending[..size]);
        pending.drain(..size + 2);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn route(req: &HttpReq, models: &Mutex<Models>) -> (u16, String) {
    let path = req.path.split('?').next().unwrap_or(&req.path);
    match (req.method.as_str(), path) {
        ("GET", "/health") | ("GET", "/v1/health") => (200, "{\"status\":\"ok\"}".into()),
        ("GET", "/v1/models") => (
            200,
            "{\"object\":\"list\",\"data\":[{\"id\":\"tinyasr\",\"object\":\"model\"}]}".into(),
        ),
        ("POST", "/v1/audio/transcriptions") | ("POST", "/audio/transcriptions") => {
            match transcribe_request(req, models) {
                Ok(text) => (200, format!("{{\"text\":{}}}", json_escape(&text))),
                Err(e) => (400, format!("{{\"error\":{{\"message\":{}}}}}", json_escape(&e))),
            }
        }
        _ => (404, "{\"error\":{\"message\":\"not found\"}}".into()),
    }
}

fn transcribe_request(req: &HttpReq, models: &Mutex<Models>) -> Result<String, String> {
    let ctype = req.headers.get("content-type").cloned().unwrap_or_default();
    let (language, filename, data) = if ctype.starts_with("multipart/form-data") {
        let parts = parse_multipart(&ctype, &req.body)?;
        let file = file_part(&parts).ok_or("missing file")?;
        (field(&parts, "language"), file.filename.clone(), file.data.clone())
    } else if ctype.starts_with("application/json") {
        parse_json_audio(&req.body)?
    } else {
        return Err("expected multipart or json audio".into());
    };
    if data.is_empty() {
        return Err("empty audio".into());
    }
    let pcm = decode_bytes(&data, &filename)?;
    let guard = models.lock().map_err(|_| "model lock poisoned")?;
    let lang = resolve_lang(&guard, language.as_deref());
    transcribe_pcm(&guard, &lang, &pcm)
}

struct Part {
    name: String,
    filename: String,
    data: Vec<u8>,
}

fn parse_multipart(content_type: &str, body: &[u8]) -> Result<Vec<Part>, String> {
    let boundary = content_type
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("boundary="))
        .map(|s| s.trim_matches('"'))
        .ok_or("missing multipart boundary")?;
    let marker = format!("--{boundary}");
    let raw = body;
    let mut parts = Vec::new();
    for chunk in split_bytes(raw, marker.as_bytes()) {
        let chunk = chunk.strip_prefix(b"\r\n").unwrap_or(chunk);
        if chunk.is_empty() || chunk.starts_with(b"--") {
            continue;
        }
        let Some(sep) = find_header_end(chunk) else { continue };
        let headers = String::from_utf8_lossy(&chunk[..sep]);
        let mut data = chunk[sep + 4..].to_vec();
        if data.ends_with(b"\r\n") {
            data.truncate(data.len() - 2);
        }
        let mut name = String::new();
        let mut filename = String::new();
        for line in headers.split("\r\n") {
            if let Some(disp) = line.strip_prefix("Content-Disposition:") {
                for item in disp.split(';') {
                    let item = item.trim();
                    if let Some(v) = item.strip_prefix("name=") {
                        name = v.trim_matches('"').to_string();
                    }
                    if let Some(v) = item.strip_prefix("filename=") {
                        filename = v.trim_matches('"').to_string();
                    }
                }
            }
        }
        if !name.is_empty() {
            parts.push(Part { name, filename, data });
        }
    }
    Ok(parts)
}

fn split_bytes<'a>(hay: &'a [u8], needle: &[u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(i) = find_from(hay, needle, start) {
        if i > start {
            out.push(&hay[start..i]);
        }
        start = i + needle.len();
    }
    if start < hay.len() {
        out.push(&hay[start..]);
    }
    out
}

fn find_from(hay: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    hay[start..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + start)
}

fn field(parts: &[Part], name: &str) -> Option<String> {
    parts
        .iter()
        .find(|p| p.name == name)
        .map(|p| String::from_utf8_lossy(&p.data).trim().to_string())
}

fn file_part(parts: &[Part]) -> Option<&Part> {
    parts.iter().find(|p| p.name == "file" || !p.filename.is_empty())
}

fn parse_json_audio(body: &[u8]) -> Result<(Option<String>, String, Vec<u8>), String> {
    let text = String::from_utf8_lossy(body);
    let language = json_string_field(&text, "language");
    let format = json_nested_string(&text, "input_audio", "format").unwrap_or_else(|| "wav".into());
    let b64 = json_nested_string(&text, "input_audio", "data").ok_or("missing input_audio.data")?;
    let data = b64_decode(&b64)?;
    Ok((language, format!("audio.{format}"), data))
}

fn write_http(stream: &mut TcpStream, status: u16, body: &str) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).map_err(|e| e.to_string())
}

struct ChatMsg {
    role: String,
    content: String,
}

fn llama_model(base: &str) -> Result<String, String> {
    if let Ok(name) = env::var("LLAMA_MODEL") {
        if !name.is_empty() {
            return Ok(name);
        }
    }
    let body = http_json("GET", &format!("{}/models", base.trim_end_matches('/')), None)?;
    json_string_field(&body, "id").ok_or_else(|| format!("no model id from {base}"))
}

fn llama_chat(base: &str, model: &str, history: &[ChatMsg]) -> Result<String, String> {
    let mut messages = String::from("[");
    for (i, msg) in history.iter().enumerate() {
        if i > 0 {
            messages.push(',');
        }
        messages.push_str(&format!(
            "{{\"role\":{},\"content\":{}}}",
            json_escape(&msg.role),
            json_escape(&msg.content)
        ));
    }
    messages.push(']');
    let payload = format!(
        "{{\"model\":{},\"messages\":{messages},\"stream\":false}}",
        json_escape(model)
    );
    let body = http_json(
        "POST",
        &format!("{}/chat/completions", base.trim_end_matches('/')),
        Some(&payload),
    )?;
    json_message_content(&body).ok_or_else(|| format!("no reply content: {body}"))
}

fn http_json(method: &str, url: &str, body: Option<&str>) -> Result<String, String> {
    let url = url.strip_prefix("http://").ok_or("only http URLs are supported")?;
    let (hostport, path) = url.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((url, "/".into()));
    let (host, port) = hostport
        .rsplit_once(':')
        .map(|(h, p)| (h, p.parse::<u16>().unwrap_or(80)))
        .unwrap_or((hostport, 80));
    let mut stream = TcpStream::connect((host, port)).map_err(|e| format!("connect {hostport}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(120))).ok();
    let payload = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {hostport}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&resp);
    let (_, body) = text.split_once("\r\n\r\n").ok_or("bad HTTP response")?;
    if !text.starts_with("HTTP/1.1 200") && !text.starts_with("HTTP/1.0 200") {
        return Err(format!("HTTP error from {hostport}: {}", text.lines().next().unwrap_or("")));
    }
    Ok(body.to_string())
}

fn json_escape(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Ok(v) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(v) {
                        out.push(ch);
                    }
                }
            }
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

fn json_string_field(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut rest = json;
    while let Some(i) = rest.find(&pat) {
        let after = rest[i + pat.len()..].trim_start();
        if let Some(after) = after.strip_prefix(':') {
            let after = after.trim_start();
            if let Some(val) = parse_json_string(after) {
                return Some(val);
            }
        }
        rest = &rest[i + pat.len()..];
    }
    None
}

fn json_nested_string(json: &str, object: &str, key: &str) -> Option<String> {
    let pat = format!("\"{object}\"");
    let i = json.find(&pat)?;
    json_string_field(&json[i..], key)
}

fn json_message_content(json: &str) -> Option<String> {
    let i = json.find("\"message\"")?;
    json_string_field(&json[i..], "content")
}

fn parse_json_string(s: &str) -> Option<String> {
    let s = s.strip_prefix('"')?;
    let mut raw = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            raw.push('\\');
            let n = chars.next()?;
            raw.push(n);
            if n == 'u' {
                for _ in 0..4 {
                    raw.push(chars.next()?);
                }
            }
            continue;
        }
        if c == '"' {
            return Some(json_unescape(&raw));
        }
        raw.push(c);
    }
    None
}

fn b64_decode(s: &str) -> Result<Vec<u8>, String> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        let mut pad = 0;
        for (i, c) in chunk.iter().enumerate() {
            if *c == b'=' {
                pad += 1;
                continue;
            }
            n |= (val(*c).ok_or("invalid base64")? as u32) << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}
