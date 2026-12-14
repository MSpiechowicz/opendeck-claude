//! Claude plan usage: the 5-hour session limit, the weekly limit and the weekly Fable
//! limit, as Claude Code's own `/usage` shows them.
//!
//! The numbers come from Anthropic's usage endpoint, asked with the login Claude Code
//! keeps on disk. Renew expired credentials even when Claude Code is idle.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// How often the numbers are read without a key press.
const EVERY: Duration = Duration::from_secs(180);
/// Key presses closer together than this do not ask again (CLAUDE_USAGE_MIN_GAP_SECS
/// changes it, for the tests).
fn min_gap() -> Duration {
	Duration::from_secs(std::env::var("CLAUDE_USAGE_MIN_GAP_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(20))
}
/// After "too many requests", wait this long.
const BACKOFF: Duration = Duration::from_secs(600);

/// One limit: how much of it is used and when it starts over.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
	/// 0..100 (can pass 100 when over the limit)
	pub percent: f64,
	/// Unix seconds, if the server said
	pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
	pub session: Option<Window>,
	pub weekly: Option<Window>,
	pub fable: Option<Window>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
	/// No Claude Code login on this computer
	NoLogin,
	/// The token ran out and Claude Code has not refreshed it yet
	Expired,
	/// The server turned the token down
	Rejected,
	/// No answer, or an answer we could not read
	Offline(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
	/// The last numbers read, and when (unix seconds)
	pub usage: Option<Usage>,
	pub read_at: Option<i64>,
	/// Why the last read failed (the old numbers stay)
	pub problem: Option<Problem>,
	/// false until the first read finished
	pub done: bool,
	/// "max", "pro"… from the login
	pub plan: Option<String>,
}

pub fn now_secs() -> i64 {
	SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ---- time ----

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
	let y = if m <= 2 { y - 1 } else { y };
	let era = if y >= 0 { y } else { y - 399 } / 400;
	let yoe = y - era * 400;
	let mp = (m + 9) % 12;
	let doy = (153 * mp + 2) / 5 + d - 1;
	let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
	era * 146097 + doe - 719468
}

/// RFC 3339 time -> unix seconds: `2026-12-10T19:50:00.007941+00:00`, `...Z`.
pub fn parse_time(s: &str) -> Option<i64> {
	let b = s.as_bytes();
	if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
		return None;
	}
	let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
	let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
	let mut rest = &s[19..];
	if let Some(r) = rest.strip_prefix('.') {
		rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
	}
	let offset = match rest {
		"" | "Z" | "z" => 0,
		r if r.len() == 6 && (r.starts_with('+') || r.starts_with('-')) => {
			let sign = if r.starts_with('-') { -1 } else { 1 };
			sign * (r.get(1..3)?.parse::<i64>().ok()? * 3600 + r.get(4..6)?.parse::<i64>().ok()? * 60)
		}
		_ => return None,
	};
	Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + se - offset)
}

/// Time left as the keys show it: "38m", "4h 21m", "5d 14h".
pub fn short_duration(secs: i64) -> String {
	let m = (secs.max(0) + 59) / 60; // round up: "0m" only when it is over
	if m >= 1440 {
		format!("{}d {}h", m / 1440, m % 1440 / 60)
	} else if m >= 60 {
		format!("{}h {}m", m / 60, m % 60)
	} else {
		format!("{m}m")
	}
}

// ---- the reply ----

fn window(v: &Value, percent_key: &str) -> Option<Window> {
	let percent = v.get(format!("{percent_key}_precise")).and_then(Value::as_f64).or_else(|| v.get(percent_key).and_then(Value::as_f64))?;
	Some(Window { percent: percent.max(0.0), resets_at: v.get("resets_at").and_then(Value::as_str).and_then(parse_time) })
}

/// The name of what a scoped limit is limited to ("Fable"), from `scope.model` or `scope.surface`.
fn scope_name(scope: &Value) -> Option<&str> {
	[&scope["model"], &scope["surface"]].into_iter().find_map(|p| p.get("display_name").and_then(Value::as_str).or(p.as_str()))
}

