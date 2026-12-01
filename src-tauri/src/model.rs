use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

const TEXT_MAX: usize = 128;
const TEXT_MIN: usize = 2;
const IMAGE_URL_MAX: usize = 256;
const BUTTON_URL_MAX: usize = 512;
const DEFAULT_TRACK_URL: &str = "https://podshar.com";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const END_GRACE: Duration = Duration::from_secs(60);
const PAUSED_TTL: Duration = Duration::from_secs(15 * 60);
const UNKNOWN_LENGTH_TTL: Duration = Duration::from_secs(30 * 60);
const TIMESTAMP_TOLERANCE_MS: i64 = 1500;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdatePayload {
    pub clear: bool,
    pub details: Option<String>,
    pub state: Option<String>,
    pub image_url: Option<String>,
    pub track_url: Option<String>,
    pub start_timestamp: Option<f64>,
    pub end_timestamp: Option<f64>,
    pub small_image_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub cover_url: Option<String>,
    pub track_url: String,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub paused: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPlayer {
    details: String,
    state: String,
    image_url: Option<String>,
    start_timestamp: Option<i64>,
    end_timestamp: Option<i64>,
    small_image_key: &'static str,
    track_no: u32,
}

impl Track {
    pub fn from_payload(p: UpdatePayload, now_ms: i64) -> Self {
        let paused = p.small_image_key.as_deref() == Some("pause_icon");
        let (start_ms, end_ms) = if paused {
            (None, None)
        } else {
            sane_timestamps(p.start_timestamp, p.end_timestamp, now_ms)
        };
        Self {
            title: clean_text(p.details.as_deref(), "Unknown track"),
            artist: clean_text(p.state.as_deref(), "Unknown artist"),
            cover_url: p.image_url.as_deref().and_then(cover_url),
            track_url: p
                .track_url
                .as_deref()
                .and_then(track_url)
                .unwrap_or_else(|| DEFAULT_TRACK_URL.to_owned()),
            start_ms,
            end_ms,
            paused,
        }
    }

    pub fn activity_json(&self) -> Value {
        let mut activity = json!({
            "type": 2,
            "details": self.title,
            "state": self.artist,
            "assets": {
                "large_image": self.cover_url.as_deref().unwrap_or("large_logo"),
            },
            "buttons": [{ "label": "Listen on Podshar", "url": self.track_url }],
            "instance": false,
        });
        if self.start_ms.is_some() || self.end_ms.is_some() {
            let mut ts = serde_json::Map::new();
            if let Some(s) = self.start_ms {
                ts.insert("start".into(), s.into());
            }
            if let Some(e) = self.end_ms {
                ts.insert("end".into(), e.into());
            }
            activity["timestamps"] = Value::Object(ts);
        }
        activity
    }

    pub fn to_ui(&self, track_no: u32) -> UiPlayer {
        UiPlayer {
            details: self.title.clone(),
            state: self.artist.clone(),
            image_url: self.cover_url.clone(),
            start_timestamp: self.start_ms,
            end_timestamp: self.end_ms,
            small_image_key: if self.paused {
                "pause_icon"
            } else {
                "play_icon"
            },
            track_no,
        }
    }

    pub fn same_song(&self, other: &Track) -> bool {
        self.title == other.title && self.artist == other.artist
    }

    pub fn same_presence(&self, other: &Track) -> bool {
        fn close(a: Option<i64>, b: Option<i64>) -> bool {
            match (a, b) {
                (None, None) => true,
                (Some(a), Some(b)) => (a - b).abs() <= TIMESTAMP_TOLERANCE_MS,
                _ => false,
            }
        }
        self.title == other.title
            && self.artist == other.artist
            && self.cover_url == other.cover_url
            && self.track_url == other.track_url
            && self.paused == other.paused
            && close(self.start_ms, other.start_ms)
            && close(self.end_ms, other.end_ms)
    }

    pub fn lifetime(&self, now_ms: i64) -> Duration {
        if self.paused {
            return PAUSED_TTL;
        }
        match self.end_ms {
            Some(end) => {
                Duration::from_millis(u64::try_from(end - now_ms).unwrap_or(0)) + END_GRACE
            }
            None => UNKNOWN_LENGTH_TTL,
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn clean_text(raw: Option<&str>, fallback: &str) -> String {
    let mut out = String::new();
    for word in raw
        .unwrap_or("")
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    let mut out = normalize_commas(&out);
    if out.is_empty() {
        return fallback.to_owned();
    }
    if out.chars().count() > TEXT_MAX {
        out = out.chars().take(TEXT_MAX - 1).collect::<String>();
        out.truncate(out.trim_end().len());
        out.push('…');
    }
    if out.chars().count() < TEXT_MIN {
        out.push('\u{200B}');
    }
    out
}

fn normalize_commas(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ',' {
            out.truncate(out.trim_end().len());
            out.push_str(", ");
            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

fn cover_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;
    let ok = matches!(url.scheme(), "https" | "http") && url.host_str().is_some();
    let url = String::from(url);
    (ok && url.len() <= IMAGE_URL_MAX).then_some(url)
}

pub fn is_podshar_host(host: &str) -> bool {
    host == "podshar.com" || host.ends_with(".podshar.com")
}

fn track_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;
    let host = url.host_str()?;
    let ok = url.scheme() == "https" && is_podshar_host(host);
    let url = String::from(url);
    (ok && url.len() <= BUTTON_URL_MAX).then_some(url)
}

fn sane_timestamps(
    start: Option<f64>,
    end: Option<f64>,
    now_ms: i64,
) -> (Option<i64>, Option<i64>) {
    fn to_ms(v: Option<f64>) -> Option<i64> {
        let v = v.filter(|v| v.is_finite() && *v > 0.0)?;
        Some(if v < 1e11 { v * 1000.0 } else { v }.round() as i64)
    }
    let start = to_ms(start).filter(|s| (now_ms - DAY_MS..=now_ms + 60_000).contains(s));
    let end = to_ms(end).filter(|e| match start {
        Some(s) => *e > s && *e - s <= DAY_MS,
        None => (now_ms..=now_ms + DAY_MS).contains(e),
    });
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> UpdatePayload {
        UpdatePayload {
            details: Some("  Song \n Title ".into()),
            state: Some("A ,B  ,C".into()),
            image_url: Some("https://cdn.podshar.com/c.jpg".into()),
            track_url: Some("https://podshar.com/track/1".into()),
            ..Default::default()
        }
    }

    #[test]
    fn cleans_text() {
        assert_eq!(clean_text(Some("  Song \n Title "), "x"), "Song Title");
        assert_eq!(clean_text(Some("A ,B  ,C"), "x"), "A, B, C");
        assert_eq!(clean_text(Some("A,"), "x"), "A,");
        assert_eq!(clean_text(Some("   "), "Unknown"), "Unknown");
        assert_eq!(clean_text(Some("X"), "x").chars().count(), 2);
        let long = "я".repeat(300);
        let cut = clean_text(Some(&long), "x");
        assert_eq!(cut.chars().count(), 128);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn rejects_foreign_button_links() {
        assert_eq!(track_url("https://evil.com/x"), None);
        assert_eq!(track_url("https://podshar.com.evil.com/"), None);
        assert_eq!(track_url("javascript:alert(1)"), None);
        assert_eq!(track_url("http://podshar.com/"), None);
        assert!(track_url("https://ru.podshar.com/track/5").is_some());
        assert_eq!(track_url("https://evilpodshar.com/"), None);
    }

    #[test]
    fn validates_cover() {
        assert_eq!(cover_url("file:///c:/x.png"), None);
        assert_eq!(
            cover_url(&format!("https://a.com/{}", "x".repeat(300))),
            None
        );
        assert!(cover_url("https://a.com/c.jpg").is_some());
    }

    #[test]
    fn timestamps_in_seconds_or_ms() {
        let now = 1_700_000_000_000;
        assert_eq!(
            sane_timestamps(Some(1_700_000_000.0), Some(1_700_000_180.0), now),
            (Some(now), Some(now + 180_000))
        );
        assert_eq!(
            sane_timestamps(Some((now - 5000) as f64), Some((now + 1000) as f64), now),
            (Some(now - 5000), Some(now + 1000))
        );
        assert_eq!(
            sane_timestamps(Some(f64::NAN), Some(-1.0), now),
            (None, None)
        );
        assert_eq!(sane_timestamps(Some(1.0), None, now), (None, None));
    }

    #[test]
    fn paused_has_no_timestamps() {
        let mut p = payload();
        p.small_image_key = Some("pause_icon".into());
        let t = Track::from_payload(p, now_ms());
        assert!(t.paused && t.start_ms.is_none() && t.end_ms.is_none());
        assert_eq!(t.lifetime(now_ms()), PAUSED_TTL);
    }

    #[test]
    fn activity_shape() {
        let now = now_ms();
        let mut p = payload();
        p.start_timestamp = Some((now - 10_000) as f64);
        p.end_timestamp = Some((now + 50_000) as f64);
        let t = Track::from_payload(p, now);
        let a = t.activity_json();
        assert_eq!(a["type"], 2);
        assert_eq!(a["details"], "Song Title");
        assert_eq!(a["state"], "A, B, C");
        assert!(a["assets"].get("small_image").is_none());
        assert!(a["assets"].get("large_text").is_none());
        assert_eq!(a["buttons"][0]["url"], "https://podshar.com/track/1");
        assert_eq!(a["timestamps"]["end"], now + 50_000);
        assert_eq!(t.lifetime(now), Duration::from_secs(50) + END_GRACE);
    }

    #[test]
    fn jitter_is_same_presence() {
        let now = now_ms();
        let mut a = Track::from_payload(payload(), now);
        a.start_ms = Some(now);
        let mut b = a.clone();
        b.start_ms = Some(now + 40);
        assert!(a.same_presence(&b));
        b.start_ms = Some(now + 30_000);
        assert!(!a.same_presence(&b));
    }
}
