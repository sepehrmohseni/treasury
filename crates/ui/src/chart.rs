//! The chart view: the first rows of a result drawn as bars or lines, for a look at how the
//! numbers go. The grid stays the table view of the same numbers, one click away.
//!
//! The runtime reads the rows and turns values into numbers; this module lays them out and
//! draws one SVG document. On screen its colours are the theme's CSS variables, so a change of
//! theme recolours it at once; "Save as SVG" draws it again with the colours those variables
//! hold, so the file looks the same anywhere.

use crate::ipc;
use crate::state::ui;
use leptos::prelude::*;
use std::fmt::Write as _;
use treasury_core::exec::ExecutionStatus;
use treasury_core::exec::{Column, ValueKind};
use treasury_ipc::{CHART_SERIES, ChartData, ChartKind, ChartRequest};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

/// Width of a character of the chart's 11px type, a little more than the average so text
/// laid out by it never runs into its neighbour.
const CHAR_PX: f64 = 6.4;
/// The most characters of a row's label under the axis.
const LABEL_CHARS: usize = 16;
/// The most characters of a column's name in the legend.
const NAME_CHARS: usize = 28;
/// Lines get a dot on each row up to this many rows.
const MARKERS_UP_TO: usize = 60;

/// The colours and type of a chart drawn for a file, by role.
#[derive(Clone, Debug, PartialEq)]
struct Colours {
    surface: String,
    ink: String,
    muted: String,
    grid: String,
    axis: String,
    font: String,
    series: [String; CHART_SERIES],
}

impl Colours {
    fn from_fn(f: impl Fn(&str, &str) -> String) -> Self {
        Self {
            surface: f("--sheet", "#fbf9f4"),
            ink: f("--ink", "#1f1d19"),
            muted: f("--muted", "#5d574c"),
            grid: f("--rule", "#dcd4c2"),
            axis: f("--rule-strong", "#b3a88f"),
            font: f("--ui", "system-ui, sans-serif"),
            series: [
                f("--chart-1", "#257de0"),
                f("--chart-2", "#f47230"),
                f("--chart-3", "#00b894"),
            ],
        }
    }

    fn of(&self, role: Role) -> &str {
        match role {
            Role::Surface => &self.surface,
            Role::Ink => &self.ink,
            Role::Muted => &self.muted,
            Role::Grid => &self.grid,
            Role::Axis => &self.axis,
            Role::Series(k) => &self.series[k % CHART_SERIES],
        }
    }
}

/// What a part of the chart is coloured as.
#[derive(Clone, Copy, Debug)]
enum Role {
    Surface,
    Ink,
    Muted,
    Grid,
    Axis,
    Series(usize),
}

/// How a chart is coloured. On screen the app's stylesheet colours it by the classes of its
/// parts, so it follows the theme; the content security policy refuses style attributes in
/// markup, so the SVG carries none. A file has no stylesheet, so it carries the colours the
/// theme held when it was saved, as attributes.
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    colours: Option<Colours>,
}

impl Paint {
    /// Colours from the stylesheet, for the screen.
    pub fn themed() -> Self {
        Self { colours: None }
    }

