//! The local listening screen: plays presented renders and stores what the
//! person marks. It offers no editing; music changes stay with the agent.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::header::{HOST, ORIGIN};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::middleware::{Next, from_fn};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;
use tower_http::services::ServeFile;

use crate::review::Mark;
use crate::service::{Service, Status, ToolResponse};
use crate::store::{Store, sha256_hex};

const PAGE: &str = include_str!("review_page.html");
/// Written while a standalone screen runs, so other processes can link to it.
pub const SERVER_FILE: &str = "review-server.json";

pub type SharedService = Arc<Mutex<Service>>;

/// Locks the shared service. After a panic under the lock, it drops what that
/// work left behind so later calls and the listening screen keep working.
pub fn lock_service(service: &SharedService) -> MutexGuard<'_, Service> {
    service.lock().unwrap_or_else(|poisoned| {
        service.clear_poison();
        let mut guard = poisoned.into_inner();
        guard.recover();
        guard
    })
}

#[derive(Deserialize)]
struct DraftBody {
    draft_version: Option<String>,
    #[serde(default)]
    marks: Vec<Mark>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct DeliverBody {
    delivery_id: String,
    draft_version: Option<String>,
}

async fn with_service<T: Send + 'static>(
    service: SharedService,
    work: impl FnOnce(&mut Service) -> T + Send + 'static,
) -> T {
    tokio::task::spawn_blocking(move || work(&mut lock_service(&service)))
        .await
        .expect("service task")
}

