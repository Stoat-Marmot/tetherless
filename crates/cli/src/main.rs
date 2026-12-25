use std::{path::PathBuf, process::ExitCode};

use tetherless_client::{Engine, Node};
use tetherless_net::Relays;
use tokio::io::{BufReader, stdin, stdout};

const USAGE: &str = "Usage: tetherless [--profile FOLDER] [--passphrase]";

struct Options {
    profile: Option<PathBuf>,
    passphrase: bool,
}

fn options() -> Option<Options> {
    let mut found = Options {
        profile: std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Tetherless")),
        passphrase: false,
    };
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str()? {
            "--profile" => found.profile = Some(args.next()?.into()),
            "--passphrase" => found.passphrase = true,
            _ => return None,
        }
    }
    Some(found)
}

#[tokio::main]
async fn main() -> ExitCode {
    let Some(Options {
        profile: Some(profile),
        passphrase,
    }) = options()
    else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    match run(profile, passphrase).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(profile: PathBuf, passphrase: bool) -> Result<(), Box<dyn std::error::Error>> {
    let passphrase = match passphrase {
        true => Some(rpassword::prompt_password("Passphrase: ")?),
        false => None,
    };
    let engine = Engine::open(&profile, passphrase.as_deref())?;
    drop(passphrase);
    println!("Experimental and not audited. Do not rely on it for sensitive conversations.");
    println!("Connecting to a relay. Until then you can read history and write messages.");
    let node = Node::start(engine, Relays::Public).await?;
    tetherless_cli::run(&node, BufReader::new(stdin()), stdout()).await?;
    node.stop().await;
    Ok(())
}
