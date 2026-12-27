//! Runs the account server with what the environment says; see `docs/account-server.md`.

use std::path::PathBuf;

use zerux_connect::{Google, Options, forget, start};

fn setting(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("{name} is not set"))
}

fn options() -> Result<Options, String> {
    let google = PathBuf::from(setting("GOOGLE_OAUTH_FILE")?);
    let google = std::fs::read_to_string(&google).map_err(|error| format!("{}: {error}", google.display()))?;
    let allowed: Vec<String> = setting("ALLOWED_EMAILS")?.split(',').map(|email| email.trim().to_owned()).filter(|email| !email.is_empty()).collect();
    if allowed.is_empty() {
        return Err("ALLOWED_EMAILS names nobody".into());
    }
    Ok(Options {
        url: setting("PUBLIC_URL")?.parse().map_err(|error| format!("PUBLIC_URL: {error}"))?,
        listen: setting("LISTEN")?.parse().map_err(|error| format!("LISTEN: {error}"))?,
        data_dir: setting("DATA_DIR")?.into(),
        google: Google::read(&google)?,
        allowed,
        certificates: std::env::var_os("CERTIFICATES_DIR").map(PathBuf::from),
    })
}

#[tokio::main]
async fn main() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            let address = start(options()?).await.map_err(|error| error.to_string())?;
            println!("listening on {address}");
            std::future::pending().await
        }
        ["forget", email] => {
            let count = forget(&PathBuf::from(setting("DATA_DIR")?), email).map_err(|error| error.to_string())?;
            println!("{count} computers forgotten");
            Ok(())
        }
        _ => Err("usage: zerux-connect [forget <email>]".into()),
    }
}
