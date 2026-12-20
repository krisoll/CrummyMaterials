//! Headless CrummyMaterials server binary.

use std::env;

use crummy_server::{run_cli, Paths, DEFAULT_PORT};

fn print_usage() {
    println!(
        "CrummyMaterials {}\n\nUsage: crummy-server [--port <port>] [--no-open]\n\n  --port <port>   Local port to bind on 127.0.0.1 (default {DEFAULT_PORT}, env CRUMMY_PORT)\n  --no-open       Do not open the default browser\n  --help          Show this help",
        crummy_server::VERSION
    );
}

#[tokio::main]
async fn main() {
    let mut port: u16 = env::var("CRUMMY_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let mut open_browser = true;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" | "-p" => {
                let Some(value) = args.next() else {
                    eprintln!("--port requires a value");
                    std::process::exit(2);
                };
                match value.parse::<u16>() {
                    Ok(p) => port = p,
                    Err(_) => {
                        eprintln!("Invalid port: {value}");
                        std::process::exit(2);
                    }
                }
            }
            "--no-open" => open_browser = false,
            "--help" | "-h" => {
                print_usage();
                return;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                print_usage();
                std::process::exit(2);
            }
        }
    }

    let paths = Paths::discover();
    eprintln!(
        "CrummyMaterials {} (Rust server) | outputs: {} | models: {}",
        crummy_server::VERSION,
        paths.output_dir.display(),
        paths.model_dir.display()
    );
    if !open_browser {
        println!("Starting CrummyMaterials at http://127.0.0.1:{port} (Ctrl+C to stop)");
    }
    if let Err(err) = run_cli(paths, port, open_browser).await {
        eprintln!("Server error: {err}");
        std::process::exit(1);
    }
}
