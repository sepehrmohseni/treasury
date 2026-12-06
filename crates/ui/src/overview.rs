//! The server overview: what the server reports about itself, in groups. The light figures are
//! read when it opens; the ones that scan catalogs or statistics only when asked for. A figure
//! the user may not read says which grant would show it, never a blank or a made-up zero.

use crate::grid::thousands;
use crate::ipc;
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use treasury_core::config::ConnectionId;
use treasury_core::health::{Metric, MetricSet, MetricStatus, MetricValue};

/// `metrics` in groups, each group where its first metric is.
pub fn grouped(metrics: &[Metric]) -> Vec<(String, Vec<Metric>)> {
    let mut out: Vec<(String, Vec<Metric>)> = Vec::new();
    for m in metrics {
        match out.iter_mut().find(|(g, _)| *g == m.group) {
            Some((_, list)) => list.push(m.clone()),
            None => out.push((m.group.clone(), vec![m.clone()])),
        }
    }
    out
}

/// A value as one line of text; tables have their own view.
pub fn value_text(value: &MetricValue) -> String {
    match value {
        MetricValue::Count(n) => thousands(*n),
        MetricValue::Bytes(n) => crate::objects::size_text(*n),
        MetricValue::Ratio(r) => format!("{:.1}%", r * 100.0),
        MetricValue::Millis(ms) => duration_text(*ms),
        MetricValue::Text(t) => t.clone(),
        MetricValue::Table { rows, .. } => match rows.len() {
            1 => "1 row".to_owned(),
            n => format!("{} rows", thousands(n as u64)),
        },
    }
}

/// Milliseconds as the largest units that read well: "850 ms", "12.5 s", "3 min 20 s",
/// "5 h 12 min", "12 d 4 h".
pub fn duration_text(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return "unknown".into();
    }
    if ms < 1000.0 {
        return format!("{} ms", ms.round() as u64);
    }
    let s = ms / 1000.0;
    if s < 60.0 {
        return format!("{} s", crate::plan::figure((s * 10.0).round() / 10.0));
    }
    let total = s.round() as u64;
    let (d, h, m, sec) = (
        total / 86_400,
        total % 86_400 / 3_600,
        total % 3_600 / 60,
        total % 60,
    );
    match (d, h, m) {
        (0, 0, _) => format!("{m} min {sec} s"),
        (0, _, _) => format!("{h} h {m} min"),
        _ => format!("{d} d {h} h"),
    }
}

/// Reads `set` of connection `id` into `into`; `busy` counts the reads under way.
fn read(
    id: ConnectionId,
    set: MetricSet,
    into: RwSignal<Vec<Metric>>,
    busy: RwSignal<u32>,
    error: RwSignal<Option<String>>,
) {
    busy.update(|n| *n += 1);
    leptos::task::spawn_local(async move {
        let reply =
            ipc::call::<_, Vec<Metric>>("metrics", &serde_json::json!({ "id": id, "set": set }))
                .await;
        busy.update(|n| *n = n.saturating_sub(1));
        match reply {
            Ok(list) => {
                error.set(None);
                into.set(list);
            }
            Err(e) => error.set(Some(e.to_string())),
        }
    });
}

#[component]
fn MetricRow(metric: Metric) -> impl IntoView {
    let label = metric.label.clone();
    let value = match metric.status {
        MetricStatus::Ok {
            value: MetricValue::Table { columns, rows },
        } => {
            if rows.is_empty() {
                view! { <dd class="metric-none">"None"</dd> }.into_any()
            } else {
                view! {
                    <dd class="metric-table">
                        <table>
                            <thead><tr>{columns.into_iter().map(|c| view! { <th>{c}</th> }).collect_view()}</tr></thead>
                            <tbody>
                                {rows.into_iter().map(|r| view! {
                                    <tr>{r.into_iter().map(|c| view! { <td>{c}</td> }).collect_view()}</tr>
                                }).collect_view()}
                            </tbody>
                        </table>
                    </dd>
                }
                .into_any()
            }
        }
        MetricStatus::Ok { value } => {
            view! { <dd class="metric-value">{value_text(&value)}</dd> }.into_any()
        }
        MetricStatus::NeedsGrant { grant } => view! {
            <dd class="metric-grant" title="Ask an administrator for this to see the figure.">
                {format!("Needs {grant}")}
            </dd>
        }
        .into_any(),
        MetricStatus::Unavailable { reason } => {
            view! { <dd class="metric-none">{reason}</dd> }.into_any()
        }
        MetricStatus::Failed { message } => {
            view! { <dd class="metric-failed">{format!("Could not be read: {message}")}</dd> }
                .into_any()
        }
    };
    view! {
        <dt>{label}</dt>
        {value}
    }
}

