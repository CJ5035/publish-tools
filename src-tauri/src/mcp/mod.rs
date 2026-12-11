pub mod audit;
pub mod bridge;
pub mod db;
pub mod handler;
pub mod manager;
pub mod queue;
pub mod types;

use crate::mcp::audit::AuditLogger;
use crate::mcp::handler::McpHandler;
use crate::test_environment::mcp_handler::TestEnvHandler;
use axum::{extract::{Request, State}, http::{header, StatusCode}, middleware::{self, Next}, response::{IntoResponse, Response}, Router};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager,
    StreamableHttpServerConfig,
    StreamableHttpService,
};
use std::sync::Arc;
use std::sync::{Mutex, RwLock};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

#[derive(Default)]
struct EndpointSlot(RwLock<Option<Endpoint>>);

impl EndpointSlot {
    fn active(&self) -> bool {
        self.0.read().is_ok_and(|slot| slot.is_some())
    }

    fn install(&self, endpoint: Endpoint) {
        if let Ok(mut slot) = self.0.write() { *slot = Some(endpoint); }
    }

    fn remove(&self) {
        let endpoint = self.0.write().ok().and_then(|mut slot| slot.take());
        if let Some(endpoint) = endpoint { endpoint.cancel.cancel(); }
    }
}

#[derive(Default)]
struct Endpoints {
    publish: EndpointSlot,
    test: EndpointSlot,
}

struct Endpoint {
    router: Router,
    cancel: CancellationToken,
}

impl Drop for Endpoint {
    fn drop(&mut self) { self.cancel.cancel(); }
}

async fn forward(slot: &EndpointSlot, request: Request) -> Response {
    let router = slot.0.read().ok().and_then(|slot| slot.as_ref().map(|endpoint| endpoint.router.clone()));
    match router {
        Some(router) => match router.oneshot(request).await { Ok(response) => response, Err(never) => match never {} },
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve(listener: tokio::net::TcpListener, endpoints: Arc<Endpoints>, shutdown: CancellationToken) -> std::io::Result<()> {
    let router = Router::new()
        .nest("/mcp", Router::new().fallback(|State(endpoints): State<Arc<Endpoints>>, request: Request| async move { forward(&endpoints.publish, request).await }))
        .nest("/test-mcp", Router::new().fallback(|State(endpoints): State<Arc<Endpoints>>, request: Request| async move { forward(&endpoints.test, request).await }))
        .with_state(endpoints);
    axum::serve(listener, router).with_graceful_shutdown(shutdown.cancelled_owned()).await
}

fn publish_endpoint(app_handle: tauri::AppHandle) -> Endpoint {
    // 初始化审计日志记录器
    let audit_logger = match AuditLogger::new(&app_handle) {
        Ok(logger) => {
            println!("[mcp] 审计日志已初始化");
            Some(Arc::new(Mutex::new(logger)))
        }
        Err(e) => {
            eprintln!("[mcp] 审计日志初始化失败: {e}，将不记录审计日志");
            None
        }
    };

    let config = StreamableHttpServerConfig::default();
    let cancel = config.cancellation_token.clone();
    let service = StreamableHttpService::<McpHandler, LocalSessionManager>::new(
        move || Ok(McpHandler::new(app_handle.clone(), audit_logger.clone())),
        Default::default(),
        config,
    );
    Endpoint { router: Router::new().fallback_service(service), cancel }
}

fn test_endpoint(app: tauri::AppHandle, port: u16, token: String) -> Endpoint {
    let origins = [format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}")];
    let config = StreamableHttpServerConfig::default().with_allowed_origins(origins);
    let cancel = config.cancellation_token.clone();
    let service = StreamableHttpService::<TestEnvHandler, LocalSessionManager>::new(
        move || Ok(TestEnvHandler::new(app.clone())), Default::default(), config,
    );
    Endpoint {
        router: Router::new().fallback_service(service).layer(middleware::from_fn_with_state(Arc::<str>::from(token), authorize_test)),
        cancel,
    }
}

async fn authorize_test(State(token): State<Arc<str>>, request: Request, next: Next) -> Response {
    let mut headers = request.headers().get_all(header::AUTHORIZATION).iter();
    let authorized = headers.next().and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .is_some_and(|(scheme, value)| scheme.eq_ignore_ascii_case("Bearer") && bool::from(value.as_bytes().ct_eq(token.as_bytes())));
    if !authorized || headers.next().is_some() {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response();
    }
    next.run(request).await
}
