use std::{env, error::Error, net::SocketAddr};

use axum::{Router, response::Html, routing::get};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    match (args.next().as_deref(), args.next()) {
        (Some("--help" | "-h"), None) => {
            println!(
                "NEXUS HUB\nUsage: nexus-hub [serve]\nNEXUS_LISTEN: IP and port (default: 127.0.0.1:8080)"
            );
            return Ok(());
        }
        (None | Some("serve"), None) => {}
        _ => return Err("Usage: nexus-hub [serve | --help]".into()),
    }

    let address: SocketAddr = match env::var("NEXUS_LISTEN") {
        Ok(value) => value
            .parse()
            .map_err(|error| format!("Invalid NEXUS_LISTEN address {value:?}: {error}"))?,
        Err(env::VarError::NotPresent) => SocketAddr::from(([127, 0, 0, 1], 8080)),
        Err(error) => return Err(error.into()),
    };

    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("Could not listen on {address}: {error}"))?;
    let app = Router::new().route("/", get(|| async { Html("") }));
    println!("NEXUS HUB listening on http://{}", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = terminate.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