/// The overview of connection `connection`.
#[component]
pub fn OverviewDialog(connection: ConnectionId) -> impl IntoView {
    let state = ui();
    let light = RwSignal::new(Vec::<Metric>::new());
    let heavy = RwSignal::new(Vec::<Metric>::new());
    let heavy_asked = RwSignal::new(false);
    let busy = RwSignal::new(0u32);
    let error = RwSignal::new(None::<String>);
    read(connection.clone(), MetricSet::Light, light, busy, error);
    let name = {
        let id = connection.clone();
        move || {
            state.connections.with(|list| {
                list.iter()
                    .find(|c| c.config.id == id)
                    .map(|c| c.config.name.clone())
                    .unwrap_or_default()
            })
        }
    };
    let server = {
        let id = connection.clone();
        move || {
            state.live.with(|m| {
                m.get(&id)
                    .map(|l| format!("{} {}", l.info.product, l.info.version))
            })
        }
    };
    let read_more = {
        let id = connection.clone();
        move |_| {
            heavy_asked.set(true);
            read(id.clone(), MetricSet::Heavy, heavy, busy, error);
        }
    };
    let refresh = {
        let id = connection.clone();
        move |_| {
            read(id.clone(), MetricSet::Light, light, busy, error);
            if heavy_asked.get_untracked() {
                read(id.clone(), MetricSet::Heavy, heavy, busy, error);
            }
        }
    };
    let close = move |_| state.dialog.set(Dialog::None);
    view! {
        <div class="backdrop">
            <div class="dialog wide overview" role="dialog" aria-modal="true" aria-labelledby="ov-title"
                on:keydown=move |ev| if ev.key() == "Escape" { state.dialog.set(Dialog::None) }>
                <header id="ov-title">{move || format!("Server overview: {}", name())}</header>
                <div class="body">
                    {move || server().map(|s| view! { <p class="detail ov-server">{s}</p> })}
                    {move || {
                        let all: Vec<Metric> = light.get().into_iter().chain(heavy.get()).collect();
                        if all.is_empty() {
                            let text = if busy.get() > 0 { "Reading…" } else { "" };
                            return view! { <p class="detail">{text}</p> }.into_any();
                        }
                        grouped(&all).into_iter().map(|(group, list)| view! {
                            <section class="ov-group">
                                <h3>{group}</h3>
                                <dl class="metrics">
                                    {list.into_iter().map(|m| view! { <MetricRow metric=m /> }).collect_view()}
                                </dl>
                            </section>
                        }).collect_view().into_any()
                    }}
                    {move || (!heavy_asked.get()).then(|| view! {
                        <p class="detail">"Storage and statistics figures, such as the largest tables, read the server's catalogs and can take a while on a large database."</p>
                    })}
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <footer>
                    <button class="btn ov-more" on:click=read_more
                        disabled={move || busy.get() > 0 || heavy_asked.get()}>"Read storage and statistics"</button>
                    <button class="btn ov-refresh" on:click=refresh disabled={move || busy.get() > 0}>
                        {move || if busy.get() > 0 { "Reading…" } else { "Refresh" }}
                    </button>
                    <button class="btn primary" on:click=close>"Close"</button>
                </footer>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metric(id: &str, group: &str) -> Metric {
        Metric {
            id: id.into(),
            label: id.into(),
            group: group.into(),
            status: MetricStatus::Unavailable { reason: "-".into() },
        }
    }

    #[test]
    fn metrics_keep_their_order_within_groups() {
        let g = grouped(&[
            metric("version", "Server"),
            metric("connections", "Activity"),
            metric("uptime", "Server"),
        ]);
        let names: Vec<(&str, Vec<&str>)> = g
            .iter()
            .map(|(g, l)| (g.as_str(), l.iter().map(|m| m.id.as_str()).collect()))
            .collect();
        assert_eq!(
            names,
            [
                ("Server", vec!["version", "uptime"]),
                ("Activity", vec!["connections"])
            ]
        );
    }

    #[test]
    fn values_read_as_people_write_them() {
        assert_eq!(value_text(&MetricValue::Count(12_345)), "12,345");
        assert_eq!(value_text(&MetricValue::Bytes(1_500_000)), "1.5 MB");
        assert_eq!(value_text(&MetricValue::Ratio(0.9912)), "99.1%");
        assert_eq!(value_text(&MetricValue::Text("on".into())), "on");
        assert_eq!(
            value_text(&MetricValue::Table {
                columns: vec!["a".into()],
                rows: vec![vec!["1".into()]],
            }),
            "1 row"
        );
    }

    #[test]
    fn durations_use_the_largest_units() {
        assert_eq!(duration_text(850.4), "850 ms");
        assert_eq!(duration_text(12_540.0), "12.5 s");
        assert_eq!(duration_text(200_000.0), "3 min 20 s");
        assert_eq!(duration_text(18_720_000.0), "5 h 12 min");
        assert_eq!(duration_text(1_051_200_000.0), "12 d 4 h");
        assert_eq!(duration_text(f64::NAN), "unknown");
    }
}