fn reply(response: ToolResponse) -> Response {
    let code = match response.status {
        Status::Ok => StatusCode::OK,
        Status::Blocked => StatusCode::UNPROCESSABLE_ENTITY,
        Status::Error => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (code, Json(response)).into_response()
}

/// Text that tells a workspace's own listening screen from another program
/// that took over its port.
fn identity(workspace: &Path) -> String {
    let directory = Store::directory_for(workspace);
    let directory = std::fs::canonicalize(&directory).unwrap_or(directory);
    format!(
        "tunemend {}",
        sha256_hex(directory.to_string_lossy().as_bytes())
    )
}

/// Whether a request was addressed to this machine and, when a page sent it,
/// came from this screen. A website whose name was pointed at 127.0.0.1
/// fails the first check, and any other page the second.
fn from_this_screen(headers: &HeaderMap) -> bool {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let Some(host) = text(HOST) else {
        return false;
    };
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    let local = matches!(name, "127.0.0.1" | "localhost" | "[::1]");
    local
        && match headers.get(ORIGIN) {
            None => true,
            Some(_) => text(ORIGIN) == Some(&format!("http://{host}")),
        }
}

async fn local_only(request: Request<axum::body::Body>, next: Next) -> Response {
    if from_this_screen(request.headers()) {
        next.run(request).await
    } else {
        (
            StatusCode::FORBIDDEN,
            "the listening screen answers only its own page on this computer",
        )
            .into_response()
    }
}

pub fn router(service: SharedService) -> Router {
    let identity = identity(lock_service(&service).workspace());
    Router::new()
        .route("/health", get(move || async move { identity }))
        .route(
            "/review/{project}/{presentation}",
            get(|| async { Html(PAGE) }),
        )
        .route(
            "/api/review/{project}/{presentation}",
            get(
                |State(service): State<SharedService>,
                 UrlPath((project, presentation)): UrlPath<(String, String)>| async move {
                    with_service(service, move |s| {
                        match s.screen_state(&project, &presentation) {
                            Ok(state) => Json(state).into_response(),
                            Err(response) => reply(response),
                        }
                    })
                    .await
                },
            ),
        )
        .route(
            "/api/review/{project}/{presentation}/draft",
            axum::routing::put(
                |State(service): State<SharedService>,
                 UrlPath((project, presentation)): UrlPath<(String, String)>,
                 Json(body): Json<DraftBody>| async move {
                    reply(
                        with_service(service, move |s| {
                            s.save_draft_if_current(
                                &project,
                                &presentation,
                                body.marks,
                                body.text,
                                body.draft_version.as_deref(),
                            )
                        })
                        .await,
                    )
                },
            ),
        )
        .route(
            "/api/review/{project}/{presentation}/deliver",
            axum::routing::post(
                |State(service): State<SharedService>,
                 UrlPath((project, presentation)): UrlPath<(String, String)>,
                 Json(body): Json<DeliverBody>| async move {
                    reply(
                        with_service(service, move |s| {
                            s.deliver_draft_if_current(
                                &project,
                                &presentation,
                                &body.delivery_id,
                                body.draft_version.as_deref(),
                            )
                        })
                        .await,
                    )
                },
            ),
        )
        .route(
            "/audio/{object}",
            get(
                |State(service): State<SharedService>,
                 UrlPath(object): UrlPath<String>,
                 request: Request<axum::body::Body>| async move {
                    let path = with_service(service, move |s| s.object_file(&object)).await;
                    match path {
                        // ServeFile answers range requests, which audio seeking needs.
                        Some(path) => match tower::ServiceExt::oneshot(
                            ServeFile::new_with_mime(path, &"audio/wav".parse().unwrap()),
                            request,
                        )
                        .await
                        {
                            Ok(response) => response.into_response(),
                            Err(never) => match never {},
                        },
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            ),
        )
        .layer(from_fn(local_only))
        .with_state(service)
}

/// Binds to `127.0.0.1:port` (0 picks a free port) and serves in the
/// background. Returns the base URL.
pub async fn start(service: SharedService, port: u16) -> std::io::Result<String> {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).await?;
    let address = listener.local_addr()?;
    let app = router(service);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(format!("http://{address}"))
}

/// URL of a standalone screen started for this workspace, if that screen
/// still answers there.
pub fn running_server_url(workspace: &Path) -> Option<String> {
    let text = std::fs::read_to_string(Store::directory_for(workspace).join(SERVER_FILE)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let url = value.get("url")?.as_str()?.to_owned();
    let address: SocketAddr = url.trim_start_matches("http://").parse().ok()?;
    let wait = Duration::from_millis(300);
    let mut stream = TcpStream::connect_timeout(&address, wait).ok()?;
    stream.set_read_timeout(Some(wait)).ok()?;
    stream.set_write_timeout(Some(wait)).ok()?;
    write!(
        stream,
        "GET /health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut answer = String::new();
    stream.take(4096).read_to_string(&mut answer).ok()?;
    answer.ends_with(&identity(workspace)).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_screen_is_answered() {
        let headers = |host: &str, origin: Option<&str>| {
            let mut headers = HeaderMap::new();
            headers.insert(HOST, host.parse().unwrap());
            if let Some(origin) = origin {
                headers.insert(ORIGIN, origin.parse().unwrap());
            }
            from_this_screen(&headers)
        };
        assert!(headers("127.0.0.1:4100", None));
        assert!(headers("localhost:4100", Some("http://localhost:4100")));
        assert!(headers("[::1]:4100", None));
        assert!(!headers("attacker.example:4100", None));
        assert!(!headers("127.0.0.1.attacker.example", None));
        assert!(!headers("127.0.0.1:4100", Some("http://attacker.example")));
        assert!(!headers("127.0.0.1:4100", Some("http://127.0.0.1:9000")));
        assert!(!headers("127.0.0.1:4100", Some("null")));
        assert!(!from_this_screen(&HeaderMap::new()));
    }

    #[test]
    fn a_panic_under_the_lock_does_not_block_later_calls() {
        let service: SharedService = Arc::new(Mutex::new(Service::new(std::env::temp_dir())));
        let held = service.clone();
        let stopped = std::thread::spawn(move || {
            let _guard = lock_service(&held);
            panic!("work under the lock");
        });
        assert!(stopped.join().is_err());
        assert!(service.is_poisoned());
        let response = lock_service(&service).call("get_capabilities", serde_json::json!({}));
        assert_eq!(response.status, Status::Ok);
        assert!(!service.is_poisoned());
    }
}