    /// The colours the theme's variables hold at `el`, written into the SVG, for a file.
    fn resolved(el: &web_sys::Element) -> Self {
        let style = web_sys::window().and_then(|w| w.get_computed_style(el).ok().flatten());
        Self {
            colours: Some(Colours::from_fn(|name, fallback| {
                style
                    .as_ref()
                    .and_then(|s| s.get_property_value(name).ok())
                    .map(|v| v.trim().to_owned())
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| fallback.to_owned())
            })),
        }
    }

    /// ` fill="…"` in a file; nothing on screen.
    fn fill(&self, role: Role) -> String {
        self.attribute("fill", role)
    }

    /// ` stroke="…"` in a file; nothing on screen.
    fn stroke(&self, role: Role) -> String {
        self.attribute("stroke", role)
    }

    fn attribute(&self, name: &str, role: Role) -> String {
        self.colours
            .as_ref()
            .map_or_else(String::new, |c| format!(r#" {name}="{}""#, esc(c.of(role))))
    }

    /// ` font-family="…"` in a file; nothing on screen.
    fn font(&self) -> String {
        self.colours.as_ref().map_or_else(String::new, |c| {
            format!(r#" font-family="{}""#, esc(&c.font))
        })
    }
}

/// Columns whose values a chart can plot.
pub fn plottable(kind: ValueKind) -> bool {
    matches!(
        kind,
        ValueKind::Integer | ValueKind::Float | ValueKind::Decimal
    )
}

fn timelike(kind: ValueKind) -> bool {
    matches!(
        kind,
        ValueKind::Date | ValueKind::Time | ValueKind::Timestamp | ValueKind::TimestampTz
    )
}

/// A name that says the column holds keys, which are numbers but not amounts.
fn key_like(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "id" || lower.ends_with("_id") || lower.ends_with(" id") || name.ends_with("Id")
}

/// The chart a result starts with: rows named by its first date or time column, or else by
/// its first column of text, or else by a key; the first column of numbers that is not a key;
/// lines over time, bars otherwise.
pub fn defaults(columns: &[Column]) -> ChartRequest {
    let numbers: Vec<usize> = (0..columns.len())
        .filter(|&i| plottable(columns[i].kind))
        .collect();
    let first = numbers
        .iter()
        .copied()
        .find(|&i| !key_like(&columns[i].name))
        .or_else(|| numbers.first().copied());
    let values: Vec<usize> = first.into_iter().collect();
    let textual = |k: ValueKind| {
        matches!(
            k,
            ValueKind::Text | ValueKind::Uuid | ValueKind::Bool | ValueKind::ObjectId
        )
    };
    let label = (0..columns.len())
        .find(|&i| timelike(columns[i].kind))
        .or_else(|| (0..columns.len()).find(|&i| textual(columns[i].kind)))
        .or_else(|| {
            numbers
                .iter()
                .copied()
                .find(|&i| key_like(&columns[i].name) && !values.contains(&i))
        });
    let kind = if label.is_some_and(|i| timelike(columns[i].kind)) {
        ChartKind::Line
    } else {
        ChartKind::Bar
    };
    ChartRequest {
        kind,
        label,
        values,
    }
}

/// Round ends and a round step for an axis from `lo` to `hi` with about `target` steps.
pub fn nice_scale(lo: f64, hi: f64, target: usize) -> (f64, f64, f64) {
    let (lo, hi) = if hi > lo {
        (lo, hi)
    } else if lo == 0.0 {
        (0.0, 1.0)
    } else {
        // One value: room around it, and zero kept as the floor when it was.
        let pad = lo.abs() * 0.1;
        (lo - pad, hi + pad)
    };
    let rough = (hi - lo) / target.max(1) as f64;
    if !rough.is_finite() || rough <= 0.0 {
        return (lo, hi, hi - lo);
    }
    let magnitude = 10f64.powi(rough.log10().floor() as i32);
    let step = magnitude
        * match rough / magnitude {
            r if r <= 1.0 => 1.0,
            r if r <= 2.0 => 2.0,
            r if r <= 2.5 => 2.5,
            r if r <= 5.0 => 5.0,
            _ => 10.0,
        };
    ((lo / step).floor() * step, (hi / step).ceil() * step, step)
}

/// The ticks from `lo` to `hi` every `step`.
fn ticks(lo: f64, hi: f64, step: f64) -> Vec<f64> {
    let count = ((hi - lo) / step).round();
    if !count.is_finite() || !(0.0..=50.0).contains(&count) {
        return vec![lo, hi];
    }
    // Rounded to the places the step has, so 0.1 * 3 is 0.3 and not 0.30000000000000004.
    let places = (1 - step.log10().floor() as i32).clamp(0, 15);
    let scale = 10f64.powi(places);
    (0..=count as usize)
        .map(|k| {
            let t = ((lo + step * k as f64) * scale).round() / scale;
            if t == 0.0 { 0.0 } else { t }
        })
        .collect()
}

/// Decimal places that show `x` in full, up to 10.
fn decimals(x: f64) -> usize {
    (0..=10)
        .find(|&d| {
            let scaled = x.abs() * 10f64.powi(d as i32);
            (scaled - scaled.round()).abs() < 1e-6 * scaled.max(1.0)
        })
        .unwrap_or(10)
}

/// `v` with `places` decimals and its thousands grouped: 1,234.5.
fn grouped(v: f64, places: usize) -> String {
    let digits = format!("{:.*}", places, v.abs());
    let (int, frac) = digits.split_once('.').unwrap_or((&digits, ""));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    if v < 0.0 && out.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
        out.insert(0, '-');
    }
    out
}

fn trim_zeros(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    }
}

/// A tick's text: in full below ten thousand (2,500), shortened from there (25K, 1.5M).
pub fn tick_text(v: f64, step: f64, compact: bool) -> String {
    if v == 0.0 {
        return "0".to_owned();
    }
    if compact {
        let (unit, suffix) = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")]
            .into_iter()
            .find(|(u, _)| v.abs() >= *u)
            .unwrap_or((1.0, ""));
        let places = decimals(step / unit).min(2);
        format!("{}{suffix}", trim_zeros(grouped(v / unit, places)))
    } else {
        grouped(v, decimals(step))
    }
}

/// `s` as XML text: markup escaped, and control characters, which XML forbids, as spaces.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\t' | '\n' | '\r' => out.push(' '),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// `s` cut to `max` characters, with an ellipsis when it was longer.
fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// A bar from `base` to `end`, `w` wide from `x`, with its end rounded and its foot square.
fn bar_path(x: f64, w: f64, base: f64, end: f64) -> String {
    let h = (base - end).abs();
    let r = 4f64.min(w / 2.0).min(h);
    // Up from the baseline for a positive value, down for a negative one.
    let inward = if end <= base { r } else { -r };
    format!(
        "M{x:.1},{base:.1}V{a:.1}Q{x:.1},{end:.1} {b:.1},{end:.1}H{c:.1}Q{d:.1},{end:.1} {d:.1},{a:.1}V{base:.1}Z",
        a = end + inward,
        b = x + r,
        c = x + w - r,
        d = x + w,
    )
}

/// A chart laid out at one size: the SVG document and where its rows are.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub svg: String,
    /// The plot area.
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    /// Each row's middle, and the room each row has.
    pub xs: Vec<f64>,
    pub band: f64,
}

