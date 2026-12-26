//! Standalone CLI binary for the **Mr.Arch** Teamwork Collaborative BIM Server:
//! `mrarch-server --bind 0.0.0.0:7878 --data-dir ./teamwork-data`

use mrarch_server::TeamworkServer;
use std::path::PathBuf;
use std::process;

fn print_usage() {
    println!(
        "mrarch-server {} — Teamwork Collaborative BIM HTTP/JSON Server (Mist Architect)\n\n\
         USAGE:\n    \
             mrarch-server [--bind <ADDR:PORT>] [--data-dir <PATH>]\n\n\
         OPTIONS:\n    \
             -b, --bind <ADDR:PORT>    Bind address (default: 0.0.0.0:7878)\n    \
             -d, --data-dir <PATH>     Project persistence directory (default: ./teamwork-data)\n    \
             -h, --help                Print help information\n    \
             -V, --version             Print version",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    let mut bind_addr = String::from("0.0.0.0:7878");
    let mut data_dir = PathBuf::from("./teamwork-data");

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return;
            }
            "-V" | "--version" => {
                println!("mrarch-server {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-b" | "--bind" => {
                let Some(v) = args.next() else {
                    eprintln!("Error: missing value for {arg}");
                    process::exit(2);
                };
                bind_addr = v;
            }
            "-d" | "--data-dir" => {
                let Some(v) = args.next() else {
                    eprintln!("Error: missing value for {arg}");
                    process::exit(2);
                };
                data_dir = PathBuf::from(v);
            }
            other => {
                if let Some(v) = other.strip_prefix("--bind=") {
                    bind_addr = v.to_string();
                } else if let Some(v) = other.strip_prefix("--data-dir=") {
                    data_dir = PathBuf::from(v);
                } else {
                    eprintln!("Error: unknown argument '{other}'");
                    print_usage();
                    process::exit(2);
                }
            }
        }
    }

    match TeamworkServer::bind(&bind_addr, &data_dir) {
        Ok(server) => {
            println!(
                "Mr.Arch Teamwork Server listening on http://{} (data-dir: {})",
                server.addr(),
                server.data_dir().display()
            );
            server.wait();
        }
        Err(err) => {
            eprintln!("Failed to start mrarch-server on {bind_addr}: {err}");
            process::exit(1);
        }
    }
}
