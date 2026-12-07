//! Shared by the coordinator's integration tests: a served app and devices
//! that join their account's room through the real handshake, with the
//! coordinator's join key or a Navidrome login.

#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

use hocket_coordinator::{serve, App, Args};
use hocket_core::api::{DeviceInfo, Platform};
use hocket_core::connect::auth::{self, Role};
use hocket_core::connect::auth::{JoinKey, COORDINATOR_ID};
use hocket_core::connect::diagnostics::HELLO_FLAG;
use hocket_core::connect::wire::{Msg, WireMessage, PROTOCOL, PROTOCOL_MIN};

pub type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub async fn start(args: Args) -> (Arc<App>, String, tokio::sync::oneshot::Sender<()>) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()))
        .try_init();
    std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
    std::env::set_var("no_proxy", "127.0.0.1,localhost");
    let app = App::new(args).unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (addr, _server) = serve(app.clone(), "127.0.0.1:0".parse().unwrap(), async {
        let _ = stop_rx.await;
    })
    .await
    .unwrap();
    (app, format!("ws://{addr}/ws"), stop_tx)
}

pub fn frame(m: Msg) -> Message {
    Message::text(WireMessage::new(m).encode().unwrap())
}

pub fn device(id: &str) -> DeviceInfo {
    DeviceInfo {
        id: id.into(),
        name: format!("Device {id}"),
        platform: Platform::Linux,
        app_version: "test".into(),
        playing: false,
        ready: false,
        last_seen: 0.0,
        is_self: true,
    }
}

/// Send frames and collect what comes back until the socket closes (or
/// 3 s pass).
pub async fn exchange(url: &str, frames: Vec<Message>) -> Vec<Msg> {
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    for f in frames {
        ws.send(f).await.unwrap();
    }
    let mut got = vec![];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => {
                if let Ok(m) = WireMessage::decode(&t) {
                    got.push(m.msg);
                }
            }
            Ok(Some(Ok(Message::Binary(b)))) => {
                if let Ok(m) = WireMessage::decode_frame(&b) {
                    got.push(m.msg);
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) | Err(_) => break,
            Ok(Some(Ok(_))) => {}
        }
    }
    got
}

/// Read until `stop` matches (or 5 s pass); returns everything read.
pub async fn until(ws: &mut Ws, stop: impl Fn(&Msg) -> bool) -> Vec<Msg> {
    let mut got = vec![];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        let decoded = match frame {
            Message::Text(t) => WireMessage::decode(&t).ok(),
            Message::Binary(b) => WireMessage::decode_frame(&b).ok(),
            _ => None,
        };
        if let Some(m) = decoded {
            let done = stop(&m.msg);
            got.push(m.msg);
            if done {
                break;
            }
        }
    }
    got
}

/// How a test device proves itself.
#[derive(Debug, Clone)]
pub enum Login {
    /// It holds this join key (the coordinator's, or a wrong one).
    Key(JoinKey),
    /// A Navidrome login: the coordinator pings `--navidrome-url` with it.
    Password { username: String, password: String },
}

/// A test device: its account's room, its id and how it proves itself.
#[derive(Debug, Clone)]
pub struct Me {
    pub scope: String,
    pub device_id: String,
    pub login: Login,
}

impl Me {
    /// Another device of the same account.
    pub fn device(&self, device_id: &str) -> Me {
        Me {
            device_id: device_id.into(),
            ..self.clone()
        }
    }
}

/// A device holding `app`'s join key, in the room `scope`.
pub fn keyed(app: &App, scope: &str, device_id: &str) -> Me {
    Me {
        scope: scope.into(),
        device_id: device_id.into(),
        login: Login::Key(app.join_key().clone()),
    }
}

/// A device with a Navidrome login of `server` (the `--navidrome-url`).
pub fn login(server: &str, username: &str, password: &str, device_id: &str) -> Me {
    Me {
        scope: hocket_core::connect::wire::scope_key(server, username),
        device_id: device_id.into(),
        login: Login::Password {
            username: username.into(),
            password: password.into(),
        },
    }
}

