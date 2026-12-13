use super::{publish_endpoint, serve, test_endpoint, Endpoints};
use crate::{config, test_environment::read_mcp_token};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::Emitter;
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

enum Change {
    Config(config::AppConfig),
    Stop(tokio::sync::oneshot::Sender<()>),
}
static CHANGES: Mutex<Option<mpsc::UnboundedSender<Change>>> = Mutex::new(None);
static TASK: Mutex<Option<tauri::async_runtime::JoinHandle<()>>> = Mutex::new(None);
static STATUS: Mutex<Option<EndpointSettings>> = Mutex::new(None);

#[derive(Clone, PartialEq, Serialize)]
pub struct EndpointState {
    enabled: bool,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

impl EndpointState {
    fn new(enabled: bool, status: &'static str, message: Option<String>) -> Self {
        Self {
            enabled,
            status,
            message,
        }
    }

    fn waiting(enabled: bool) -> Self {
        Self::new(enabled, if enabled { "unknown" } else { "disabled" }, None)
    }
}

#[derive(Clone, PartialEq, Serialize)]
pub struct EndpointSettings {
    pub port: u16,
    publish: EndpointState,
    pub test: EndpointState,
}

impl EndpointSettings {
    fn waiting(cfg: &config::AppConfig) -> Self {
        Self {
            port: cfg.mcp.mcp_port,
            publish: EndpointState::waiting(cfg.mcp.mcp_enabled),
            test: EndpointState::waiting(cfg.test_env_mcp_enabled),
        }
    }
}

pub fn endpoints(app: &tauri::AppHandle) -> EndpointSettings {
    let mut desired = EndpointSettings::waiting(&config::load(app));
    if let Some(actual) = STATUS
        .lock()
        .ok()
        .and_then(|status| status.clone())
        .filter(|actual| desired.port == actual.port)
    {
        if desired.publish.enabled == actual.publish.enabled {
            desired.publish = actual.publish;
        }
        if desired.test.enabled == actual.test.enabled {
            desired.test = actual.test;
        }
    }
    desired
}

fn update_status(app: &tauri::AppHandle, status: EndpointSettings) {
    let mut previous = STATUS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if previous.as_ref() == Some(&status) {
        return;
    }
    *previous = Some(status.clone());
    drop(previous);
    config::set_mcp_status(status.publish.status);
    let _ = app.emit(
        "mcp-status",
        serde_json::json!({
            "status": status.publish.status, "port": status.port, "message": status.publish.message
        }),
    );
    let _ = app.emit("test-env-mcp-status", status.test);
}

struct Listener {
    port: u16,
    endpoints: Arc<Endpoints>,
    shutdown: CancellationToken,
    task: JoinHandle<std::io::Result<()>>,
}

impl Listener {
    async fn bind(port: u16) -> std::io::Result<Self> {
        if port == 0 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let socket = TcpListener::bind(("127.0.0.1", port)).await?;
        let endpoints = Arc::new(Endpoints::default());
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(serve(socket, endpoints.clone(), shutdown.clone()));
        Ok(Self {
            port,
            endpoints,
            shutdown,
            task,
        })
    }