impl Drawn {
    /// The row under `x`, when `x` is over the plot.
    pub fn row_at(&self, x: f64) -> Option<usize> {
        if self.xs.is_empty() || !(self.left..=self.right).contains(&x) || self.band <= 0.0 {
            return None;
        }
        let i = ((x - self.left) / self.band).floor().max(0.0) as usize;
        Some(i.min(self.xs.len() - 1))
    }
}

/// What the chart shows, in words, for readers that cannot see it.
fn description(data: &ChartData, kind: ChartKind) -> String {
    let names: Vec<&str> = data.series.iter().map(|s| s.name.as_str()).collect();
    let rows = data.labels.len();
    format!(
        "{} chart of {} by {}, {} row{}",
        kind.label(),
        names.join(", "),
        data.label_name.as_deref().unwrap_or("row number"),
        rows,
        if rows == 1 { "" } else { "s" }
    )
}

/// Draws `data` as `kind`, `width` by `height` pixels, in `paint`.
pub fn draw(data: &ChartData, kind: ChartKind, width: f64, height: f64, paint: &Paint) -> Drawn {
    let n = data.labels.len();
    let finite = || {
        data.series
            .iter()
            .flat_map(|s| s.values.iter().flatten().copied())
            .filter(|v| v.is_finite())
    };
    let extent = finite().fold(None, |acc: Option<(f64, f64)>, v| {
        Some(acc.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
    });
    // Bars grow from zero, so zero is always on their axis.
    let (lo, hi) = match (extent, kind) {
        (None, _) => (0.0, 1.0),
        (Some((lo, hi)), ChartKind::Bar) => (lo.min(0.0), hi.max(0.0)),
        (Some(e), ChartKind::Line) => e,
    };
    let target = ((height - 80.0) / 44.0).clamp(2.0, 8.0) as usize;
    let (lo, hi, step) = nice_scale(lo, hi, target);
    let ticks = ticks(lo, hi, step);
    let compact = ticks.iter().any(|t| t.abs() >= 10_000.0);
    let tick_texts: Vec<String> = ticks.iter().map(|&t| tick_text(t, step, compact)).collect();
    let widest = tick_texts
        .iter()
        .map(|t| t.chars().count())
        .max()
        .unwrap_or(1);
    let left = (widest as f64 * CHAR_PX + 16.0).max(36.0);
    let top = 34.0;
    let right = (width - 16.0).max(left + 1.0);
    let bottom = (height - 40.0).max(top + 1.0);
    let band = (right - left) / n.max(1) as f64;
    let xs: Vec<f64> = (0..n).map(|i| left + band * (i as f64 + 0.5)).collect();
    let span = if hi > lo { hi - lo } else { 1.0 };
    let y = |v: f64| bottom - (v - lo) / span * (bottom - top);

    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width:.0}" height="{height:.0}" viewBox="0 0 {width:.0} {height:.0}" role="img" aria-label="{}"{} font-size="11">"#,
        esc(&description(data, kind)),
        paint.font(),
    );
    let _ = write!(
        svg,
        r#"<rect class="bg" width="{width:.0}" height="{height:.0}"{}/>"#,
        paint.fill(Role::Surface)
    );

    // Gridlines, the zero line a step stronger, with their values beside them.
    for (t, text) in ticks.iter().zip(&tick_texts) {
        let ty = y(*t).round() + 0.5;
        let (class, role) = if *t == 0.0 {
            ("zeroline", Role::Axis)
        } else {
            ("gridline", Role::Grid)
        };
        let _ = write!(
            svg,
            r#"<line class="{class}" x1="{left:.1}" x2="{right:.1}" y1="{ty:.1}" y2="{ty:.1}" stroke-width="1"{}/>"#,
            paint.stroke(role)
        );
        let _ = write!(
            svg,
            r#"<text class="tick" x="{:.1}" y="{ty:.1}" dy="0.32em" text-anchor="end"{}>{}</text>"#,
            left - 8.0,
            paint.fill(Role::Muted),
            esc(text)
        );
    }

    // Each column's marks are in a group named by its place, which the stylesheet colours.
    let group = |k: usize| format!(r#"<g class="c{}">"#, k % CHART_SERIES + 1);
    match kind {
        ChartKind::Bar => {
            let s = data.series.len().max(1) as f64;
            let gap = if s > 1.0 { 2.0 } else { 0.0 };
            let w = ((band * 0.72 - gap * (s - 1.0)) / s).clamp(1.0, 24.0);
            let total = w * s + gap * (s - 1.0);
            let base = y(0f64.clamp(lo, hi));
            for (k, series) in data.series.iter().enumerate() {
                svg.push_str(&group(k));
                for (i, v) in series.values.iter().enumerate().take(n) {
                    // A value of zero draws nothing.
                    let Some(v) = v.filter(|v| v.is_finite() && *v != 0.0) else {
                        continue;
                    };
                    let x = xs[i] - total / 2.0 + k as f64 * (w + gap);
                    let mut end = y(v);
                    // Too small to see would read as zero: one pixel at least.
                    if (base - end).abs() < 1.0 {
                        end = if v > 0.0 { base - 1.0 } else { base + 1.0 };
                    }
                    let _ = write!(
                        svg,
                        r#"<path class="bar" d="{}"{}/>"#,
                        bar_path(x, w, base, end),
                        paint.fill(Role::Series(k))
                    );
                }
                svg.push_str("</g>");
            }
        }
        ChartKind::Line => {
            for (k, series) in data.series.iter().enumerate() {
                let point = |i: usize| {
                    series
                        .values
                        .get(i)
                        .copied()
                        .flatten()
                        .filter(|v| v.is_finite())
                };
                let mut d = String::new();
                let mut pen = false;
                for (i, &x) in xs.iter().enumerate() {
                    match point(i) {
                        Some(v) => {
                            let _ = write!(d, "{}{x:.1},{:.1}", if pen { 'L' } else { 'M' }, y(v));
                            pen = true;
                        }
                        // A gap in the values is a gap in the line.
                        None => pen = false,
                    }
                }
                svg.push_str(&group(k));
                if !d.is_empty() {
                    let _ = write!(
                        svg,
                        r#"<path class="line" d="{d}" fill="none" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"{}/>"#,
                        paint.stroke(Role::Series(k))
                    );
                }
                // Dots on each row while they fit, and always on a value with no neighbour,
                // which no line reaches.
                for (i, &x) in xs.iter().enumerate() {
                    let Some(v) = point(i) else { continue };
                    let alone =
                        i.checked_sub(1).and_then(point).is_none() && point(i + 1).is_none();
                    if n <= MARKERS_UP_TO || alone {
                        let _ = write!(
                            svg,
                            r#"<circle class="dot" cx="{x:.1}" cy="{:.1}" r="4" stroke-width="2"{}{}/>"#,
                            y(v),
                            paint.fill(Role::Series(k)),
                            paint.stroke(Role::Surface)
                        );
                    }
                }
                svg.push_str("</g>");
            }
        }
    }

    // Row labels under the plot, as many as fit side by side.
    let longest = data
        .labels
        .iter()
        .map(|l| l.chars().count().min(LABEL_CHARS))
        .max()
        .unwrap_or(1);
    let room = longest as f64 * CHAR_PX + 12.0;
    let every = ((room / band).ceil() as usize).max(1);
    for (x, label) in xs.iter().zip(&data.labels).step_by(every) {
        let _ = write!(
            svg,
            r#"<text class="tick" x="{x:.1}" y="{:.1}" text-anchor="middle"{}>{}</text>"#,
            bottom + 16.0,
            paint.fill(Role::Muted),
            esc(&short(label, LABEL_CHARS))
        );
    }
    let _ = write!(
        svg,
        r#"<text class="tick" x="{:.1}" y="{:.1}" text-anchor="middle"{}>{}</text>"#,
        (left + right) / 2.0,
        height - 6.0,
        paint.fill(Role::Muted),
        esc(&short(
            data.label_name.as_deref().unwrap_or("Row"),
            NAME_CHARS * 2
        ))
    );

    // One column is named above the plot; two or more get a legend, each name beside its mark.
    if let [only] = data.series.as_slice() {
        let _ = write!(
            svg,
            r#"<text class="heading" x="{left:.1}" y="18" font-weight="600"{}>{}</text>"#,
            paint.fill(Role::Ink),
            esc(&short(&only.name, NAME_CHARS * 2))
        );
    } else {
        let mut x = left;
        for (k, series) in data.series.iter().enumerate() {
            svg.push_str(&group(k));
            match kind {
                ChartKind::Bar => {
                    let _ = write!(
                        svg,
                        r#"<rect class="legend-box" x="{x:.1}" y="9" width="10" height="10" rx="2"{}/>"#,
                        paint.fill(Role::Series(k))
                    );
                }
                ChartKind::Line => {
                    let _ = write!(
                        svg,
                        r#"<line class="legend-line" x1="{x:.1}" x2="{:.1}" y1="14" y2="14" stroke-width="2" stroke-linecap="round"{}/>"#,
                        x + 12.0,
                        paint.stroke(Role::Series(k))
                    );
                }
            }
            svg.push_str("</g>");
            let name = short(&series.name, NAME_CHARS);
            let _ = write!(
                svg,
                r#"<text class="legend" x="{:.1}" y="18"{}>{}</text>"#,
                x + 16.0,
                paint.fill(Role::Ink),
                esc(&name)
            );
            x += 16.0 + name.chars().count() as f64 * CHAR_PX + 18.0;
        }
    }

    if extent.is_none() {
        let _ = write!(
            svg,
            r#"<text class="tick" x="{:.1}" y="{:.1}" text-anchor="middle"{}>{}</text>"#,
            (left + right) / 2.0,
            (top + bottom) / 2.0,
            paint.fill(Role::Muted),
            if n == 0 {
                "No rows to draw."
            } else {
                "None of these values is a number."
            }
        );
    }
    svg.push_str("</svg>");
    Drawn {
        svg,
        left,
        top,
        right,
        bottom,
        xs,
        band,
    }
}

