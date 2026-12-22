use synapse_server::{Config, tokens};
use tracing_subscriber::EnvFilter;

/// `synapse-server hash-token`: reads a token from stdin (so it stays out of the shell history
/// and the process list) and prints its hash for the tokens file.
fn hash_token() -> Result<(), String> {
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    println!("{}", tokens::hash_token(line.trim())?.to_hex());
    Ok(())
}

#[tokio::main]
async fn main() {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("hash-token") => {
            if let Err(e) = hash_token() {
                eprintln!("{e}");
                std::process::exit(2);
            }
            return;
        }
        Some(other) => {
            eprintln!("unknown command {other:?}; usage: synapse-server [hash-token]");
            std::process::exit(2);
        }
    }
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    if std::env::var("SYNAPSE_LOG_FORMAT").is_ok_and(|v| v.eq_ignore_ascii_case("json")) {
        builder.json().init();
    } else {
        builder.init();
    }
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("configuration error: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = synapse_server::serve(cfg).await {
        tracing::error!("server error: {e}");
        std::process::exit(1);
    }
}
