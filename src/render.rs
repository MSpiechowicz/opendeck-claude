//! Claude usage key renderer: pure functions -> 144x144 SVG frames.
//!
//! Every key is the bordered tile the plugins share: the limit's name on top, a ring
//! that fills as the limit is used with the percentage inside, and the time until it
//! starts over below. The ring sits halfway between the two texts. Amber from 75 %,
//! red from 90 %. Press = squish + a spark lapping the border (the key reads again);
//! a failed read flashes red.

use std::f64::consts::PI;
use std::fmt::Write;

pub const PRESS_MS: f64 = 700.0;

/// What a key shows.
#[derive(Clone, Debug, Default)]
pub struct Model {
	pub color: String,
	/// session, weekly, fable
	pub kind: String,
	/// Instead of numbers: (big text, small text), e.g. ("—", "No data")
	pub message: Option<(String, String)>,
	/// Percentage used (or left, with `left`), as the number shows it
	pub percent: i64,
	/// The ring, 0..1 (tweened by the caller)
	pub level: f64,
	/// Used percentage, for the colour
	pub used: f64,
	/// "4h 21m" until it starts over
	pub resets_in: Option<String>,
	/// Show what is left instead of what is used
	pub left: bool,
	/// The numbers are old (the last read failed)
	pub stale: bool,
}

/// Press animation: `k` 0..1 progress (1 = idle), `failed` flashes the key red.
#[derive(Clone, Copy, Debug)]
pub struct Anim {
	pub k: f64,
	pub failed: bool,
}

impl Anim {
	pub const IDLE: Anim = Anim { k: 1.0, failed: false };
}

const BG: &str = "#0d1117";
const TEXT: &str = "#e8eaed";
const DIM: &str = "#9aa0a6";
const OFF: &str = "#6b7280";
pub const ACC: &str = "#d97757";
const WARN: &str = "#ffb547";
const FAIL: &str = "#ff5252";

/// Rounds half up (towards +inf), like JavaScript's Math.round.
pub fn js_round(x: f64) -> f64 {
	let f = x.floor();
	if x - f >= 0.5 { f + 1.0 } else { f }
}

fn num(n: f64) -> String {
	if n == 0.0 { "0".into() } else { format!("{n}") }
}

fn r1(n: f64) -> f64 {
	js_round(n * 10.0) / 10.0
}

fn f1(n: f64) -> String {
	num(r1(n))
}

fn r3(n: f64) -> String {
	num(js_round(n * 1000.0) / 1000.0)
}