/// The handshake as `me`; `Ok` once welcomed, else what the coordinator
/// said. A key holder checks the coordinator's proof.
pub async fn try_join(url: &str, me: &Me, answers: bool) -> Result<Ws, Vec<Msg>> {
    let (ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    try_join_on(ws, me, answers).await
}

/// A socket to the coordinator at `url` (`ws://127.0.0.1:…`) from the
/// loopback address `from` (any of 127.0.0.0/8): another client address.
pub async fn connect_from(url: &str, from: [u8; 4]) -> Ws {
    let host = url
        .strip_prefix("ws://")
        .and_then(|r| r.split('/').next())
        .unwrap();
    let addr: std::net::SocketAddr = host.parse().unwrap();
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind(std::net::SocketAddr::from((from, 0))).unwrap();
    let stream = socket.connect(addr).await.unwrap();
    let (ws, _) =
        tokio_tungstenite::client_async(url, tokio_tungstenite::MaybeTlsStream::Plain(stream))
            .await
            .unwrap();
    ws
}

/// [`try_join`] on a socket already open.
pub async fn try_join_on(mut ws: Ws, me: &Me, answers: bool) -> Result<Ws, Vec<Msg>> {
    let nonce = auth::new_nonce();
    ws.send(frame(Msg::Challenge {
        nonce: nonce.clone(),
        scope: Some(me.scope.clone()),
        eph: None,
    }))
    .await
    .unwrap();
    let got = until(&mut ws, |m| {
        matches!(m, Msg::Challenge { .. } | Msg::Refuse { .. })
    })
    .await;
    let mut theirs = None;
    let mut coordinator_proven = false;
    for m in &got {
        match m {
            Msg::Proof { device_id, mac, .. } => {
                assert_eq!(device_id, COORDINATOR_ID);
                if let (Login::Key(k), Some(mac)) = (&me.login, mac) {
                    coordinator_proven = auth::verify(
                        &auth::join_psk(k, &me.scope),
                        Role::Leader,
                        &me.scope,
                        &nonce,
                        device_id,
                        mac,
                    );
                }
            }
            Msg::Challenge { nonce, .. } => theirs = Some(nonce.clone()),
            _ => {}
        }
    }
    let Some(theirs) = theirs else {
        return Err(got);
    };
    let (mac, credential) = match &me.login {
        Login::Key(k) => {
            if !coordinator_proven {
                // A coordinator without our key: a device stops here.
                return Err(got);
            }
            (
                Some(auth::prove(
                    &auth::join_psk(k, &me.scope),
                    Role::Joiner,
                    &me.scope,
                    &theirs,
                    &me.device_id,
                )),
                None,
            )
        }
        Login::Password { username, password } => {
            (None, Some(auth::mint_credential(username, password)))
        }
    };
    ws.send(frame(Msg::Proof {
        device_id: me.device_id.clone(),
        mac,
        credential,
        eph: None,
    }))
    .await
    .unwrap();
    ws.send(frame(Msg::Hello {
        device: device(&me.device_id),
        protocol_min: PROTOCOL_MIN,
        protocol_max: PROTOCOL,
        scope: me.scope.clone(),
        session_id: None,
        session_revision: 0,
        held_epoch: None,
        extra: if answers {
            [(HELLO_FLAG.to_string(), serde_json::Value::Bool(true))]
                .into_iter()
                .collect()
        } else {
            Default::default()
        },
    }))
    .await
    .unwrap();
    let got = until(&mut ws, |m| {
        matches!(m, Msg::Welcome { .. } | Msg::Refuse { .. })
    })
    .await;
    match got.last() {
        Some(Msg::Welcome { .. }) => Ok(ws),
        _ => Err(got),
    }
}

/// [`try_join`] that must succeed.
pub async fn join(url: &str, me: &Me) -> Ws {
    try_join(url, me, true)
        .await
        .unwrap_or_else(|got| panic!("not admitted: {got:?}"))
}

/// A fake Subsonic server answering `ping` for one login (`ok` for that
/// user and password, `failed` otherwise); its base URL and how many pings
/// it got.
pub async fn fake_navidrome(
    username: &'static str,
    password: &'static str,
) -> (String, Arc<std::sync::atomic::AtomicU64>) {
    use axum::extract::Query;
    use std::collections::HashMap;
    let pings = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counter = pings.clone();
    let app = axum::Router::new().route(
        "/rest/ping.view",
        axum::routing::get(move |Query(q): Query<HashMap<String, String>>| {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let salt = q.get("s").cloned().unwrap_or_default();
                let ok = q.get("u").map(String::as_str) == Some(username)
                    && q.get("t") == Some(&hocket_core::subsonic::auth::token(password, &salt))
                    && q.get("p").is_none();
                axum::Json(if ok {
                    serde_json::json!({ "subsonic-response": { "status": "ok" } })
                } else {
                    serde_json::json!({ "subsonic-response": {
                        "status": "failed",
                        "error": { "code": 40, "message": "Wrong username or password" }
                    } })
                })
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/"), pings)
}
