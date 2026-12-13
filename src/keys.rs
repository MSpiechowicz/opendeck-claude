//! Per-key state: which limit the key shows and how. A press reads the numbers again.

use serde_json::{Map, Value, json};

use crate::render::{self, Anim, Model, PRESS_MS, js_round};
use crate::usage::{Problem, Snapshot, Window, short_duration};

pub const PREFIX: &str = "io.github.mspiechowicz.claude.";
/// Numbers older than this are shown as offline.
const STALE_SECS: i64 = 15 * 60;

pub fn key_color(value: &Value) -> &str {
	value.as_str()
		.filter(|s| s.len() == 7 && s.starts_with('#') && s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit))
		.unwrap_or(render::ACC)
}

pub fn with_defaults(settings: &Value) -> Map<String, Value> {
	let Value::Object(mut m) = json!({ "show": "used" }) else { unreachable!() };
	if let Some(s) = settings.as_object() {
		m.extend(s.iter().map(|(k, v)| (k.clone(), v.clone())));
	}
	m.insert("color".into(), Value::from(key_color(&settings["color"])));
	m
}

pub fn problem_text(p: &Problem) -> &'static str {
	match p {
		Problem::NoLogin => "No login",
		Problem::Expired => "Login expired",
		Problem::Rejected => "Log in again",
		Problem::Offline(_) => "Offline",
	}
}

pub struct Key {
	/// session, weekly, fable
	pub kind: String,
	pub settings: Map<String, Value>,
	pub press_at: f64, // ms; 0 = no press animation running
	pub failed: bool,
	last_svg: String,
	level: Option<f64>, // the ring as shown (eased towards the real value)
}

impl Key {
	pub fn new(action_uuid: &str, settings: &Value) -> Self {
		let kind = action_uuid.strip_prefix(PREFIX).unwrap_or(action_uuid).to_string();
		Self { kind, settings: with_defaults(settings), press_at: 0.0, failed: false, last_svg: String::new(), level: None }
	}

	pub fn set_settings(&mut self, settings: &Value) {
		self.settings = with_defaults(settings);
	}

	fn shows_left(&self) -> bool {
		self.settings.get("show").and_then(Value::as_str) == Some("left")
	}

	fn window<'a>(&self, snap: &'a Snapshot) -> Option<&'a Window> {
		let u = snap.usage.as_ref()?;
		match self.kind.as_str() {
			"session" => u.session.as_ref(),
			"weekly" => u.weekly.as_ref(),
			_ => u.fable.as_ref(),
		}
	}

	/// (used %, reset time) as of `now`: a window past its reset time has started over.
	fn used(&self, snap: &Snapshot, now: i64) -> Option<(f64, Option<i64>)> {
		let w = self.window(snap)?;
		match w.resets_at {
			Some(t) if t <= now => Some((0.0, None)),
			t => Some((w.percent, t)),
		}
	}

	fn real_level(&self, snap: &Snapshot, now: i64) -> f64 {
		let used = self.used(snap, now).map_or(0.0, |(u, _)| u);
		(if self.shows_left() { 100.0 - used } else { used } / 100.0).clamp(0.0, 1.0)
	}

	pub fn model(&self, snap: &Snapshot, now: i64) -> Model {
		let mut m = Model { kind: self.kind.clone(), left: self.shows_left(), color: key_color(&self.settings["color"]).into(), ..Default::default() };
		let msg = |big: &str, small: &str| Some((big.to_string(), small.to_string()));
		if !snap.done {
			m.message = msg("…", "Reading…");
			return m;
		}
		if snap.usage.is_none() {
			m.message = msg("—", snap.problem.as_ref().map_or("No data", problem_text));
			return m;
		}
		let Some((used, resets_at)) = self.used(snap, now) else {
			m.message = msg("—", if self.kind == "fable" { "No limit now" } else { "No data" });
			return m;
		};
		m.used = used;
		m.percent = js_round(if m.left { (100.0 - used).max(0.0) } else { used }) as i64;
		m.level = self.level.unwrap_or_else(|| self.real_level(snap, now));
		m.resets_in = resets_at.map(|t| short_duration(t - now));
		m.stale = snap.problem.is_some() && snap.read_at.is_none_or(|t| now - t > STALE_SECS);
		m
	}

	/// Whether the key still needs frames: a press, or the ring easing in.
	pub fn animating(&self, snap: &Snapshot, now: i64) -> bool {
		self.press_at > 0.0 || self.level.is_some_and(|l| (l - self.real_level(snap, now)).abs() > 0.002)
	}

	pub fn step(&mut self, snap: &Snapshot, now: i64, dt: f64) {
		let t = self.real_level(snap, now);
		let mut l = self.level.map_or(t, |l| l + (t - l) * (dt * 10.0).min(1.0));
		if (l - t).abs() < 0.002 {
			l = t;
		}
		self.level = Some(l);
	}

	fn anim(&mut self, now_ms: f64) -> Anim {
		if self.press_at == 0.0 {
			return Anim::IDLE;
		}
		let k = (now_ms - self.press_at) / PRESS_MS;
		if k >= 1.0 {
			self.press_at = 0.0;
			self.failed = false;
			return Anim::IDLE;
		}
		Anim { k, failed: self.failed }
	}

	/// The key's image as a data URL, if it changed (or `force`).
	pub fn render(&mut self, snap: &Snapshot, force: bool, now_ms: f64) -> Option<String> {
		let m = self.model(snap, (now_ms / 1000.0) as i64);
		let a = self.anim(now_ms);
		let svg = render::render_key(&m, a);
		if !force && svg == self.last_svg {
			return None;
		}
		let url = format!("data:image/svg+xml;base64,{}", base64(svg.as_bytes()));
		self.last_svg = svg;
		Some(url)
	}

	pub fn start_press(&mut self, now_ms: f64) {
		self.press_at = now_ms;
		self.failed = false;
	}

	pub fn fail(&mut self, now_ms: f64) {
		self.failed = true;
		self.press_at = now_ms;
	}

	/// The settings panel's view.
	pub fn status(&self, snap: &Snapshot) -> Value {
		let w = |w: &Option<Window>| w.as_ref().map(|w| json!({ "percent": w.percent, "resetsAt": w.resets_at }));
		let u = snap.usage.clone().unwrap_or_default();
		json!({
			"type": "status", "kind": self.kind, "settings": self.settings, "plan": snap.plan, "readAt": snap.read_at,
			"problem": snap.problem.as_ref().map(|p| match p { Problem::Offline(e) => format!("Offline: {e}"), p => problem_text(p).to_string() }),
			"session": w(&u.session), "weekly": w(&u.weekly), "fable": w(&u.fable),
		})
	}
}