fn esc(s: &str) -> String {
	s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The colour for how much is used: selected color, amber from 75 %, red from 90 %.
pub fn usage_color(used: f64, accent: &str) -> &str {
	if used >= 90.0 {
		FAIL
	} else if used >= 75.0 {
		WARN
	} else {
		accent
	}
}

fn open() -> String {
	format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><rect width="144" height="144" rx="10" fill="{BG}"/>"#)
}

fn tile(c: &str) -> String {
	format!(r#"<rect {TILE} fill="{c}" fill-opacity="0.07" stroke="{c}" stroke-opacity="0.45" stroke-width="2"/>"#)
}

fn text(t: &str, x: f64, y: f64, size: f64, color: &str) -> String {
	format!(
		r#"<text x="{}" y="{}" text-anchor="middle" font-family="sans-serif" font-weight="700" font-size="{}" fill="{color}">{}</text>"#,
		f1(x),
		f1(y),
		num(size),
		esc(t)
	)
}

const TILE: &str = r#"x="9" y="9" width="126" height="126" rx="14""#;


// ---- border spark, squish, fail flash (the same as the other plugins) ----
const RR: (f64, f64, f64, f64, f64) = (9.0, 9.0, 126.0, 126.0, 14.0);

fn perim() -> f64 {
	let (_, _, w, h, r) = RR;
	2.0 * (w + h - 4.0 * r) + 2.0 * PI * r
}

fn rr_path() -> String {
	let (x, y, w, h, r) = RR;
	let n = num;
	format!(
		"M{},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} Z",
		n(x + w / 2.0), n(y), n(x + w - r), n(y), n(r), n(r), n(x + w), n(y + r), n(x + w), n(y + h - r), n(r), n(r),
		n(x + w - r), n(y + h), n(x + r), n(y + h), n(r), n(r), n(x), n(y + h - r), n(x), n(y + r), n(r), n(r), n(x + r), n(y)
	)
}

fn runner(c: &str, k: f64) -> String {
	let p = perim();
	let head = (k * 2.0 * p) % p;
	let seg = 46.0;
	let fade = (k * 6.0).min((1.0 - k) * 5.0).min(1.0);
	let dash = format!(r#"stroke-dasharray="{} {}" stroke-dashoffset="{}""#, num(seg), f1(p - seg), f1(seg - head));
	format!(
		r##"<path d="{0}" fill="none" stroke="{c}" stroke-opacity="{1}" stroke-width="10" stroke-linecap="round" {dash}/><path d="{0}" fill="none" stroke="#ffffff" stroke-opacity="{2}" stroke-width="3.5" stroke-linecap="round" {dash}/>"##,
		rr_path(),
		f1(0.3 * fade),
		f1(fade)
	)
}

fn squish(k: f64) -> f64 {
	let t = (k * PRESS_MS) / 1000.0;
	if t < 0.07 {
		return 1.0 - (t / 0.07) * 0.08;
	}
	if t < 0.32 {
		return 0.92 + 0.08 * (1.0 - (((t - 0.07) / 0.25) * PI).cos()) / 2.0;
	}
	1.0
}

fn scaled(s: f64, inner: &str) -> String {
	if s >= 0.999 {
		inner.into()
	} else {
		format!(r#"<g transform="translate(72 72) scale({}) translate(-72 -72)">{inner}</g>"#, r3(s))
	}
}

fn fail_flash(a: Anim) -> String {
	if !a.failed || a.k >= 1.0 {
		return String::new();
	}
	let o = (1.0 - a.k * 1.6).max(0.0);
	format!(r#"<rect {TILE} fill="{FAIL}" fill-opacity="{}" stroke="{FAIL}" stroke-opacity="{}" stroke-width="4"/>"#, f1(o * 0.18), f1(o))
}


// ---- the key ----

pub fn title(kind: &str) -> &'static str {
	match kind {
		"session" => "5-HOUR",
		"weekly" => "WEEKLY",
		_ => "FABLE",
	}
}

const CY: f64 = 71.7; // halfway between the title and the reset time (measured)
const R: f64 = 30.0;

fn ring(v: f64, color: &str) -> String {
	let c = 2.0 * PI * R;
	let frac = v.clamp(0.0, 1.0);
	let mut s = format!(r##"<circle cx="72" cy="{CY}" r="{R}" fill="none" stroke="#ffffff" stroke-opacity="0.12" stroke-width="6"/>"##);
	if frac > 0.005 {
		let _ = write!(
			s,
			r#"<circle cx="72" cy="{CY}" r="{R}" fill="none" stroke="{color}" stroke-width="6" stroke-linecap="round" stroke-dasharray="{} {}" transform="rotate(-90 72 {CY})"/>"#,
			f1(c * frac),
			f1(c)
		);
	}
	s
}

/// A small circular arrow and the time, centred together on the key.
fn resets(t: &str, color: &str, y: f64) -> String {
	let (size, icon, gap) = (12.0, 9.0, 3.5);
	let w = icon + gap + t.chars().count() as f64 * size * 0.6;
	let x0 = 72.0 - w / 2.0;
	let (cx, cy, r) = (x0 + icon / 2.0, y - 4.2, 3.7);
	// an open circle (gap at the top left) with a filled arrowhead at the top, pointing on
	let end = 210f64.to_radians();
	format!(
		r#"<path d="M{} {} A{r} {r} 0 1 1 {} {}" fill="none" stroke="{color}" stroke-width="1.9" stroke-linecap="round"/><path d="M{} {} L{} {} L{} {} Z" fill="{color}"/>{}"#,
		f1(cx),
		f1(cy - r),
		f1(cx + r * end.cos()),
		f1(cy + r * end.sin()),
		f1(cx + 2.6),
		f1(cy - r),
		f1(cx - 0.6),
		f1(cy - r - 2.6),
		f1(cx - 0.6),
		f1(cy - r + 2.6),
		text(t, x0 + icon + gap + (w - icon - gap) / 2.0, y, size, color)
	)
}

fn message(m: &Model, big: &str, small: &str, a: Anim) -> String {
	format!(
		r##"{}<rect {TILE} fill="#ffffff" fill-opacity="0.03" stroke="{DIM}" stroke-opacity="0.5" stroke-width="2" stroke-dasharray="7 6"/>{}{}{}{}{}</svg>"##,
		open(),
		text(title(&m.kind), 72.0, 28.0, 11.0, DIM),
		text(big, 72.0, 82.0, 30.0, DIM),
		text(small, 72.0, 124.0, 12.0, DIM),
		if a.k < 1.0 { runner(DIM, a.k) } else { String::new() },
		fail_flash(a)
	)
}

pub fn render_key(m: &Model, a: Anim) -> String {
	if let Some((big, small)) = &m.message {
		return message(m, big, small, a);
	}
	let limit = m.used >= 100.0;
	let c = if m.stale { OFF } else { usage_color(m.used, &m.color) };
	let head = if m.left { format!("{} LEFT", title(&m.kind)) } else { title(&m.kind).to_string() };
	let mut body = ring(m.level, c);
	body += &if limit { text("MAX", 72.0, 77.5, 17.0, c) } else { text(&format!("{}%", m.percent), 72.0, 77.5, 20.0, TEXT) };
	let foot = match (&m.resets_in, limit, m.stale) {
		(_, _, true) => text("offline", 72.0, 124.0, 12.0, DIM),
		(Some(t), true, _) => text(&format!("back in {t}"), 72.0, 124.0, 12.0, c),
		(Some(t), false, _) => resets(t, DIM, 124.0),
		(None, _, _) => String::new(),
	};
	let s = if a.k < 1.0 { squish(a.k) } else { 1.0 };
	format!(
		"{}{}{}{}{}{}{}</svg>",
		open(),
		tile(c),
		text(&head, 72.0, 28.0, 11.0, DIM),
		scaled(s, &body),
		foot,
		if a.k < 1.0 { runner(c, a.k) } else { String::new() },
		fail_flash(a)
	)
}

/// How a key looks with realistic numbers (default images, docs).
pub fn sample(kind: &str) -> Model {
	let (used, resets) = match kind {
		"session" => (19.0, "4h 21m"),
		"weekly" => (36.0, "5d 14h"),
		_ => (52.0, "5d 14h"),
	};
	Model { color: ACC.into(), kind: kind.into(), percent: used as i64, level: used / 100.0, used, resets_in: Some(resets.into()), ..Default::default() }
}

/// Small icon for the action list: a ring around the window's short name.
pub fn list_icon(kind: &str) -> String {
	let (label, frac) = match kind {
		"session" => ("5h", 0.62),
		"weekly" => ("7d", 0.38),
		_ => ("F", 0.52),
	};
	let c = 2.0 * PI * 52.0;
	format!(
		r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><circle cx="72" cy="72" r="52" fill="none" stroke="#ffffff" stroke-opacity="0.18" stroke-width="16"/><circle cx="72" cy="72" r="52" fill="none" stroke="{ACC}" stroke-width="16" stroke-linecap="round" stroke-dasharray="{} {}" transform="rotate(-90 72 72)"/><text x="72" y="87" text-anchor="middle" font-family="sans-serif" font-weight="700" font-size="42" fill="{ACC}">{label}</text></svg>"##,
		f1(c * frac),
		f1(c)
	)
}

/// The plugin icon: a spark in the style of the Claude logo, glowing on the dark orange
/// tile inside the bright border the other plugins' icons have.
pub fn plugin_icon() -> String {
	// (angle in degrees, length and width as a share of the full ray): uneven on purpose
	const RAYS: [(f64, f64, f64); 13] = [
		(-92.0, 1.00, 1.00),
		(-62.0, 0.80, 0.92),
		(-33.0, 0.96, 0.88),
		(-6.0, 0.86, 0.95),
		(22.0, 1.00, 0.85),
		(50.0, 0.78, 0.92),
		(80.0, 0.95, 1.00),
		(108.0, 0.84, 0.88),
		(137.0, 1.00, 0.92),
		(165.0, 0.80, 0.86),
		(193.0, 0.97, 0.95),
		(222.0, 0.82, 0.90),
		(250.0, 0.93, 0.86),
	];
	let (cx, cy, len, width) = (72.0, 72.0, 52.0, 11.0);
	let mut rays = String::new();
	for (a, l, w) in RAYS {
		let (sin, cos) = a.to_radians().sin_cos();
		let start = len * 0.12;
		let _ = write!(
			rays,
			r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{ACC}" stroke-width="{}" stroke-linecap="round"/>"#,
			f1(cx + start * cos),
			f1(cy + start * sin),
			f1(cx + len * l * cos),
			f1(cy + len * l * sin),
			f1(width * w)
		);
	}
	format!(
		r##"<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" viewBox="0 0 144 144"><defs><radialGradient id="g" cx="50%" cy="42%" r="60%"><stop offset="0" stop-color="#3d1f16"/><stop offset="1" stop-color="#120d0c"/></radialGradient><filter id="glow" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="7"/></filter></defs><rect width="144" height="144" rx="10" fill="#0d1117"/><g transform="translate(9 9) scale(0.875)"><rect width="144" height="144" rx="16" fill="url(#g)"/><circle cx="{cx}" cy="{cy}" r="40" fill="{ACC}" opacity="0.35" filter="url(#glow)"/>{rays}<circle cx="{cx}" cy="{cy}" r="{}" fill="{ACC}"/></g><rect x="9" y="9" width="126" height="126" rx="14" fill="none" stroke="#e8896a" stroke-opacity="0.9" stroke-width="3"/></svg>"##,
		f1(width * 0.9)
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn colours_follow_usage() {
		assert_eq!(usage_color(10.0, ACC), ACC);
		assert_eq!(usage_color(75.0, ACC), WARN);
		assert_eq!(usage_color(90.0, ACC), FAIL);
	}

	#[test]
	fn keys_show_their_numbers() {
		let svg = render_key(&sample("session"), Anim::IDLE);
		assert!(svg.contains(">19%<") && svg.contains(">5-HOUR<") && svg.contains(">4h 21m<"));
		let full = Model { used: 100.0, percent: 100, level: 1.0, ..sample("weekly") };
		let svg = render_key(&full, Anim::IDLE);
		assert!(svg.contains(">MAX<") && svg.contains(">back in 5d 14h<"));
		let none = Model { message: Some(("—".into(), "No limit now".into())), ..sample("fable") };
		assert!(render_key(&none, Anim::IDLE).contains(">No limit now<"));
	}
}
