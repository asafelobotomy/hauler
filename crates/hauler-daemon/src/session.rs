//! haulerd's part in the desktop session: `org.hauler.Hauler1`, notifications, the browser
//! extension's setting, keeping the computer awake and following the network.
//!
//! It is a client of haulerd's own socket. Under systemd it is a process of its own,
//! `haulerd --session` (`hauler-session.service`), because the sandboxed haulerd has no way to
//! the session (see [`crate::outside`]); a haulerd without the sandbox runs it as a task.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use hauler_ipc::{
    AddParams, AnswerParams, Client, ClientError, Event, Incoming, NetworkParams, RpcError, Settings, TaskId, TaskInfo,
    TaskState, method,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::{bus, desktop, outside, system};

/// haulerd's list and settings as they reach this side of the socket.
pub struct Mirror {
    tasks: Mutex<BTreeMap<TaskId, TaskInfo>>,
    settings: Mutex<Settings>,
    events: broadcast::Sender<Event>,
    active: watch::Sender<u32>,
    calls: tokio::sync::Mutex<Client>,
}

impl Mirror {
    /// Connect to the haulerd listening on `socket`, and follow it until it goes away.
    pub async fn connect(
        socket: &Path,
    ) -> Result<(Arc<Self>, impl Future<Output = Result<(), ClientError>> + use<>), ClientError> {
        let mut stream = Client::connect(socket).await?.session().await?;
        let mut calls = Client::connect(socket).await?;
        // Read after the stream began, so nothing falls between the two.
        let tasks = calls.list().await?.into_iter().map(|t| (t.id, t)).collect();
        let settings = calls.settings().await?;
        let mirror = Arc::new(Self {
            tasks: Mutex::new(tasks),
            settings: Mutex::new(settings),
            events: broadcast::channel(1024).0,
            active: watch::channel(0).0,
            calls: tokio::sync::Mutex::new(calls),
        });
        mirror.count();
        let m = mirror.clone();
        let follow = async move {
            while let Some(incoming) = stream.next().await? {
                match incoming {
                    Incoming::Event(event) => m.apply(*event),
                    Incoming::Lagged => m.reread().await?,
                    Incoming::Ask(q) => {
                        let m = m.clone();
                        tokio::spawn(async move {
                            let (value, error) = match outside::perform(q.ask).await {
                                Ok(v) => (v, None),
                                Err(e) => (Value::Null, Some(e)),
                            };
                            let _: Result<Value, _> =
                                m.call(method::ANSWER, AnswerParams { n: q.n, value, error }).await;
                        });
                    }
                }
            }
            Ok(())
        };
        Ok((mirror, follow))
    }

    fn apply(&self, event: Event) {
        {
            let mut tasks = self.tasks.lock().unwrap();
            match &event {
                Event::TaskAdded { task } | Event::TaskUpdated { task } => {
                    tasks.insert(task.id, task.clone());
                }
                Event::TaskRemoved { id } => {
                    tasks.remove(id);
                }
                Event::Progress { updates } => {
                    for u in updates {
                        if let Some(t) = tasks.get_mut(&u.id) {
                            (t.received, t.speed, t.connections) = (u.received, u.speed, u.connections);
                        }
                    }
                }
                Event::Settings { settings } => *self.settings.lock().unwrap() = settings.clone(),
                Event::Network { .. } => {}
            }
        }
        self.count();
        let _ = self.events.send(event);
    }

    /// Events were dropped on the way: read the list again, and pass on what is different.
    async fn reread(&self) -> Result<(), ClientError> {
        let (now, settings) = {
            let mut calls = self.calls.lock().await;
            (calls.list().await?, calls.settings().await?)
        };
        let before = self.tasks.lock().unwrap().clone();
        for &id in before.keys().filter(|id| !now.iter().any(|t| t.id == **id)) {
            self.apply(Event::TaskRemoved { id });
        }
        for task in now {
            if before.get(&task.id) != Some(&task) {
                self.apply(Event::TaskUpdated { task });
            }
        }
        self.apply(Event::Settings { settings });
        Ok(())
    }

    /// Downloads hauler runs itself (another program's have negative ids) keep the computer awake.
    fn count(&self) {
        let running =
            self.tasks.lock().unwrap().values().filter(|t| t.id > 0 && t.state == TaskState::Running).count() as u32;
        self.active.send_if_modified(|n| std::mem::replace(n, running) != running);
    }

    pub fn list(&self) -> Vec<TaskInfo> {
        self.tasks.lock().unwrap().values().cloned().collect()
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Number of running downloads.
    pub fn active_watch(&self) -> watch::Receiver<u32> {
        self.active.subscribe()
    }

    async fn call<P: Serialize, R: DeserializeOwned>(&self, method: &str, params: P) -> Result<R, RpcError> {
        self.calls.lock().await.call(method, params).await.map_err(|e| match e {
            ClientError::Rpc(e) => e,
            e => RpcError::new(RpcError::INTERNAL, e.to_string()),
        })
    }

    pub async fn pause_all(&self) -> Result<u32, RpcError> {
        self.call(method::PAUSE_ALL, Value::Null).await
    }

    pub async fn resume_all(&self) -> Result<u32, RpcError> {
        self.call(method::RESUME_ALL, Value::Null).await
    }

    pub async fn add(&self, params: AddParams) -> Result<TaskInfo, RpcError> {
        self.call(method::ADD, params).await
    }

    pub async fn set_network(&self, online: bool, metered: bool) {
        let sent: Result<Value, _> = self.call(method::SET_NETWORK, NetworkParams { online, metered }).await;
        if let Err(e) = sent {
            warn!("[HAULER-002] could not tell haulerd about the network: {e}");
        }
    }
}

/// Serve the session for the haulerd on `socket`, until `shutdown` or until it goes away
/// (`Ok(false)`).
pub async fn run(socket: &Path, shutdown: CancellationToken) -> Result<bool, ClientError> {
    let (mirror, follow) = Mirror::connect(socket).await?;
    let stop = shutdown.child_token();
    let parts = [
        tokio::spawn(system::inhibit_sleep(mirror.active_watch(), stop.clone())),
        tokio::spawn(system::watch_network(mirror.clone(), stop.clone())),
        tokio::spawn(desktop::run(mirror.clone(), stop.clone())),
        tokio::spawn(bus::run(mirror, stop.clone())),
    ];
    let ended = tokio::select! {
        _ = shutdown.cancelled() => Ok(true),
        r = follow => r.map(|()| false),
    };
    stop.cancel();
    for part in parts {
        let _ = part.await;
    }
    ended
}
