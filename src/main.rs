//! Claude Usage for OpenDeck: keys for the Claude plan limits (5-hour, weekly and the
//! weekly Fable limit), with the percentage used and the time until each starts over.
//!
//! Built on the OpenAction API crate. Frames are SVGs pushed with setImage. One reader
//! thread asks Anthropic's usage endpoint every few minutes (see usage.rs).

mod keys;
mod render;
mod usage;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, mpsc};
use std::time::Duration;

use openaction::{Action, Instance, OpenActionResult, async_trait, get_instance, run};
use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use keys::Key;
use usage::{Job, Snapshot};

const TICK: Duration = Duration::from_millis(33);
/// The reset countdowns are redrawn this often.
const CLOCK_MS: f64 = 15_000.0;

pub const KINDS: [&str; 3] = ["session", "weekly", "fable"];

struct State {
	snap: Snapshot,
	keys: HashMap<String, Key>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State { snap: Snapshot::default(), keys: HashMap::new() }));
static KEY_IDS: AtomicU64 = AtomicU64::new(1);
static KEY_ID: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
static READER: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
static CHANGED: Notify = Notify::const_new();

fn state() -> MutexGuard<'static, State> {
	STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> f64 {
	std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

/// Reads the numbers again (unless that just happened) and waits for it.
async fn refresh() {
	let (tx, rx) = oneshot::channel();
	if let Some(r) = READER.get() {
		let _ = r.lock().unwrap_or_else(|e| e.into_inner()).send(Job::Refresh(tx));
	}
	let _ = rx.await;
}

async fn set_image(context: String, image: String) {
	if let Some(instance) = get_instance(context).await
		&& let Err(e) = instance.set_image(Some(image), Some(0)).await
	{
		log::error!("setImage: {e}");
	}
}

async fn render_one(context: &str, force: bool) {
	let image = {
		let mut st = state();
		let State { snap, keys } = &mut *st;
		keys.get_mut(context).and_then(|k| k.render(snap, force, now_ms()))
	};
	if let Some(image) = image {
		set_image(context.into(), image).await;
	}
}

async fn render_all(force: bool) {
	let images: Vec<(String, String)> = {
		let mut st = state();
		let State { snap, keys } = &mut *st;
		let now = now_ms();
		keys.iter_mut().filter_map(|(ctx, k)| k.render(snap, force, now).map(|img| (ctx.clone(), img))).collect()
	};
	for (ctx, image) in images {
		set_image(ctx, image).await;
	}
}

struct Handler;

impl Handler {
	async fn will_appear(&self, instance: &Instance, settings: &Value) -> OpenActionResult<()> {
		let ctx = instance.instance_id.clone();
		let id = KEY_IDS.fetch_add(1, Ordering::Relaxed);
		state().keys.insert(ctx.clone(), Key::new(&instance.action_uuid, settings));
		KEY_ID.lock().unwrap_or_else(|e| e.into_inner()).insert(ctx.clone(), id);
		instance.set_title(Some(""), Some(0)).await?;
		render_one(&ctx, true).await;
		// OpenDeck may put the action's default image up just after this (a freshly dragged
		// key), so send the live image again a little later, twice.
		tokio::spawn(async move {
			let mut waited = Duration::ZERO;
			for at in [Duration::from_millis(400), Duration::from_millis(1200)] {
				tokio::time::sleep(at.saturating_sub(waited)).await;
				waited = at;
				if KEY_ID.lock().unwrap_or_else(|e| e.into_inner()).get(&ctx) == Some(&id) {
					render_one(&ctx, true).await;
				}
			}
		});
		Ok(())
	}

	async fn will_disappear(&self, instance: &Instance) -> OpenActionResult<()> {
		state().keys.remove(&instance.instance_id);
		KEY_ID.lock().unwrap_or_else(|e| e.into_inner()).remove(&instance.instance_id);
		Ok(())
	}

	/// A press reads the numbers again; the key flashes red if that failed.
	async fn key_down(&self, instance: &Instance) -> OpenActionResult<()> {
		let ctx = instance.instance_id.clone();
		match state().keys.get_mut(&ctx) {
			Some(k) => k.start_press(now_ms()),
			None => return Ok(()),
		}
		tokio::spawn(async move {
			refresh().await;
			let failed = state().snap.problem.is_some();
			if failed && let Some(k) = state().keys.get_mut(&ctx) {
				k.fail(now_ms());
			}
			render_all(false).await;
		});
		Ok(())
	}

	async fn did_receive_settings(&self, instance: &Instance, settings: &Value) -> OpenActionResult<()> {
		let found = state().keys.get_mut(&instance.instance_id).map(|k| k.set_settings(settings)).is_some();
		if found {
			render_one(&instance.instance_id, true).await;
		}
		Ok(())
	}

	async fn send_to_plugin(&self, instance: &Instance, payload: &Value) -> OpenActionResult<()> {
		let ctx = instance.instance_id.clone();
		match payload["type"].as_str() {
			Some("status") => {
				let status = {
					let st = state();
					st.keys.get(&ctx).map(|k| k.status(&st.snap))
				};
				if let Some(status) = status {
					instance.send_to_property_inspector(status).await?;
				}
			}
			Some("settings") if payload["settings"].is_object() => {
				let settings = {
					let mut st = state();
					let Some(k) = st.keys.get_mut(&ctx) else { return Ok(()) };
					k.set_settings(&payload["settings"]);
					k.settings.clone()
				};
				instance.set_settings(&settings).await?;
				render_one(&ctx, true).await;
			}
			Some("showAll") if payload["show"].is_string() => {
				let color = payload.get("color").map(keys::key_color);
				let changed: Vec<(String, serde_json::Map<String, Value>)> = {
					let mut st = state();
					st.keys
						.iter_mut()
						.map(|(c, k)| {
							k.settings.insert("show".into(), payload["show"].clone());
							if let Some(color) = color {
								k.settings.insert("color".into(), Value::from(color));
							}
							(c.clone(), k.settings.clone())
						})
						.collect()
				};
				for (c, settings) in changed {
					if let Some(other) = get_instance(c.clone()).await {
						other.set_settings(&settings).await?;
					}
					render_one(&c, true).await;
				}
			}
			_ => {}
		}
		Ok(())
	}
}

static HANDLER: Handler = Handler;

macro_rules! actions {
	($($ty:ident = $uuid:literal),* $(,)?) => {
		$(
			struct $ty;
			#[async_trait]
			impl Action for $ty {
				const UUID: &'static str = $uuid;
				type Settings = Value;
				async fn will_appear(&self, i: &Instance, s: &Value) -> OpenActionResult<()> { HANDLER.will_appear(i, s).await }
				async fn will_disappear(&self, i: &Instance, _: &Value) -> OpenActionResult<()> { HANDLER.will_disappear(i).await }
				async fn key_down(&self, i: &Instance, _: &Value) -> OpenActionResult<()> { HANDLER.key_down(i).await }
				async fn did_receive_settings(&self, i: &Instance, s: &Value) -> OpenActionResult<()> { HANDLER.did_receive_settings(i, s).await }
				async fn send_to_plugin(&self, i: &Instance, _: &Value, p: &Value) -> OpenActionResult<()> { HANDLER.send_to_plugin(i, p).await }
			}
		)*
		async fn register_actions() { $(openaction::register_action($ty).await;)* }
	};
}

actions! {
	Session = "io.github.mspiechowicz.claude.session",
	Weekly = "io.github.mspiechowicz.claude.weekly",
	Fable = "io.github.mspiechowicz.claude.fable",
}

/// Frames for keys that animate, and the countdowns every few seconds.
async fn tick_loop() {
	let mut timer = tokio::time::interval(TICK);
	timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
	let (mut last_tick, mut last_clock) = (now_ms(), now_ms());
	loop {
		timer.tick().await;
		let now = now_ms();
		let dt = (now - last_tick) / 1000.0;
		last_tick = now;
		let secs = (now / 1000.0) as i64;
		let images: Vec<(String, String)> = {
			let mut st = state();
			let State { snap, keys } = &mut *st;
			keys.iter_mut()
				.filter(|(_, k)| k.animating(snap, secs))
				.filter_map(|(ctx, k)| {
					k.step(snap, secs, dt);
					k.render(snap, false, now).map(|img| (ctx.clone(), img))
				})
				.collect()
		};
		for (ctx, image) in images {
			set_image(ctx, image).await;
		}
		if now - last_clock >= CLOCK_MS {
			last_clock = now;
			render_all(false).await; // only keys whose text changed are sent
		}
	}
}

async fn watch_usage() {
	loop {
		CHANGED.notified().await;
		render_all(false).await;
	}
}

struct StderrLog;
impl log::Log for StderrLog {
	fn enabled(&self, m: &log::Metadata) -> bool {
		m.level() <= log::Level::Warn
	}
	fn log(&self, r: &log::Record) {
		if self.enabled(r.metadata()) {
			eprintln!("[claude-usage] {}: {}", r.level(), r.args());
		}
	}
	fn flush(&self) {}
}

/// Developer commands for tools/ and tests; OpenDeck never passes these.
///   --usage         reads the limits once and prints them as JSON
///   --icons <dir>   writes the plugin and action icons (SVG) into the plugin folder
///   --render-key    reads JSON lines (kind, used, resetsIn, left, stale, message), prints SVGs
fn dev_command(args: &[String]) -> bool {
	use std::io::{BufRead, Write};
	match args.get(1).map(String::as_str) {
		Some("--usage") => {
			let w = |w: &Option<usage::Window>| w.as_ref().map(|w| serde_json::json!({ "percent": w.percent, "resetsAt": w.resets_at }));
			match usage::read_once() {
				Ok((u, plan)) => println!("{}", serde_json::json!({ "plan": plan, "session": w(&u.session), "weekly": w(&u.weekly), "fable": w(&u.fable) })),
				Err(p) => println!("{}", serde_json::json!({ "problem": format!("{p:?}") })),
			}
			true
		}
		Some("--icons") => {
			let dir = std::path::Path::new(args.get(2).map(String::as_str).unwrap_or("."));
			std::fs::create_dir_all(dir.join("icons")).expect("icons folder");
			std::fs::write(dir.join("icon.svg"), render::plugin_icon()).expect("icon.svg");
			for k in KINDS {
				std::fs::write(dir.join(format!("icons/{k}.svg")), render::list_icon(k)).expect("list icon");
				std::fs::write(dir.join(format!("icons/key-{k}.svg")), render::render_key(&render::sample(k), render::Anim::IDLE)).expect("key icon");
			}
			true
		}
		Some("--render-key") => {
			let out = &mut std::io::stdout().lock();
			for line in std::io::stdin().lock().lines().map_while(Result::ok) {
				let v: Value = serde_json::from_str(&line).unwrap_or_default();
				let mut m = render::sample(v["kind"].as_str().unwrap_or("session"));
				if let Some(u) = v["used"].as_f64() {
					m.used = u;
					m.percent = render::js_round(u) as i64;
					m.level = (u / 100.0).min(1.0);
				}
				if let Some(t) = v["resetsIn"].as_str() {
					m.resets_in = Some(t.into());
				}
				m.stale = v["stale"].as_bool().unwrap_or(false);
				if let Some(msg) = v["message"].as_str() {
					m.message = Some(("—".into(), msg.into()));
				}
				let _ = writeln!(out, "{}", render::render_key(&m, render::Anim::IDLE));
			}
			true
		}
		_ => false,
	}
}

fn main() {
	let args: Vec<String> = std::env::args().collect();
	if dev_command(&args) {
		return;
	}
	tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(plugin(args));
}

async fn plugin(args: Vec<String>) {
	let _ = log::set_logger(&StderrLog).map(|()| log::set_max_level(log::LevelFilter::Warn));
	let tx = usage::start(|snap| {
		state().snap = snap;
		CHANGED.notify_one();
	});
	let _ = READER.set(Mutex::new(tx));
	register_actions().await;
	tokio::spawn(watch_usage());
	tokio::spawn(tick_loop());
	if let Err(e) = run(args).await {
		log::error!("{e}");
		std::process::exit(1);
	}
}
