mod ipc;

use std::collections::VecDeque;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::async_runtime::{self, JoinHandle};
use tauri::{AppHandle, Manager};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep_until, timeout, Instant};

use crate::model::{now_ms, Track};
use crate::state::AppState;

const CLIENT_ID: &str = "1446603319085633688";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const DEBOUNCE: Duration = Duration::from_millis(250);
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(5);
const RATE_MAX: usize = 5;
const RATE_WINDOW: Duration = Duration::from_secs(20);

enum ReaderEvent {
    Frame { gen: u64, op: u32, body: Value },
    Closed { gen: u64, reason: String },
}

struct Live {
    gen: u64,
    writer: ipc::Writer,
    reader: JoinHandle<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

pub async fn run(app: AppHandle, mut desired_rx: watch::Receiver<Option<Track>>) {
    let state = app.state::<AppState>();
    let (ev_tx, mut ev_rx) = mpsc::channel::<ReaderEvent>(16);

    let mut desired: Option<Track> = None;
    let mut applied: Option<Track> = None;
    let mut expires_at: Option<Instant> = None;
    let mut not_before: Option<Instant> = None;

    let mut live: Option<Live> = None;
    let mut gen: u64 = 0;
    let mut nonce: u64 = 0;
    let mut backoff = BACKOFF_MIN;
    let mut next_connect = Instant::now();
    let mut limiter = RateLimiter::default();

    loop {
        let send_at = (live.is_some() && !same(&applied, &desired)).then(|| {
            let now = Instant::now();
            not_before.unwrap_or(now).max(limiter.ready_at(now))
        });

        tokio::select! {
            changed = desired_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                desired = desired_rx.borrow_and_update().clone();
                expires_at = desired
                    .as_ref()
                    .map(|t| Instant::now() + t.lifetime(now_ms()));
                not_before = Some(Instant::now() + DEBOUNCE);
            }

            _ = sleep_opt(expires_at) => {
                if let Some(track) = desired.take() {
                    log::info!("presence expired: «{}» got no updates", track.title);
                    state.track_expired(&app, &track);
                }
                expires_at = None;
            }

            _ = sleep_until(next_connect), if live.is_none() => {
                match timeout(CONNECT_TIMEOUT, ipc::connect(CLIENT_ID)).await {
                    Ok(Ok(conn)) => {
                        gen += 1;
                        log::info!(
                            "connected to Discord as {}",
                            conn.username.as_deref().unwrap_or("<unknown>")
                        );
                        live = Some(Live {
                            gen,
                            writer: conn.writer,
                            reader: spawn_reader(conn.reader, gen, ev_tx.clone()),
                        });
                        applied = None;
                        backoff = BACKOFF_MIN;
                        state.set_discord(&app, true);
                    }
                    Ok(Err(e)) => {
                        log::debug!("Discord not reachable: {e}");
                        next_connect = Instant::now() + backoff;
                        backoff = (backoff * 2).min(BACKOFF_MAX);
                    }
                    Err(_) => {
                        log::warn!("Discord handshake timed out");
                        next_connect = Instant::now() + backoff;
                        backoff = (backoff * 2).min(BACKOFF_MAX);
                    }
                }
            }

            _ = sleep_opt(send_at), if send_at.is_some() => {
                let Some(conn) = live.as_mut() else { continue };
                nonce += 1;
                let frame = set_activity(desired.as_ref(), nonce);
                match timeout(WRITE_TIMEOUT, ipc::write_frame(&mut conn.writer, ipc::OP_FRAME, &frame)).await {
                    Ok(Ok(())) => {
                        limiter.record(Instant::now());
                        applied = desired.clone();
                        not_before = None;
                        match &desired {
                            Some(t) => log::debug!("presence → «{}» — {}{}", t.title, t.artist, if t.paused { " (paused)" } else { "" }),
                            None => log::debug!("presence cleared"),
                        }
                    }
                    Ok(Err(e)) => drop_connection(&app, &state, &mut live, &mut next_connect, &format!("write failed: {e}")),
                    Err(_) => drop_connection(&app, &state, &mut live, &mut next_connect, "write timed out"),
                }
            }

            Some(event) = ev_rx.recv() => {
                let current = live.as_ref().map(|l| l.gen);
                match event {
                    ReaderEvent::Frame { gen: g, op, body } if Some(g) == current => match op {
                        ipc::OP_PING => {
                            let Some(conn) = live.as_mut() else { continue };
                            let pong = timeout(WRITE_TIMEOUT, ipc::write_frame(&mut conn.writer, ipc::OP_PONG, &body)).await;
                            if !matches!(pong, Ok(Ok(()))) {
                                drop_connection(&app, &state, &mut live, &mut next_connect, "pong failed");
                            }
                        }
                        ipc::OP_CLOSE => {
                            let reason = format!("Discord closed the connection: {}", body["message"]);
                            drop_connection(&app, &state, &mut live, &mut next_connect, &reason);
                        }
                        ipc::OP_FRAME if body["evt"] == "ERROR" => {
                            log::warn!("Discord rejected {}: {}", body["cmd"], body["data"]["message"]);
                        }
                        _ => {}
                    },
                    ReaderEvent::Closed { gen: g, reason } if Some(g) == current => {
                        drop_connection(&app, &state, &mut live, &mut next_connect, &reason);
                    }
                    _ => {}
                }
                if live.is_none() {
                    applied = None;
                }
            }
        }
    }
}

