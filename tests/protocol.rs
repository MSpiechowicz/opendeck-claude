//! Plays OpenDeck: a local WebSocket server starts the real plugin binary with the
//! usual CLI flags and checks what it sends back. A fake usage server (plain HTTP on
//! localhost) and a fake Claude Code login in a temp folder stand in for Anthropic, so
//! the test never touches the real account.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Ws = WebSocketStream<tokio::net::TcpStream>;

const PREFIX: &str = "io.github.mspiechowicz.claude";

/// What the fake server answers: (status, body), and the Authorization headers it saw.
struct Fake {
	reply: (u16, String),
	auth: Vec<String>,
}

fn usage(session: f64, fable: Option<f64>) -> String {
	let mut limits = vec![
		json!({ "kind": "session", "group": "session", "percent": session.round(), "percent_precise": session, "resets_at": "2099-01-01T05:00:00+00:00", "scope": null }),
		json!({ "kind": "weekly_all", "group": "weekly", "percent": 36, "resets_at": "2099-01-06T06:00:00+00:00", "scope": null }),
	];
	if let Some(f) = fable {
		limits.push(json!({ "kind": "weekly_scoped", "group": "weekly", "percent": f, "resets_at": "2099-01-06T06:00:00+00:00",
			"scope": { "model": { "id": null, "display_name": "Fable" }, "surface": null } }));
	}
	json!({ "five_hour": { "utilization": session }, "limits": limits }).to_string()
}

async fn serve(listener: TcpListener, fake: Arc<Mutex<Fake>>) {
	loop {
		let Ok((mut sock, _)) = listener.accept().await else { return };
		let fake = fake.clone();
		tokio::spawn(async move {
			let mut buf = vec![0u8; 8192];
			let mut got = 0;
			while !buf[..got].windows(4).any(|w| w == b"\r\n\r\n") {
				match sock.read(&mut buf[got..]).await {
					Ok(0) | Err(_) => return,
					Ok(n) => got += n,
				}
			}
			let req = String::from_utf8_lossy(&buf[..got]).to_string();
			let (status, body) = {
				let mut f = fake.lock().unwrap();
				if let Some(a) = req.lines().find_map(|l| l.strip_prefix("authorization: ").or(l.strip_prefix("Authorization: "))) {
					f.auth.push(a.trim().to_string());
				}
				f.reply.clone()
			};
			let resp = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
			let _ = sock.write_all(resp.as_bytes()).await;
		});
	}
}

async fn recv(ws: &mut Ws) -> Value {
	loop {
		let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("plugin went quiet").unwrap().unwrap();
		if let Message::Text(t) = msg {
			return serde_json::from_str(&t).unwrap();
		}
	}
}

async fn expect(ws: &mut Ws, event: &str, ctx: &str) -> Value {
	loop {
		let m = recv(ws).await;
		if m["event"] == event && m["context"] == ctx {
			return m;
		}
	}
}

async fn send(ws: &mut Ws, v: Value) {
	ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

fn ev(event: &str, kind: &str, ctx: &str, settings: Value) -> Value {
	json!({ "event": event, "action": format!("{PREFIX}.{kind}"), "context": ctx, "device": "dev",
		"payload": { "settings": settings, "controller": "Keypad", "state": 0, "isInMultiAction": false } })
}

fn svg(img: &Value) -> String {
	let b64 = img["payload"]["image"].as_str().unwrap().strip_prefix("data:image/svg+xml;base64,").unwrap();
	let val = |c: u8| match c {
		b'A'..=b'Z' => c - b'A',
		b'a'..=b'z' => c - b'a' + 26,
		b'0'..=b'9' => c - b'0' + 52,
		b'+' => 62,
		_ => 63,
	} as u32;
	let mut out = Vec::new();
	for chunk in b64.as_bytes().chunks(4) {
		let pad = chunk.iter().filter(|&&c| c == b'=').count();
		let n = chunk.iter().filter(|&&c| c != b'=').fold(0u32, |n, &c| n << 6 | val(c)) << (6 * pad);
		out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8][..3 - pad]);
	}
	String::from_utf8(out).unwrap()
}

async fn expect_image(ws: &mut Ws, ctx: &str, texts: &[&str]) {
	for _ in 0..60 {
		let s = svg(&expect(ws, "setImage", ctx).await);
		if texts.iter().all(|t| s.contains(t)) {
			return;
		}
	}
	panic!("{ctx} never showed {texts:?}");
}

