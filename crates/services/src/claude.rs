//! Claude subscription limits from the (undocumented) OAuth usage endpoint behind Claude Code's
//! `/usage`. Port of `claude-usage-fetch.sh`; same cache file and format, so the last reading
//! survives restarts and the QML panel can share it during the migration.
//!
//! - The token is read from Claude Code's credentials and only ever sent in a header.
//! - A failed fetch keeps the previous limits and records `ok: false` + `error`.
//! - An expired token is renewed by Claude Code itself (`claude -p` one-shot), never here:
//!   refresh tokens rotate, and refreshing behind a running Claude Code would log it out.

use crate::runtime::{Sink, Update};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub key: String,
    pub label: String,
    pub pct: f64,
    #[serde(default)]
    pub severity: Option<String>,
    /// ISO 8601, passed through from the API.
    #[serde(default)]
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Token {
    #[default]
    Ok,
    Expired,
    None,
}

/// The cache document (`$XDG_CACHE_HOME/shell42/claude-usage.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub fetched_at: i64,
    #[serde(default)]
    pub limits_at: Option<i64>,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub token: Token,
    #[serde(default)]
    pub limits: Vec<Row>,
}

impl Usage {
    /// The 5-hour session row.
    pub fn session(&self) -> Option<&Row> {
        self.limits.iter().find(|r| r.key == "session").or(self.limits.first())
    }
}

/// 0 = normal, 1 = warning, 2 = critical. The API's own severity wins when it is one we know.
pub fn rank(pct: f64, severity: Option<&str>, warn: f64, crit: f64) -> u8 {
    match severity {
        Some("normal") => 0,
        Some("warning") => 1,
        Some("critical" | "exceeded") => 2,
        _ if pct >= crit => 2,
        _ if pct >= warn => 1,
        _ => 0,
    }
}

/// Wakes the poll loop early.
#[derive(Debug, Default)]
pub struct Trigger {
    notify: tokio::sync::Notify,
    token: std::sync::atomic::AtomicBool,
}

impl Trigger {
    pub fn fire(&self, token: bool) {
        if token {
            self.token.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.notify.notify_one();
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub interval: Duration,
    pub auto_refresh_token: bool,
}

pub(crate) fn now_unix() -> i64 {
    now()
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

pub fn cache_path() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".cache"))
        .join("shell42/claude-usage.json")
}

fn credentials_path() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home().join(".claude")).join(".credentials.json")
}

