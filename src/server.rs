use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::runtime::{Request, Runtime};

pub fn serve(runtime: Arc<Mutex<Runtime>>, bind_addr: &str) -> Result<(), String> {
    let listener = TcpListener::bind(bind_addr)
        .map_err(|err| format!("failed to bind '{bind_addr}': {err}"))?;

    for stream in listener.incoming() {
        let runtime = Arc::clone(&runtime);
        match stream {
            Ok(mut stream) => {
                thread::spawn(move || {
                    let mut buffer = [0_u8; 4096];
                    let Ok(size) = stream.read(&mut buffer) else {
                        return;
                    };
                    let request = String::from_utf8_lossy(&buffer[..size]);
                    let response = handle_request(&request, runtime);
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                });
            }
            Err(err) => eprintln!("connection error: {err}"),
        }
    }

    Ok(())
}

fn handle_request(request: &str, runtime: Arc<Mutex<Runtime>>) -> String {
    let Some(first_line) = request.lines().next() else {
        return response(400, "{\"error\":\"empty request\"}");
    };

    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");

    if method != "GET" {
        return response(405, "{\"error\":\"method not allowed\"}");
    }

    let (path, query) = split_target(target);
    match path {
        "/health" => response(200, "{\"status\":\"ok\"}"),
        "/cluster" => {
            let runtime = runtime.lock().expect("runtime mutex");
            response(200, &runtime.snapshot_json())
        }
        "/trace" => {
            let params = parse_query(query);
            let session_id = params
                .get("session_id")
                .cloned()
                .unwrap_or_else(|| "demo".to_string());
            let intent = params
                .get("intent")
                .cloned()
                .unwrap_or_else(|| "billing".to_string());
            let tokens = params
                .get("tokens")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(128);

            let request = Request {
                session_id,
                intent,
                tokens,
            };
            let mut runtime = runtime.lock().expect("runtime mutex");
            match runtime.simulate_request(&request) {
                Ok(trace) => response(
                    200,
                    &format!(
                        "{{\"trace\":\"{}\",\"cluster\":{}}}",
                        json_escape(&trace),
                        runtime.snapshot_json()
                    ),
                ),
                Err(err) => response(400, &format!("{{\"error\":\"{}\"}}", json_escape(&err))),
            }
        }
        _ => response(404, "{\"error\":\"not found\"}"),
    }
}

fn split_target(target: &str) -> (&str, &str) {
    target
        .split_once('?')
        .map(|(path, query)| (path, query))
        .unwrap_or((target, ""))
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut params = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        params.insert(key.to_string(), value.to_string());
    }
    params
}

fn response(status: u16, body: &str) -> String {
    let status_text = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Internal Server Error",
    };
    format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        status_text,
        body.len(),
        body
    )
}

fn json_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}