/// What the chart leaves out, in a line above it.
fn note(data: &ChartData, kind: ChartKind) -> String {
    let mut parts = Vec::new();
    if data.cut {
        parts.push(format!(
            "The first {} rows",
            crate::grid::thousands(kind.rows() as u64)
        ));
    }
    if data.skipped > 0 {
        parts.push(if data.skipped == 1 {
            "1 value that is not a number left out".to_owned()
        } else {
            format!(
                "{} values that are not numbers left out",
                crate::grid::thousands(data.skipped)
            )
        });
    }
    parts.join(" · ")
}

/// The chart of result `result`, set `set`, in place of its grid.
#[component]
pub fn ChartView(
    result: Memo<Option<u64>>,
    set: Memo<usize>,
    status: Memo<Option<ExecutionStatus>>,
) -> impl IntoView {
    let state = ui();
    let columns = Memo::new(move |_| {
        status.with(|s| {
            s.as_ref()
                .and_then(|s| s.sets.get(set.get()))
                .map(|s| s.columns.clone())
                .unwrap_or_default()
        })
    });
    // Rows read so far: the chart follows a result that is still arriving.
    let progress = Memo::new(move |_| {
        status.with(|s| {
            s.as_ref()
                .and_then(|s| s.sets.get(set.get()))
                .map(|s| (s.rows, s.complete))
        })
    });
    // What was picked; `None` until something is, so each result starts from its own defaults.
    let picked = RwSignal::new(None::<ChartRequest>);
    Effect::new(move |prev: Option<(Option<u64>, usize)>| {
        let key = (result.get(), set.get());
        if prev.is_some_and(|p| p != key) {
            picked.set(None);
        }
        key
    });
    let request = Memo::new(move |_| {
        picked
            .get()
            .unwrap_or_else(|| columns.with(|c| defaults(c)))
    });
    let change = move |f: &dyn Fn(&mut ChartRequest)| {
        let mut r = request.get_untracked();
        f(&mut r);
        picked.set(Some(r));
    };

    let data = RwSignal::new(None::<Result<ChartData, String>>);
    let seq = StoredValue::new(0u64);
    Effect::new(move |_| {
        progress.track();
        let (Some(rid), s, req) = (result.get(), set.get(), request.get()) else {
            data.set(None);
            return;
        };
        if req.values.is_empty() {
            data.set(None);
            return;
        }
        let n = seq.get_value() + 1;
        seq.set_value(n);
        leptos::task::spawn_local(async move {
            let got = ipc::call::<_, ChartData>(
                "chart_data",
                &serde_json::json!({ "result": rid, "set": s, "request": req }),
            )
            .await
            .map_err(|e| e.to_string());
            if seq.try_get_value() == Some(n) {
                let _ = data.try_set(Some(got));
            }
        });
    });

    // The plot's size, followed as the window, the panes and the row panel change it.
    let plot = NodeRef::<leptos::html::Div>::new();
    let size = RwSignal::new((0f64, 0f64));
    let observer = StoredValue::new_local(None::<(web_sys::ResizeObserver, Closure<dyn FnMut()>)>);
    Effect::new(move |_| {
        let Some(el) = plot.get() else { return };
        let measure = {
            let el = el.clone();
            move || {
                let s = (f64::from(el.client_width()), f64::from(el.client_height()));
                if size.try_get_untracked() != Some(s) {
                    let _ = size.try_set(s);
                }
            }
        };
        measure();
        let callback = Closure::<dyn FnMut()>::new(measure);
        if let Ok(ro) = web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()) {
            ro.observe(&el);
            observer.update_value(|o| {
                if let Some((old, _)) = o.take() {
                    old.disconnect();
                }
                *o = Some((ro, callback));
            });
        }
    });
    on_cleanup(move || {
        let _ = observer.try_update_value(|o| {
            if let Some((ro, _)) = o.take() {
                ro.disconnect();
            }
        });
    });

    let drawn = Memo::new(move |_| {
        let (w, h) = size.get();
        if w < 120.0 || h < 100.0 {
            return None;
        }
        let kind = request.with(|r| r.kind);
        data.with(|d| {
            d.as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|d| draw(d, kind, w, h, &Paint::themed()))
        })
    });

    // The row under the pointer, or picked with the arrow keys.
    let hover = RwSignal::new(None::<usize>);
    let on_move = move |ev: web_sys::MouseEvent| {
        let Some(el) = plot.get_untracked() else {
            return;
        };
        let x = f64::from(ev.client_x()) - el.get_bounding_client_rect().left();
        hover.set(drawn.with_untracked(|d| d.as_ref().and_then(|d| d.row_at(x))));
    };
    let on_key = move |ev: web_sys::KeyboardEvent| {
        let rows = drawn.with_untracked(|d| d.as_ref().map_or(0, |d| d.xs.len()));
        if rows == 0 {
            return;
        }
        let at = hover.get_untracked();
        let next = match ev.key().as_str() {
            "ArrowRight" => Some(at.map_or(0, |i| (i + 1).min(rows - 1))),
            "ArrowLeft" => Some(at.map_or(0, |i| i.saturating_sub(1))),
            "Home" => Some(0),
            "End" => Some(rows - 1),
            "Escape" => None,
            _ => return,
        };
        ev.prevent_default();
        hover.set(next);
    };

    let save = move |_| {
        let Some(el) = plot.get_untracked() else {
            return;
        };
        let (w, h) = size.get_untracked();
        let kind = request.with_untracked(|r| r.kind);
        let paint = Paint::resolved(&el);
        let Some(svg) = data.with_untracked(|d| {
            d.as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|d| draw(d, kind, w.max(480.0), h.max(320.0), &paint).svg)
        }) else {
            return;
        };
        leptos::task::spawn_local(async move {
            let Some(path) = ipc::save_file("Save chart", "chart.svg").await else {
                return;
            };
            match ipc::call::<_, u64>(
                "save_chart",
                &serde_json::json!({ "path": path, "svg": svg }),
            )
            .await
            {
                Ok(_) => state.notice.set(Some(format!("Saved the chart to {path}"))),
                Err(e) => state.notice.set(Some(e.to_string())),
            }
        });
    };

    let numeric = Memo::new(move |_| {
        columns.with(|c| {
            c.iter()
                .enumerate()
                .filter(|(_, c)| plottable(c.kind))
                .map(|(i, c)| (i, c.name.clone()))
                .collect::<Vec<_>>()
        })
    });

    view! {
        <div class="chart-view">
            <div class="chart-bar">
                <div class="segmented" role="group" aria-label="Kind of chart">
                    {ChartKind::ALL.into_iter().map(|k| view! {
                        <button class=format!("chart-{}", k.label().to_lowercase())
                            class:on=move || request.with(|r| r.kind == k)
                            aria-pressed=move || request.with(|r| r.kind == k).to_string()
                            on:click=move |_| change(&|r| r.kind = k)>{k.label()}</button>
                    }).collect_view()}
                </div>
                <label>"Labels"
                    <select class="chart-label" on:change=move |ev| {
                        let v = event_target_value(&ev);
                        change(&|r| r.label = v.parse().ok());
                    }>
                        <option value="" selected=move || request.with(|r| r.label.is_none())>"Row number"</option>
                        {move || columns.get().into_iter().enumerate().map(|(i, c)| view! {
                            <option value=i.to_string() selected=move || request.with(|r| r.label == Some(i))>{c.name}</option>
                        }).collect_view()}
                    </select>
                </label>
                <span class="chart-values">
                    <span class="chart-values-title">"Values"</span>
                    {move || {
                        let picked = request.with(|r| r.values.clone());
                        let slots = (picked.len() + 1).min(CHART_SERIES);
                        (0..slots).map(|slot| {
                            let current = picked.get(slot).copied();
                            let others: Vec<usize> = picked.iter().copied().enumerate()
                                .filter(|(k, _)| *k != slot).map(|(_, c)| c).collect();
                            view! {
                                <span class="chart-slot">
                                    <span class=format!("key k{}", slot + 1)></span>
                                    <select class="chart-value" aria-label=format!("Values, column {}", slot + 1)
                                        on:change=move |ev| {
                                            let v: Option<usize> = event_target_value(&ev).parse().ok();
                                            change(&|r| match (v, slot < r.values.len()) {
                                                (Some(c), true) => r.values[slot] = c,
                                                (Some(c), false) => r.values.push(c),
                                                (None, true) => { r.values.remove(slot); }
                                                (None, false) => {}
                                            });
                                        }>
                                        <option value="" selected=current.is_none()>
                                            {if current.is_none() { "Add a column" } else { "None" }}
                                        </option>
                                        {numeric.get().into_iter().filter(|(i, _)| !others.contains(i)).map(|(i, name)| view! {
                                            <option value=i.to_string() selected=current == Some(i)>{name}</option>
                                        }).collect_view()}
                                    </select>
                                </span>
                            }
                        }).collect_view()
                    }}
                </span>
                <span class="detail chart-note">{move || match data.get() {
                    Some(Ok(d)) => note(&d, request.with(|r| r.kind)),
                    Some(Err(e)) => e,
                    None => String::new(),
                }}</span>
                <button class="btn small chart-save" disabled=move || drawn.with(Option::is_none)
                    title="Save the chart as an SVG image" on:click=save>"Save as SVG"</button>
            </div>
            <div class="chart-plot" node_ref=plot tabindex="0" role="group"
                aria-label="Chart. Use the arrow keys to read the values of each row."
                on:mousemove=on_move on:mouseleave=move |_| hover.set(None) on:keydown=on_key
                on:blur=move |_| hover.set(None)>
                {move || {
                    if numeric.with(Vec::is_empty) {
                        return view! { <p class="message chart-empty">"This result has no columns of numbers to chart."</p> }.into_any();
                    }
                    if request.with(|r| r.values.is_empty()) {
                        return view! { <p class="message chart-empty">"Pick a column of numbers under Values."</p> }.into_any();
                    }
                    let (w, h) = size.get();
                    if w > 0.0 && (w < 120.0 || h < 100.0) {
                        return view! { <p class="message chart-empty">"Make the results taller to see the chart."</p> }.into_any();
                    }
                    view! { <div class="chart-svg" inner_html=move || drawn.with(|d| d.as_ref().map(|d| d.svg.clone()).unwrap_or_default())></div> }.into_any()
                }}
                {move || {
                    let i = hover.get()?;
                    let (x, band, top, bottom, right) = drawn.with(|d| {
                        d.as_ref().and_then(|d| d.xs.get(i).map(|x| (*x, d.band, d.top, d.bottom, d.right)))
                    })?;
                    let (label, rows) = data.with(|d| {
                        let d = d.as_ref()?.as_ref().ok()?;
                        let rows: Vec<(usize, String, String)> = d.series.iter().enumerate()
                            .map(|(k, s)| (k, s.name.clone(), s.texts.get(i).cloned().unwrap_or_default()))
                            .collect();
                        Some((d.labels.get(i).cloned().unwrap_or_default(), rows))
                    })?;
                    let bars = request.with(|r| r.kind == ChartKind::Bar);
                    let px = |v: f64| format!("{v:.1}px");
                    // The row's band under bars, a line through it on a line chart. Places are
                    // set one property at a time: the content security policy refuses style
                    // attributes.
                    let (mark_left, mark_width) = if bars {
                        (px(x - band / 2.0), px(band))
                    } else {
                        (px(x), "1px".to_owned())
                    };
                    // The tooltip sits right of the row, or left of it near the right edge.
                    let flip = x + 240.0 > right;
                    let tip_left = px(if flip { x - 12.0 } else { x + 12.0 });
                    let tip_shift = if flip { "translateX(-100%)" } else { "none" };
                    Some(view! {
                        <div class=if bars { "chart-band" } else { "chart-cross" }
                            style:left=mark_left style:width=mark_width style:top=px(top) style:height=px(bottom - top)></div>
                        <div class="chart-tip" role="status"
                            style:left=tip_left style:top=px(top + 4.0) style:transform=tip_shift>
                            <div class="tip-label">{label}</div>
                            {rows.into_iter().map(|(k, name, text)| view! {
                                <div class="tip-row">
                                    <span class=format!("key k{}", k + 1)></span>
                                    <strong>{text}</strong>
                                    <span class="name">{name}</span>
                                </div>
                            }).collect_view()}
                        </div>
                    })
                }}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use treasury_ipc::ChartSeries;

    fn col(name: &str, kind: ValueKind) -> Column {
        Column::new(name, "t", kind)
    }

    fn series(name: &str, values: &[Option<f64>]) -> ChartSeries {
        ChartSeries {
            name: name.into(),
            values: values.to_vec(),
            texts: values
                .iter()
                .map(|v| v.map_or("NULL".into(), |v| v.to_string()))
                .collect(),
        }
    }

    fn data(labels: &[&str], series: Vec<ChartSeries>) -> ChartData {
        ChartData {
            label_name: Some("month".into()),
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            series,
            cut: false,
            skipped: 0,
        }
    }

    #[test]
    fn a_result_starts_with_a_sensible_chart() {
        use ValueKind::*;
        // Amounts by name, not by key.
        let r = defaults(&[
            col("id", Integer),
            col("name", Text),
            col("amount", Decimal),
        ]);
        assert_eq!(
            (r.kind, r.label, r.values),
            (ChartKind::Bar, Some(1), vec![2])
        );
        // Over time: lines.
        let r = defaults(&[col("day", Date), col("total", Integer)]);
        assert_eq!(
            (r.kind, r.label, r.values),
            (ChartKind::Line, Some(0), vec![1])
        );
        // Numbers only: rows by number, or by their key when there is one.
        let r = defaults(&[col("n", Integer), col("doubled", Integer)]);
        assert_eq!((r.label, r.values), (None, vec![0]));
        let r = defaults(&[col("userId", Integer), col("orders", Integer)]);
        assert_eq!((r.label, r.values), (Some(0), vec![1]));
        // Keys alone are still something to plot.
        let r = defaults(&[col("id", Integer)]);
        assert_eq!((r.label, r.values), (None, vec![0]));
        // Nothing to plot.
        assert!(defaults(&[col("name", Text)]).values.is_empty());
    }

    #[test]
    fn axes_take_round_steps() {
        assert_eq!(nice_scale(0.0, 87.0, 5), (0.0, 100.0, 20.0));
        assert_eq!(nice_scale(-3.0, 7.0, 5), (-4.0, 8.0, 2.0));
        assert_eq!(nice_scale(0.0, 0.9, 4), (0.0, 1.0, 0.25));
        // One value gets room around it.
        let (lo, hi, _) = nice_scale(50.0, 50.0, 4);
        assert!(lo < 50.0 && hi > 50.0, "{lo} {hi}");
        assert_eq!(nice_scale(0.0, 0.0, 4).1, 1.0);
        assert_eq!(ticks(0.0, 0.3, 0.1), vec![0.0, 0.1, 0.2, 0.3]);
        // Values near the ends of what a float holds do not run away.
        let (lo, hi, step) = nice_scale(-f64::MAX, f64::MAX, 5);
        assert!(ticks(lo, hi, step).len() <= 51);
    }

    #[test]
    fn ticks_read_briefly() {
        assert_eq!(tick_text(2_500.0, 500.0, false), "2,500");
        assert_eq!(tick_text(-1_500.0, 500.0, false), "-1,500");
        assert_eq!(tick_text(0.25, 0.25, false), "0.25");
        assert_eq!(tick_text(0.0, 0.25, false), "0");
        assert_eq!(tick_text(25_000.0, 5_000.0, true), "25K");
        assert_eq!(tick_text(12_500.0, 2_500.0, true), "12.5K");
        assert_eq!(tick_text(1_500_000.0, 500_000.0, true), "1.5M");
        assert_eq!(tick_text(500.0, 500.0, true), "500");
    }

    #[test]
    fn labels_from_the_database_are_text_in_the_svg() {
        let d = data(
            &["<b onload=\"x\">&", "tab\there\u{0}"],
            vec![series("a<b", &[Some(1.0), Some(2.0)])],
        );
        let svg = draw(&d, ChartKind::Bar, 600.0, 300.0, &Paint::themed()).svg;
        assert!(svg.contains("&lt;b onload=&quot;x&quot;&gt;&amp;"), "{svg}");
        assert!(svg.contains("a&lt;b"), "{svg}");
        assert!(!svg.contains("<b ") && !svg.contains('\u{0}') && !svg.contains('\t'));
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn a_chart_on_screen_is_coloured_by_the_stylesheet_and_a_file_by_itself() {
        let d = data(
            &["a", "b"],
            vec![
                series("x", &[Some(1.0), Some(2.0)]),
                series("y", &[Some(3.0), None]),
            ],
        );
        for kind in ChartKind::ALL {
            // The content security policy refuses style attributes in markup: none at all.
            let screen = draw(&d, kind, 600.0, 300.0, &Paint::themed()).svg;
            assert!(!screen.contains("style="), "{screen}");
            assert!(
                !screen.contains("fill=\"#") && !screen.contains("var("),
                "{screen}"
            );
            assert!(screen.contains(r#"class="c1""#) && screen.contains(r#"class="c2""#));
            assert!(screen.contains(r#"<rect class="bg""#), "{screen}");
            // A file has no stylesheet: it says its colours and type itself.
            let file = Paint {
                colours: Some(Colours::from_fn(|_, fallback| fallback.to_owned())),
            };
            let saved = draw(&d, kind, 600.0, 300.0, &file).svg;
            assert!(
                !saved.contains("style=") && !saved.contains("var("),
                "{saved}"
            );
            assert!(
                saved.contains(r#"font-family="system-ui, sans-serif""#),
                "{saved}"
            );
            assert!(saved.contains(r##"fill="#fbf9f4""##), "{saved}");
            let first = if kind == ChartKind::Bar {
                "fill"
            } else {
                "stroke"
            };
            assert!(
                saved.contains(&format!(r##"{first}="#257de0""##)),
                "{saved}"
            );
            assert!(
                saved.contains(&format!(r##"{first}="#f47230""##)),
                "{saved}"
            );
        }
    }

    #[test]
    fn bars_and_lines_draw_each_value_once() {
        let d = data(
            &["Jan", "Feb", "Mar"],
            vec![
                series("sold", &[Some(3.0), None, Some(-2.0)]),
                series("kept", &[Some(1.0), Some(0.0), Some(4.0)]),
            ],
        );
        let bars = draw(&d, ChartKind::Bar, 600.0, 300.0, &Paint::themed());
        // NULL and zero draw no bar.
        assert_eq!(bars.svg.matches("class=\"bar\"").count(), 4);
        // Two columns: a legend names both.
        assert_eq!(bars.svg.matches("class=\"legend\"").count(), 2);
        let lines = draw(&d, ChartKind::Line, 600.0, 300.0, &Paint::themed());
        assert_eq!(lines.svg.matches("class=\"line\"").count(), 2);
        // The gap in "sold" breaks its line in two.
        let sold = lines.svg.split("class=\"line\" d=\"").nth(1).unwrap();
        let sold = &sold[..sold.find('"').unwrap()];
        assert_eq!(sold.matches('M').count(), 2, "{sold}");
        assert_eq!(lines.svg.matches("class=\"dot\"").count(), 5);
        // Rows sit in order across the plot, and the pointer finds them.
        assert_eq!(lines.xs.len(), 3);
        assert!(lines.xs[0] < lines.xs[1] && lines.xs[1] < lines.xs[2]);
        assert_eq!(lines.row_at(lines.xs[1]), Some(1));
        assert_eq!(lines.row_at(lines.right), Some(2));
        assert_eq!(lines.row_at(lines.left - 1.0), None);
    }

    #[test]
    fn a_negative_bar_hangs_below_zero() {
        let d = data(&["a", "b"], vec![series("v", &[Some(5.0), Some(-5.0)])]);
        let drawn = draw(&d, ChartKind::Bar, 400.0, 300.0, &Paint::themed());
        let paths: Vec<&str> = drawn
            .svg
            .split("class=\"bar\" d=\"")
            .skip(1)
            .map(|p| &p[..p.find('"').unwrap()])
            .collect();
        assert_eq!(paths.len(), 2);
        // Both start on the zero line; the first ends above it, the second below.
        let first_y =
            |p: &str| -> f64 { p[1..].split(['V', ',']).nth(1).unwrap().parse().unwrap() };
        let ends = |p: &str| -> f64 {
            p.split('V')
                .nth(1)
                .unwrap()
                .split('Q')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        };
        assert_eq!(first_y(paths[0]), first_y(paths[1]));
        assert!(ends(paths[0]) < first_y(paths[0]));
        assert!(ends(paths[1]) > first_y(paths[1]));
    }

    #[test]
    fn what_is_left_out_is_said() {
        let mut d = data(&["a"], vec![series("v", &[Some(1.0)])]);
        assert_eq!(note(&d, ChartKind::Bar), "");
        d.cut = true;
        d.skipped = 1;
        assert_eq!(
            note(&d, ChartKind::Bar),
            "The first 200 rows · 1 value that is not a number left out"
        );
        d.skipped = 3;
        assert!(note(&d, ChartKind::Line).ends_with("3 values that are not numbers left out"));
    }
}
