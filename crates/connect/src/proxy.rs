//! Passes the requests for a computer's own host name through its tunnel.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, COOKIE, HOST, UPGRADE};
use axum::http::{HeaderValue, StatusCode, Uri, Version};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hyper_util::rt::TokioIo;

use crate::{Service, lock};

/// Tries again by itself.
const AWAY: &str = r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta http-equiv="refresh" content="3"><title>Zerux</title><body style="font:17px system-ui;color-scheme:light dark;text-align:center;padding:30vh 24px 0"><h2>Your computer does not answer</h2><p>Check that it is awake and online and that Zerux is open there. This page tries again by itself.</p>"#;

fn away() -> Response {
    (StatusCode::BAD_GATEWAY, [(CONTENT_TYPE, "text/html"), (CACHE_CONTROL, "no-store")], AWAY).into_response()
}

pub async fn other_names(State(service): State<Arc<Service>>, request: Request, next: Next) -> Response {
    let host = request.headers().get(HOST).and_then(|value| value.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    let name = host.rsplit_once(':').map_or(host.as_str(), |(name, _)| name);
    if name == service.domain || request.uri().path().starts_with("/.well-known/acme-challenge/") {
        return next.run(request).await;
    }
    let Some(label) = name.strip_suffix(&service.domain).and_then(|name| name.strip_suffix('.')) else { return StatusCode::MISDIRECTED_REQUEST.into_response() };
    // Zerux offers both only on the computer itself.
    if request.uri().path() == "/mcp" || request.uri().path().starts_with("/api/hooks/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let handle = match service.store.by_label(label) {
        Ok(Some(computer)) if service.may_sign_in(&computer.email) => lock(&service.links).get(&computer.id).map(|link| link.handle.clone()),
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            eprintln!("store: {error}");
            None
        }
    };
    let Some(handle) = handle else { return away() };
    match pass(&handle, request).await {
        Ok(response) => response,
        Err(error) => {
            eprintln!("{label}: {error}");
            away()
        }
    }
}

/// Only Zerux's own cookies: a browser also sends those of the domain above, meant for other sites.
fn own_cookies(cookies: &HeaderValue) -> Option<HeaderValue> {
    let own: Vec<&str> = cookies.to_str().ok()?.split(';').map(str::trim).filter(|cookie| cookie.starts_with("zerux_session=")).collect();
    HeaderValue::from_str(&own.join("; ")).ok().filter(|own| !own.is_empty())
}

async fn pass(handle: &zerux_tunnel::Handle, mut request: Request) -> Result<Response, Box<dyn std::error::Error + Send + Sync>> {
    let stream = handle.open().await?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(connection.with_upgrades());

    let path = request.uri().path_and_query().map_or("/", |path| path.as_str());
    *request.uri_mut() = path.parse::<Uri>()?;
    *request.version_mut() = Version::HTTP_11;
    let cookies: Vec<HeaderValue> = request.headers().get_all(COOKIE).iter().filter_map(own_cookies).collect();
    request.headers_mut().remove(COOKIE);
    for cookie in cookies {
        request.headers_mut().append(COOKIE, cookie);
    }
    let here = request.headers().contains_key(UPGRADE).then(|| hyper::upgrade::on(&mut request));
    let mut response = sender.send_request(request).await?;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        let there = hyper::upgrade::on(&mut response);
        if let Some(here) = here {
            tokio::spawn(async move {
                if let (Ok(here), Ok(there)) = tokio::join!(here, there) {
                    let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(here), &mut TokioIo::new(there)).await;
                }
            });
        }
    }
    Ok(response.map(Body::new))
}
