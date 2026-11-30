use std::sync::Mutex;

use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;

use crate::model::{Track, UiPlayer};
use crate::tray;

#[derive(Default)]
struct Inner {
    discord: bool,
    port_busy: bool,
    track: Option<Track>,
    track_no: u32,
    last_counted: Option<Track>,
}

pub struct AppState {
    inner: Mutex<Inner>,
    presence: watch::Sender<Option<Track>>,
}

#[derive(Serialize)]
pub struct Snapshot {
    discord: bool,
    player: Option<UiPlayer>,
}

impl AppState {
    pub fn new() -> (Self, watch::Receiver<Option<Track>>) {
        let (presence, rx) = watch::channel(None);
        let state = Self {
            inner: Mutex::default(),
            presence,
        };
        (state, rx)
    }

    pub fn snapshot(&self) -> Snapshot {
        let inner = self.lock();
        Snapshot {
            discord: inner.discord,
            player: inner.track.as_ref().map(|t| t.to_ui(inner.track_no)),
        }
    }

    pub fn set_track(&self, app: &AppHandle, track: Option<Track>) {
        let track_no = {
            let mut inner = self.lock();
            match &track {
                Some(t) => {
                    let is_new = !inner.last_counted.as_ref().is_some_and(|c| c.same_song(t));
                    if inner.discord && is_new {
                        inner.track_no += 1;
                        inner.last_counted = Some(t.clone());
                    }
                }
                None => inner.last_counted = None,
            }
            inner.track = track.clone();
            inner.track_no
        };
        emit_player(app, track.as_ref(), track_no);
        self.presence.send_replace(track);
    }

    pub fn track_expired(&self, app: &AppHandle, expired: &Track) {
        let mut inner = self.lock();
        if inner.track.as_ref() == Some(expired) {
            inner.track = None;
            inner.last_counted = None;
            let track_no = inner.track_no;
            drop(inner);
            emit_player(app, None, track_no);
        }
    }

    pub fn set_discord(&self, app: &AppHandle, online: bool) {
        let port_busy = {
            let mut inner = self.lock();
            if inner.discord == online {
                return;
            }
            inner.discord = online;
            if online {
                inner.track_no = 0;
                inner.last_counted = None;
            }
            inner.port_busy
        };
        let _ = app.emit("discord-status", online);
        tray::set_status(app, online, port_busy);
    }

    pub fn set_port_busy(&self, app: &AppHandle, busy: bool) {
        let discord = {
            let mut inner = self.lock();
            if inner.port_busy == busy {
                return;
            }
            inner.port_busy = busy;
            inner.discord
        };
        tray::set_status(app, discord, busy);
    }

    pub fn discord_online(&self) -> bool {
        self.lock().discord
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn emit_player(app: &AppHandle, track: Option<&Track>, track_no: u32) {
    let result = match track {
        Some(t) => app.emit("player-update", t.to_ui(track_no)),
        None => app.emit(
            "player-update",
            json!({ "clear": true, "trackNo": track_no }),
        ),
    };
    if let Err(e) = result {
        log::warn!("failed to notify UI: {e}");
    }
}