#[tokio::test]
async fn talks_openaction() {
	let tmp = std::env::temp_dir().join(format!("claude-usage-test-{}", std::process::id()));
	std::fs::create_dir_all(&tmp).unwrap();
	std::fs::write(
		tmp.join(".credentials.json"),
		json!({ "claudeAiOauth": { "accessToken": "test-token", "expiresAt": 4_102_444_800_000u64, "subscriptionType": "max" } }).to_string(),
	)
	.unwrap();

	let fake = Arc::new(Mutex::new(Fake { reply: (200, usage(22.7, None)), auth: vec![] }));
	let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let api_url = format!("http://{}/api/oauth/usage", api.local_addr().unwrap());
	tokio::spawn(serve(api, fake.clone()));

	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let port = listener.local_addr().unwrap().port().to_string();
	let info = json!({ "application": { "platform": "linux", "version": "test" }, "plugin": { "uuid": "x", "version": "0" }, "devices": [] });
	let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_claude-usage"))
		.args(["-port", &port, "-pluginUUID", PREFIX, "-registerEvent", "registerPlugin", "-info"])
		.arg(info.to_string())
		.env("CLAUDE_CONFIG_DIR", &tmp)
		.env("CLAUDE_USAGE_URL", &api_url)
		.env("CLAUDE_USAGE_MIN_GAP_SECS", "0")
		.kill_on_drop(true)
		.spawn()
		.unwrap();
	let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
	let mut ws = accept_async(stream).await.unwrap();
	assert_eq!(recv(&mut ws).await["event"], "registerPlugin");

	// Keys appear with the numbers; the request carried the login's token.
	send(&mut ws, ev("willAppear", "session", "s", json!({}))).await;
	assert_eq!(expect(&mut ws, "setTitle", "s").await["payload"]["title"], "");
	expect_image(&mut ws, "s", &[">23%<", ">5-HOUR<"]).await;
	assert_eq!(fake.lock().unwrap().auth.first().map(String::as_str), Some("Bearer test-token"));
	send(&mut ws, ev("willAppear", "weekly", "w", json!({ "show": "left" }))).await;
	expect_image(&mut ws, "w", &[">64%<", ">WEEKLY LEFT<"]).await;
	send(&mut ws, ev("willAppear", "fable", "f", json!({}))).await;
	expect_image(&mut ws, "f", &[">No limit now<"]).await;

	send(&mut ws, json!({"event":"sendToPlugin","action":format!("{PREFIX}.session"),"context":"s","payload":{"type":"settings","settings":{"color":"#63d5ff"}}})).await;
	assert_eq!(expect(&mut ws, "setSettings", "s").await["payload"]["color"], "#63d5ff");
	expect_image(&mut ws, "s", &["#63d5ff"]).await;

	// A press reads again: now there is a Fable limit, nearly used up (red).
	fake.lock().unwrap().reply = (200, usage(40.0, Some(95.0)));
	send(&mut ws, ev("keyDown", "fable", "f", Value::Null)).await;
	expect_image(&mut ws, "f", &[">95%<", "#ff5252"]).await;
	expect_image(&mut ws, "s", &[">40%<"]).await;

	// The login is turned down: the key flashes red and says so... once the old numbers age;
	// until then they stay up. The panel reports the problem straight away.
	fake.lock().unwrap().reply = (401, "{}".into());
	send(&mut ws, ev("keyDown", "session", "s", Value::Null)).await;
	expect_image(&mut ws, "s", &["#ff5252", ">40%<"]).await;
	send(&mut ws, json!({ "event": "sendToPlugin", "action": format!("{PREFIX}.session"), "context": "s", "payload": { "type": "status" } })).await;
	let status = expect(&mut ws, "sendToPropertyInspector", "s").await["payload"].clone();
	assert_eq!(status["problem"], "Log in again");
	assert_eq!(status["plan"], "max");
	assert_eq!(status["fable"]["percent"], 95.0);

	// Used / left on every key.
	send(&mut ws, json!({ "event": "sendToPlugin", "action": format!("{PREFIX}.session"), "context": "s", "payload": { "type": "showAll", "color": "#63d5ff", "show": "left" } })).await;
	let mut saved = std::collections::BTreeSet::new();
	while saved.len() < 3 {
		let m = recv(&mut ws).await;
		if m["event"] == "setSettings" {
			assert_eq!(m["payload"]["show"], "left");
			assert_eq!(m["payload"]["color"], "#63d5ff");
			saved.insert(m["context"].as_str().unwrap().to_string());
		}
	}

	drop(ws);
	let status = tokio::time::timeout(Duration::from_secs(3), child.wait()).await.expect("plugin did not exit").unwrap();
	assert!(status.success());
	let _ = std::fs::remove_dir_all(&tmp);
}