/// Reads the usage endpoint's reply. The `limits` list is preferred (it also carries the
/// weekly Fable limit); the older `five_hour` / `seven_day[_model]` keys are the fallback.
pub fn parse(body: &Value) -> Usage {
	let mut u = Usage::default();
	if let Some(list) = body["limits"].as_array() {
		for l in list {
			let scope = &l["scope"];
			let name = if scope.is_null() { None } else { Some(scope_name(scope)) };
			let Some(w) = window(l, "percent") else { continue };
			match (l["group"].as_str(), name) {
				(Some("session"), None) => u.session = Some(w),
				(Some("weekly"), None) => u.weekly = Some(w),
				(Some("weekly"), Some(Some(n))) if n.eq_ignore_ascii_case("fable") => u.fable = Some(w),
				_ => {}
			}
		}
	}
	if u.session.is_none() {
		u.session = window(&body["five_hour"], "utilization");
	}
	if u.weekly.is_none() {
		u.weekly = window(&body["seven_day"], "utilization");
	}
	if u.fable.is_none() {
		u.fable = window(&body["seven_day_fable"], "utilization");
	}
	u
}

// ---- the login ----

struct Login {
	token: String,
	expires_at: Option<i64>, // unix seconds
	plan: Option<String>,
}

fn credentials_path() -> PathBuf {
	let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
		.map(PathBuf::from)
		.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude"));
	dir.join(".credentials.json")
}

fn read_login(path: &std::path::Path) -> Option<Login> {
	let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
	let o = &v["claudeAiOauth"];
	Some(Login {
		token: o["accessToken"].as_str().filter(|t| !t.is_empty())?.to_string(),
		expires_at: o["expiresAt"].as_i64().map(|ms| ms / 1000),
		plan: o["subscriptionType"].as_str().map(String::from),
	})
}

fn expired(login: &Login) -> bool {
	login.expires_at.is_some_and(|e| e <= now_secs())
}

fn current_login(agent: &ureq::Agent) -> Option<Login> {
	let path = credentials_path();
	let login = read_login(&path)?;
	if !expired(&login) || std::env::var_os("CLAUDE_USAGE_URL").is_some() {
		return Some(login);
	}
	renew(&path, |token| {
		let body = serde_json::json!({
			"grant_type": "refresh_token",
			"refresh_token": token,
			"client_id": "9d1c250a-e61b-44d9-88ed-5944d1962f5e"
		});
		let mut response = agent.post("https://platform.claude.com/v1/oauth/token")
			.header("Content-Type", "application/json")
			.send(body.to_string().as_str()).ok()?;
		if response.status().as_u16() != 200 {
			log::warn!("Claude login renewal returned HTTP {}", response.status());
			return None;
		}
		serde_json::from_str(&response.body_mut().read_to_string().ok()?).ok()
	});
	read_login(&path)
}

fn renew(path: &std::path::Path, exchange: impl FnOnce(&str) -> Option<Value>) -> Option<()> {
	use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};

	// Serialize plugin readers, including --usage. Recheck after acquiring the lock.
	let dir = path.parent()?;
	let guard = fs::File::open(dir).ok()?;
	guard.try_lock().ok()?;
	if path.is_symlink() || dir.join(".oauth_refresh.lock").exists() {
		return None;
	}
	let original = fs::read(path).ok()?;
	let mut doc: Value = serde_json::from_slice(&original).ok()?;
	let oauth = &doc["claudeAiOauth"];
	if oauth["expiresAt"].as_i64()? / 1000 > now_secs() {
		return None;
	}
	let token = oauth["refreshToken"].as_str().filter(|s| !s.is_empty())?.to_owned();
	// Verify we can create a private replacement before requesting rotation.
	let temp = dir.join(format!(".credentials.{}.tmp", std::process::id()));
	let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp).ok()?;
	let result = (|| {
		let reply = exchange(&token)?;
		let oauth = &mut doc["claudeAiOauth"];
		let access = reply["access_token"].as_str().filter(|s| !s.is_empty())?;
		let expires = reply["expires_in"].as_i64().filter(|n| *n > 0)?;
		oauth["accessToken"] = access.into();
		oauth["expiresAt"] = now_secs().checked_add(expires)?.checked_mul(1000)?.into();
		if let Some(next) = reply["refresh_token"].as_str().filter(|s| !s.is_empty()) {
			oauth["refreshToken"] = next.into();
			if let Some(ttl) = reply["refresh_token_expires_in"].as_i64() {
				oauth["refreshTokenExpiresAt"] = now_secs().checked_add(ttl)?.checked_mul(1000)?.into();
			}
		}
		file.write_all(doc.to_string().as_bytes()).ok()?;
		file.sync_all().ok()?;
		// Claude Code may have signed in or refreshed during the network call.
		if fs::read(path).ok()? != original || dir.join(".oauth_refresh.lock").exists() {
			return None;
		}
		fs::rename(&temp, path).ok()
	})();
	if result.is_none() {
		let _ = fs::remove_file(temp);
	}
	result
}