fn read_cache() -> Usage {
    std::fs::read_to_string(cache_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_cache(u: &Usage) {
    let path = cache_path();
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let res = std::fs::create_dir_all(path.parent().unwrap_or(&path))
        .and_then(|()| std::fs::write(&tmp, serde_json::to_vec(u).unwrap_or_default()))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = res {
        log::warn!("{}: {e}", path.display());
        let _ = std::fs::remove_file(&tmp);
    }
}

#[derive(Deserialize)]
struct Creds {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<OAuth>,
}

#[derive(Deserialize)]
struct OAuth {
    #[serde(rename = "accessToken", default)]
    access_token: String,
    #[serde(rename = "expiresAt", default)]
    expires_at: i64,
}

/// Reshapes the API response into rows: `limits[]` when present, else the flat
/// `five_hour`/`seven_day` objects (the array is undocumented and could change shape).
pub fn parse_response(body: &serde_json::Value) -> Vec<Row> {
    let label = |l: &serde_json::Value| {
        let kind = l["kind"].as_str().unwrap_or("limit");
        match kind {
            "session" => "Session (5h)".to_owned(),
            "weekly_all" => "Weekly (all models)".to_owned(),
            "weekly_scoped" => format!("Weekly ({})", l["scope"]["model"]["display_name"].as_str().unwrap_or("scoped")),
            k => k.replace('_', " "),
        }
    };
    let rows: Vec<Row> = body["limits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            Some(Row {
                key: l["kind"].as_str().unwrap_or("limit").to_owned(),
                label: label(l),
                pct: l["percent"].as_f64()?,
                severity: l["severity"].as_str().map(str::to_owned),
                resets_at: l["resets_at"].as_str().map(str::to_owned),
            })
        })
        .collect();
    if !rows.is_empty() {
        return rows;
    }
    [("session", "Session (5h)", "five_hour"), ("weekly_all", "Weekly (all models)", "seven_day")]
        .iter()
        .filter_map(|(key, label, src)| {
            let s = &body[*src];
            Some(Row {
                key: (*key).into(),
                label: (*label).into(),
                pct: s["utilization"].as_f64()?,
                severity: None,
                resets_at: s["resets_at"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

/// One fetch; returns the new cache document (always — failures carry the old limits).
fn fetch(old: &Usage) -> Usage {
    let t = now();
    let fail = |token: Token, err: &str| Usage {
        fetched_at: t,
        ok: false,
        error: Some(err.to_owned()),
        token,
        limits_at: old.limits_at,
        limits: old.limits.clone(),
    };
    let Ok(text) = std::fs::read_to_string(credentials_path()) else { return fail(Token::None, "no Claude credentials") };
    let Some(oauth) = serde_json::from_str::<Creds>(&text).ok().and_then(|c| c.oauth) else {
        return fail(Token::None, "unreadable credentials");
    };
    if oauth.access_token.is_empty() {
        return fail(Token::None, "not logged in");
    }
    if oauth.expires_at / 1000 <= t {
        return fail(Token::Expired, "access token expired");
    }
    let agent = ureq::config::Config::builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let resp = agent
        .get(ENDPOINT)
        .header("Authorization", &format!("Bearer {}", oauth.access_token))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("Accept", "application/json")
        .call();
    let mut resp = match resp {
        Ok(r) => r,
        Err(_) => return fail(Token::Ok, "request failed"),
    };
    match resp.status().as_u16() {
        200 => {}
        429 => return fail(Token::Ok, "rate limited"),
        401 => return fail(Token::Expired, "access token expired"),
        c => return fail(Token::Ok, &format!("HTTP {c}")),
    }
    let body = resp.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let Some(body) = body else { return fail(Token::Ok, "unparseable response") };
    let limits = parse_response(&body);
    if limits.is_empty() {
        return fail(Token::Ok, "no limits reported");
    }
    Usage { fetched_at: t, limits_at: Some(t), ok: true, error: None, token: Token::Ok, limits }
}

/// Runs `claude -p` so Claude Code refreshes and rewrites its own credentials.
async fn refresh_token() -> Result<(), String> {
    let bin = which("claude").unwrap_or_else(|| home().join(".local/bin/claude"));
    let st = tokio::process::Command::new(&bin)
        .args(["-p", "--model", "haiku", "--max-turns", "1", "ok"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|_| "claude CLI not found".to_owned())?;
    if st.success() { Ok(()) } else { Err("token refresh failed".into()) }
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_str()?.split(':').map(|d| PathBuf::from(d).join(name)).find(|p| p.is_file())
}

pub(crate) async fn run(sink: Sink, opts: Options, trigger: std::sync::Arc<Trigger>) {
    let mut cur = read_cache();
    sink(Update::Claude(cur.clone()));
    let mut last_token_refresh: i64 = 0;
    let mut first = true;
    loop {
        if !first {
            tokio::select! {
                _ = tokio::time::sleep(opts.interval) => {}
                _ = trigger.notify.notified() => {
                    if trigger.token.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        sink(Update::Claude(Usage { error: Some("refreshing token…".into()), ..cur.clone() }));
                        if let Err(e) = refresh_token().await {
                            cur.error = Some(e);
                            sink(Update::Claude(cur.clone()));
                            continue;
                        }
                        last_token_refresh = now();
                    } else if now() - cur.fetched_at < 60 {
                        // Opening the popup must not hammer the endpoint.
                        continue;
                    }
                }
            }
        }
        first = false;
        let old = cur.clone();
        cur = tokio::task::spawn_blocking(move || {
            let u = fetch(&old);
            write_cache(&u);
            u
        })
        .await
        .unwrap_or_default();
        sink(Update::Claude(cur.clone()));

        // At most one automatic renewal per 15 min, so a refresh that does not take cannot
        // burn a prompt every poll.
        if cur.token == Token::Expired && opts.auto_refresh_token && now() - last_token_refresh >= 900 {
            last_token_refresh = now();
            match refresh_token().await {
                Ok(()) => {
                    // Fetch again right away with the renewed token.
                    first = true;
                    continue;
                }
                Err(e) => log::warn!("claude: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_limits_array() {
        let b = json!({"limits": [
            {"kind": "session", "percent": 42.0, "severity": "normal", "resets_at": "2026-12-04T15:00:00.123+00:00"},
            {"kind": "weekly_scoped", "percent": 10, "scope": {"model": {"display_name": "Fable"}}},
            {"kind": "weekly_all"}
        ]});
        let r = parse_response(&b);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].label, "Session (5h)");
        assert_eq!(r[1].label, "Weekly (Fable)");
        assert_eq!(r[0].resets_at.as_deref(), Some("2026-12-04T15:00:00.123+00:00"));
    }

    #[test]
    fn falls_back_to_legacy() {
        let b = json!({"five_hour": {"utilization": 5.0, "resets_at": "x"}, "seven_day": {"utilization": 7.0}});
        let r = parse_response(&b);
        assert_eq!(r.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["session", "weekly_all"]);
    }

    #[test]
    fn ranks() {
        assert_eq!(rank(95.0, Some("normal"), 75.0, 90.0), 0);
        assert_eq!(rank(10.0, Some("exceeded"), 75.0, 90.0), 2);
        assert_eq!(rank(80.0, None, 75.0, 90.0), 1);
        assert_eq!(rank(80.0, Some("weird"), 75.0, 90.0), 1);
    }

    #[test]
    fn cache_roundtrip_matches_script_format() {
        let t = r#"{"fetched_at":1,"limits_at":1,"ok":false,"error":"rate limited","token":"expired",
            "limits":[{"key":"session","label":"Session (5h)","pct":3,"severity":null,"resets_at":null}]}"#;
        let u: Usage = serde_json::from_str(t).unwrap();
        assert_eq!(u.token, Token::Expired);
        assert_eq!(u.session().unwrap().pct, 3.0);
    }
}
