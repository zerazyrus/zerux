//! Runs the server alone, for checking the UI in a browser:
//! `cargo run -p zerux-server --example serve -- [data dir] [ui dir]` then open the printed URL.

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    zerux_server::run_speech_worker_if_asked();
    serve()
}

#[tokio::main]
async fn serve() -> std::io::Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let data_dir = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("zerux-dev"));
    let server = zerux_server::start(zerux_server::Options {
        ui_dir: std::env::args().nth(2).map(PathBuf::from).unwrap_or_else(|| root.join("ui/apps/web/dist")),
        data_dir,
        cwd: std::env::current_dir()?,
        tools_dir: None,
        downloads_url: None,
        echo: true,
        tailscale: std::env::var_os("ZERUX_TAILSCALE").map(PathBuf::from),
        ssh: std::env::var_os("ZERUX_SSH").map(PathBuf::from),
        speech_worker: None,
    })
    .await?;
    println!("{}", server.pairing_url());
    tokio::signal::ctrl_c().await
}