fn drop_connection(
    app: &AppHandle,
    state: &AppState,
    live: &mut Option<Live>,
    next_connect: &mut Instant,
    reason: &str,
) {
    if live.take().is_some() {
        log::info!("disconnected from Discord: {reason}");
        state.set_discord(app, false);
    }
    *next_connect = Instant::now() + BACKOFF_MIN;
}

fn spawn_reader(
    mut reader: ipc::Reader,
    gen: u64,
    tx: mpsc::Sender<ReaderEvent>,
) -> JoinHandle<()> {
    async_runtime::spawn(async move {
        loop {
            match ipc::read_frame(&mut reader).await {
                Ok((op, body)) => {
                    if tx.send(ReaderEvent::Frame { gen, op, body }).await.is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = tx
                        .send(ReaderEvent::Closed {
                            gen,
                            reason: e.to_string(),
                        })
                        .await;
                    return;
                }
            }
        }
    })
}

fn set_activity(track: Option<&Track>, nonce: u64) -> Value {
    let mut args = json!({ "pid": std::process::id() });
    if let Some(t) = track {
        args["activity"] = t.activity_json();
    }
    json!({ "cmd": "SET_ACTIVITY", "args": args, "nonce": nonce.to_string() })
}

fn same(a: &Option<Track>, b: &Option<Track>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same_presence(b),
        _ => false,
    }
}

async fn sleep_opt(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[derive(Default)]
struct RateLimiter {
    sent: VecDeque<Instant>,
}

impl RateLimiter {
    fn ready_at(&mut self, now: Instant) -> Instant {
        while self.sent.front().is_some_and(|t| *t + RATE_WINDOW <= now) {
            self.sent.pop_front();
        }
        if self.sent.len() < RATE_MAX {
            now
        } else {
            self.sent[0] + RATE_WINDOW
        }
    }

    fn record(&mut self, at: Instant) {
        self.sent.push_back(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_allows_five_per_window() {
        let t0 = Instant::now();
        let mut rl = RateLimiter::default();
        for i in 0..5 {
            assert_eq!(rl.ready_at(t0), t0);
            rl.record(t0 + Duration::from_secs(i));
        }
        assert_eq!(rl.ready_at(t0 + Duration::from_secs(5)), t0 + RATE_WINDOW);
        let later = t0 + RATE_WINDOW + Duration::from_millis(1);
        assert_eq!(rl.ready_at(later), later);
    }

    #[test]
    fn clear_frame_has_no_activity() {
        let f = set_activity(None, 7);
        assert_eq!(f["cmd"], "SET_ACTIVITY");
        assert_eq!(f["nonce"], "7");
        assert!(f["args"].get("activity").is_none());
        assert!(f["args"]["pid"].is_u64());
    }
}