pub fn base64(data: &[u8]) -> String {
	const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
	let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
	for c in data.chunks(3) {
		let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
		out.push(T[(n >> 18) as usize & 63] as char);
		out.push(T[(n >> 12) as usize & 63] as char);
		out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
		out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::usage::Usage;

	const NOW: i64 = 1_000_000;

	fn snap() -> Snapshot {
		Snapshot {
			usage: Some(Usage {
				session: Some(Window { percent: 22.7, resets_at: Some(NOW + 4 * 3600 + 21 * 60) }),
				weekly: Some(Window { percent: 36.0, resets_at: Some(NOW - 1) }),
				fable: None,
			}),
			read_at: Some(NOW),
			problem: None,
			done: true,
			plan: Some("max".into()),
		}
	}

	fn key(kind: &str, settings: Value) -> Key {
		Key::new(&format!("{PREFIX}{kind}"), &settings)
	}

	#[test]
	fn color_defaults_and_validation() {
		for settings in [json!({}), json!({"color":"#fff"}), json!({"color":"url(x)"})] {
			assert_eq!(key("session", settings).model(&snap(), NOW).color, "#d97757");
		}
	}

	#[test]
	fn shows_used_or_left() {
		let m = key("session", json!({})).model(&snap(), NOW);
		assert_eq!((m.percent, m.resets_in.as_deref()), (23, Some("4h 21m")));
		let m = key("session", json!({ "show": "left" })).model(&snap(), NOW);
		assert_eq!(m.percent, 77);
		assert!((m.level - 0.773).abs() < 0.001);
	}

	#[test]
	fn a_window_past_its_reset_starts_over() {
		let m = key("weekly", json!({})).model(&snap(), NOW);
		assert_eq!((m.percent, m.resets_in), (0, None));
	}

	#[test]
	fn messages() {
		assert_eq!(key("fable", json!({})).model(&snap(), NOW).message.unwrap().1, "No limit now");
		let none = Snapshot { done: true, problem: Some(Problem::NoLogin), ..Default::default() };
		assert_eq!(key("session", json!({})).model(&none, NOW).message.unwrap().1, "No login");
		let mut old = snap();
		old.problem = Some(Problem::Offline("x".into()));
		assert!(!key("session", json!({})).model(&old, NOW + 60).stale);
		assert!(key("session", json!({})).model(&old, NOW + STALE_SECS + 1).stale);
	}
}