// ---- reading ----

fn agent() -> ureq::Agent {
	// ring as the TLS crypto backend for the whole process (a second call is a no-op).
	// rustls marks ring deprecated (no post-quantum key exchange); it is kept because it
	// cross-compiles with plain gcc, unlike aws-lc, and a usage reading needs no more.
	#[allow(deprecated)]
	let _ = rustls::crypto::ring::default_provider().install_default();
	ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).max_redirects(0).http_status_as_error(false).build().into()
}

enum Outcome {
	Read(Usage),
	Failed(Problem),
	/// 429: keep the old numbers and wait longer
	Busy,
}

fn read(agent: &ureq::Agent, login: &Login) -> Outcome {
	let url = std::env::var("CLAUDE_USAGE_URL").unwrap_or_else(|_| URL.into());
	let resp = agent
		.get(&url)
		.header("Authorization", &format!("Bearer {}", login.token))
		.header("anthropic-beta", "oauth-2025-04-20")
		.header("User-Agent", "opendeck-claude-usage")
		.call();
	let mut resp = match resp {
		Ok(r) => r,
		Err(e) => return Outcome::Failed(Problem::Offline(e.to_string())),
	};
	match resp.status().as_u16() {
		200 => {}
		401 | 403 => return Outcome::Failed(Problem::Rejected),
		429 => return Outcome::Busy,
		code => return Outcome::Failed(Problem::Offline(format!("HTTP {code}"))),
	}
	match resp.body_mut().read_to_string().ok().and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
		Some(body) => {
			let u = parse(&body);
			if u.session.is_none() && u.weekly.is_none() {
				Outcome::Failed(Problem::Offline("no limits in the reply".into()))
			} else {
				Outcome::Read(u)
			}
		}
		None => Outcome::Failed(Problem::Offline("unreadable reply".into())),
	}
}

pub enum Job {
	/// Read now (a key press); answers when done.
	Refresh(tokio::sync::oneshot::Sender<()>),
}

/// Starts the reader thread. `on_change` runs (on that thread) after every read.
pub fn start(on_change: impl Fn(Snapshot) + Send + 'static) -> mpsc::Sender<Job> {
	let (tx, rx) = mpsc::channel::<Job>();
	std::thread::Builder::new()
		.name("usage".into())
		.spawn(move || {
			let agent = agent();
			let mut snap = Snapshot::default();
			let mut last: Option<Instant> = None;
			let mut wait = Duration::ZERO;
			loop {
				let job = match rx.recv_timeout(wait) {
					Ok(Job::Refresh(done)) => Some(done),
					Err(mpsc::RecvTimeoutError::Timeout) => None,
					Err(mpsc::RecvTimeoutError::Disconnected) => return,
				};
				let pressed = job.is_some();
				if !(pressed && last.is_some_and(|t| t.elapsed() < min_gap())) {
					wait = EVERY;
					last = Some(Instant::now());
					match current_login(&agent) {
						None => snap.problem = Some(Problem::NoLogin),
						Some(login) if expired(&login) => {
							snap.plan = login.plan;
							snap.problem = Some(Problem::Expired);

						}
						Some(login) => {
							snap.plan = login.plan.clone();
							match read(&agent, &login) {
								Outcome::Read(u) => {
									snap.usage = Some(u);
									snap.read_at = Some(now_secs());
									snap.problem = None;
								}
								Outcome::Failed(p) => {
									log::warn!("usage: {p:?}");
									snap.problem = Some(p);
								}
								Outcome::Busy => wait = BACKOFF,
							}
						}
					}
					snap.done = true;
					on_change(snap.clone());
				} else {
					// pressed again too soon: wait out the rest of the gap
					wait = last.map_or(EVERY, |t| EVERY.saturating_sub(t.elapsed()));
				}
				if let Some(done) = job {
					let _ = done.send(());
				}
			}
		})
		.expect("usage thread");
	tx
}