    async fn stop(mut self) {
        self.endpoints.publish.remove();
        self.endpoints.test.remove();
        self.shutdown.cancel();
        if tokio::time::timeout(Duration::from_secs(1), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = self.task.await;
        }
    }
}

async fn reconcile(
    app: &tauri::AppHandle,
    running: &mut Option<Listener>,
    cfg: &config::AppConfig,
) {
    let mut status = EndpointSettings::waiting(cfg);
    let publish = cfg.mcp.mcp_enabled;
    let test = cfg.test_env_mcp_enabled;
    if running
        .as_ref()
        .is_some_and(|listener| listener.port != status.port || (!publish && !test))
    {
        update_status(app, status.clone());
        if let Some(listener) = running.take() {
            listener.stop().await;
        }
    }

    let active_test = running
        .as_ref()
        .is_some_and(|listener| listener.endpoints.test.active());
    let token = if test && !active_test {
        match read_mcp_token() {
            Ok(token) => Some(token),
            Err(error) => {
                status.test = EndpointState::new(true, "error", Some(error.message));
                None
            }
        }
    } else {
        None
    };

    if running.is_none() && (publish || token.is_some()) {
        match Listener::bind(status.port).await {
            Ok(listener) => *running = Some(listener),
            Err(_) => {
                let message = format!("无法绑定本机 MCP 端口 {}", status.port);
                eprintln!("[mcp] {message}");
                if publish {
                    status.publish = EndpointState::new(true, "error", Some(message.clone()));
                }
                if token.is_some() {
                    status.test = EndpointState::new(true, "error", Some(message));
                }
                update_status(app, status);
                return;
            }
        }
    }

    if let Some(listener) = running.as_ref() {
        if publish {
            if !listener.endpoints.publish.active() {
                listener
                    .endpoints
                    .publish
                    .install(publish_endpoint(app.clone()));
            }
            status.publish = EndpointState::new(true, "ok", None);
        } else {
            listener.endpoints.publish.remove();
        }
        if test {
            if let Some(token) = token {
                listener
                    .endpoints
                    .test
                    .install(test_endpoint(app.clone(), status.port, token));
            }
            if listener.endpoints.test.active() {
                status.test = EndpointState::new(true, "ok", None);
            }
        } else {
            listener.endpoints.test.remove();
        }
        if !listener.endpoints.publish.active() && !listener.endpoints.test.active() {
            if let Some(listener) = running.take() {
                listener.stop().await;
            }
        }
    }
    update_status(app, status);
}

async fn manager_loop(
    app: tauri::AppHandle,
    mut config: config::AppConfig,
    mut rx: mpsc::UnboundedReceiver<Change>,
) {
    let mut running: Option<Listener> = None;
    reconcile(&app, &mut running, &config).await;
    loop {
        let next = match running.as_mut() {
            Some(listener) => tokio::select! {
                changed = rx.recv() => changed,
                _ = &mut listener.task => {
                    let mut status = EndpointSettings::waiting(&config);
                    if let Some(listener) = running.take() {
                        if listener.endpoints.publish.active() { status.publish = EndpointState::new(true, "stopped", None); }
                        if listener.endpoints.test.active() { status.test = EndpointState::new(true, "stopped", None); }
                        listener.endpoints.publish.remove();
                        listener.endpoints.test.remove();
                    }
                    update_status(&app, status);
                    continue;
                }
            },
            None => rx.recv().await,
        };
        let Some(next) = next else {
            break;
        };
        config = match next {
            Change::Config(cfg) => cfg,
            Change::Stop(reply) => {
                rx.close();
                if let Some(listener) = running.take() {
                    listener.stop().await;
                }
                let _ = reply.send(());
                return;
            }
        };
        reconcile(&app, &mut running, &config).await;
    }
    if let Some(listener) = running {
        listener.stop().await;
    }
}

pub fn init(app: &tauri::AppHandle) {
    let mut task = TASK.lock().unwrap_or_else(|e| e.into_inner());
    if task.is_some() {
        return;
    }
    let cfg = config::load(app);
    let (sender, receiver) = mpsc::unbounded_channel();
    if let Ok(mut changes) = CHANGES.lock() {
        *changes = Some(sender);
    }
    config::set_mcp_status(EndpointSettings::waiting(&cfg).publish.status);
    *task = Some(tauri::async_runtime::spawn(manager_loop(
        app.clone(),
        cfg,
        receiver,
    )));
}

pub async fn stop() -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let sent = CHANGES
        .lock()
        .map_err(|_| "ManagerUnavailable")?
        .take()
        .is_some_and(|s| s.send(Change::Stop(tx)).is_ok());
    let handle = TASK.lock().map_err(|_| "ManagerUnavailable")?.take();
    if let Some(handle) = handle {
        let acknowledged = sent && rx.await.is_ok();
        handle.await.map_err(|_| "ManagerFailed")?;
        if !acknowledged {
            return Err("ManagerUnconfirmed".into());
        }
    }
    Ok(())
}

// 保留每次落盘的快照，以便快速关开时仍会撤销旧会话。
pub fn apply(config: config::AppConfig) {
    if let Ok(changes) = CHANGES.lock() {
        if let Some(sender) = changes.as_ref() {
            let _ = sender.send(Change::Config(config));
        }
    }
}

pub fn stop_after_run() {
    if let Ok(mut changes) = CHANGES.lock() {
        changes.take();
    }
}
