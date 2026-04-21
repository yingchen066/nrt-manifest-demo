mod manifest;
mod runtime;
mod server;

use std::env;
use std::fs;
use std::path::Path;
use std::process;
use std::sync::{Arc, Mutex};

use manifest::Manifest;
use runtime::{Request, Runtime};

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        print_usage(&args[0]);
        return Ok(());
    }

    let command = args[1].as_str();
    let manifest_path = &args[2];
    let manifest = load_manifest(manifest_path)?;

    match command {
        "plan" => {
            let runtime = Runtime::from_manifest(manifest);
            println!("{}", runtime.describe_cluster());
        }
        "simulate" => {
            let mut runtime = Runtime::from_manifest(manifest);
            let requests = if args.len() >= 4 {
                load_requests(&args[3])?
            } else {
                default_requests()
            };

            println!("{}", runtime.describe_cluster());
            for request in requests {
                println!();
                println!("{}", runtime.simulate_request(&request)?);
            }
            println!();
            println!("{}", runtime.describe_runtime_state());
        }
        "serve" => {
            let runtime = Arc::new(Mutex::new(Runtime::from_manifest(manifest)));
            let bind_addr = args
                .get(3)
                .cloned()
                .unwrap_or_else(|| "127.0.0.1:8787".to_string());
            println!(
                "NRT manifest demo listening on http://{bind_addr}  (GET /health, /cluster, /trace?session_id=s1&intent=billing&tokens=128)"
            );
            server::serve(runtime, &bind_addr)?;
        }
        _ => print_usage(&args[0]),
    }

    Ok(())
}

fn load_manifest(path: &str) -> Result<Manifest, String> {
    let content = fs::read_to_string(path)
        .map_err(|err| format!("failed to read manifest '{}': {err}", path))?;
    manifest::parse_manifest(&content)
}

fn load_requests(path: &str) -> Result<Vec<Request>, String> {
    let content = fs::read_to_string(path)
        .map_err(|err| format!("failed to read traffic file '{}': {err}", path))?;

    let mut requests = Vec::new();
    for (index, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(',').map(|part| part.trim()).collect();
        if parts.len() != 3 {
            return Err(format!(
                "invalid request on line {}: expected 'session_id,intent,tokens'",
                index + 1
            ));
        }
        let tokens = parts[2]
            .parse::<u32>()
            .map_err(|_| format!("invalid tokens value '{}' on line {}", parts[2], index + 1))?;
        requests.push(Request {
            session_id: parts[0].to_string(),
            intent: parts[1].to_string(),
            tokens,
        });
    }
    Ok(requests)
}

fn default_requests() -> Vec<Request> {
    vec![
        Request::new("s1", "billing", 128),
        Request::new("s2", "technical", 96),
        Request::new("s3", "legal", 64),
        Request::new("s1", "billing", 80),
        Request::new("s4", "technical", 72),
        Request::new("s5", "legal", 120),
    ]
}

fn print_usage(bin: &str) {
    let name = Path::new(bin)
        .file_name()
        .and_then(|item| item.to_str())
        .unwrap_or(bin);
    println!("Usage:");
    println!("  {name} plan <manifest-path>");
    println!("  {name} simulate <manifest-path> [traffic-file]");
    println!("  {name} serve <manifest-path> [bind-addr]");
}