/// Reads once, for `--usage`.
pub fn read_once() -> Result<(Usage, Option<String>), Problem> {
	let agent = agent();
	let login = current_login(&agent).ok_or(Problem::NoLogin)?;
	if expired(&login) {
		return Err(Problem::Expired);
	}
	match read(&agent, &login) {
		Outcome::Read(u) => Ok((u, login.plan)),
		Outcome::Failed(p) => Err(p),
		Outcome::Busy => Err(Problem::Offline("too many requests".into())),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	#[test]
	fn idle_login_renewal() {
		use std::{fs, os::unix::fs::PermissionsExt};
		let dir = std::env::temp_dir().join(format!("claude-renew-{}", std::process::id()));
		fs::create_dir(&dir).unwrap();
		let path = dir.join(".credentials.json");
		let original = json!({"other":42,"claudeAiOauth":{"accessToken":"old","refreshToken":"secret","expiresAt":0,"subscriptionType":"max"}}).to_string();
		fs::write(&path, &original).unwrap();
		let reply = json!({"access_token":"new","refresh_token":"rotated","expires_in":3600});
		assert!(renew(&path, |_| Some(json!({}))).is_none());
		assert_eq!(fs::read_to_string(&path).unwrap(), original);
		renew(&path, |token| {
			assert_eq!(token, "secret");
			Some(reply.clone())
		}).unwrap();
		let login = read_login(&path).unwrap();
		assert!(!expired(&login));
		assert_eq!(login.token, "new");
		assert_eq!(login.plan.as_deref(), Some("max"));
		assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
		let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
		assert_eq!(saved["other"], 42);
		assert_eq!(saved["claudeAiOauth"]["refreshToken"], "rotated");
		renew(&path, |_| panic!("still valid"));
		fs::write(&path, original).unwrap();
		assert!(renew(&path, |_| {
			fs::write(&path, "changed").unwrap();
			Some(reply)
		}).is_none());
		assert_eq!(fs::read_to_string(&path).unwrap(), "changed");
		fs::remove_file(path).unwrap();
		fs::remove_dir(dir).unwrap();
	}


	#[test]
	fn times() {
		assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
		assert_eq!(parse_time("2026-12-10T19:50:00.007941+00:00"), Some(1_796_932_200));
		assert_eq!(parse_time("2026-12-10T21:50:00+02:00"), Some(1_796_932_200));
		assert_eq!(parse_time("yesterday"), None);
		assert_eq!(short_duration(38 * 60), "38m");
		assert_eq!(short_duration(4 * 3600 + 21 * 60), "4h 21m");
		assert_eq!(short_duration(5 * 86400 + 14 * 3600 + 5), "5d 14h");
		assert_eq!(short_duration(-5), "0m");
		assert_eq!(short_duration(1), "1m");
	}

	#[test]
	fn reads_the_limits_list() {
		let r = "2026-12-16T06:00:00+00:00";
		let u = parse(&json!({
			"five_hour": { "utilization": 99.0, "resets_at": r },
			"limits": [
				{ "kind": "session", "group": "session", "percent": 23, "percent_precise": 22.7, "resets_at": "2026-12-10T19:50:00+00:00", "scope": null },
				{ "kind": "weekly_scoped", "group": "weekly", "percent": 12, "resets_at": r, "scope": { "model": { "id": null, "display_name": "Fable" }, "surface": null } },
				{ "kind": "weekly_all", "group": "weekly", "percent": 36, "resets_at": r, "scope": null },
				{ "kind": "weekly_scoped", "group": "weekly", "percent": 5, "resets_at": r, "scope": { "model": null, "surface": null } },
				{ "kind": "monthly_all", "group": "monthly", "percent": 1, "resets_at": r, "scope": null }
			]
		}));
		assert_eq!(u.session, Some(Window { percent: 22.7, resets_at: Some(1_796_932_200) }));
		assert_eq!(u.weekly.unwrap().percent, 36.0);
		assert_eq!(u.fable.unwrap().percent, 12.0);
	}

	#[test]
	fn falls_back_to_the_older_keys() {
		let u = parse(&json!({
			"five_hour": { "utilization": 23.0, "resets_at": "2026-12-10T19:50:00+00:00" },
			"seven_day": { "utilization": 36.0, "utilization_precise": 35.7, "resets_at": null },
			"seven_day_opus": null
		}));
		assert_eq!(u.session.unwrap().percent, 23.0);
		assert_eq!(u.weekly, Some(Window { percent: 35.7, resets_at: None }));
		assert_eq!(u.fable, None);
	}
}
