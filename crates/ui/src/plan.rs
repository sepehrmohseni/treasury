//! The plan of a statement, as the server's optimizer estimates it or as it ran: a tree of
//! steps, each with its rows, cost and time, and a bar for the share of the whole it takes on
//! its own. A measured plan runs the statement, so the app allows it only for statements that
//! read, and reads every plan on the connection's read-only session.

use crate::ipc;
use crate::state::{Output, ui};
use leptos::prelude::*;
use treasury_core::config::ConnectionId;
use treasury_core::plan::{ExplainMode, Plan, PlanNode};

/// A plan asked for in a tab.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRequest {
    /// The tab it shows in.
    pub tab: String,
    pub connection: ConnectionId,
    pub statement: String,
    /// A measured plan was asked for.
    pub analyze: bool,
    /// Tells this request from a later one, whose answer may arrive first.
    pub seq: u64,
    pub state: PlanState,
}

/// Where a plan stands.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanState {
    Reading,
    Ready(Plan),
    Failed(String),
}

/// One step of a plan, as a line of the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub depth: usize,
    pub operator: String,
    pub target: Option<String>,
    pub estimated_rows: Option<f64>,
    pub actual_rows: Option<f64>,
    pub cost: Option<f64>,
    pub time_ms: Option<f64>,
    /// The share of the whole this step takes on its own, from 0 to 1: of the time when the
    /// plan was measured, of the cost otherwise.
    pub share: Option<f64>,
    /// The estimate and the actual rows are ten times apart or more.
    pub misestimate: bool,
    pub properties: Vec<(String, String)>,
}

/// The plan as lines, each step before the steps it reads from.
pub fn lines(plan: &Plan) -> Vec<Line> {
    let measured = plan.mode == ExplainMode::Analyze && plan.root.time_ms.is_some();
    let whole = if measured {
        plan.root.time_ms
    } else {
        plan.root.cost
    };
    let mut out = Vec::new();
    walk(&plan.root, 0, measured, whole, &mut out);
    out
}

/// What `node` takes on its own: its total less its inputs' totals.
fn own(node: &PlanNode, measured: bool) -> Option<f64> {
    let of = |n: &PlanNode| if measured { n.time_ms } else { n.cost };
    let total = of(node)?;
    let inputs: f64 = node.children.iter().filter_map(of).sum();
    Some((total - inputs).max(0.0))
}

fn walk(node: &PlanNode, depth: usize, measured: bool, whole: Option<f64>, out: &mut Vec<Line>) {
    let share = match (own(node, measured), whole) {
        (Some(o), Some(w)) if w > 0.0 && w.is_finite() => Some((o / w).clamp(0.0, 1.0)),
        _ => None,
    };
    let misestimate = match (node.estimated_rows, node.actual_rows) {
        (Some(e), Some(a)) => e.max(a) / e.min(a).max(1.0) >= 10.0,
        _ => false,
    };
    out.push(Line {
        depth,
        operator: node.operator.clone(),
        target: node.target.clone(),
        estimated_rows: node.estimated_rows,
        actual_rows: node.actual_rows,
        cost: node.cost,
        time_ms: node.time_ms,
        share,
        misestimate,
        properties: node.properties.clone(),
    });
    for child in &node.children {
        walk(child, depth + 1, measured, whole, out);
    }
}

/// A figure as the plan shows it: thousands separated, at most two decimals.
pub fn figure(v: f64) -> String {
    let text = format!("{v:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let (sign, rest) = match text.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", text),
    };
    let (int, frac) = rest
        .split_once('.')
        .map_or((rest, None), |(i, f)| (i, Some(f)));
    let int = int
        .parse::<u64>()
        .map_or_else(|_| int.to_owned(), crate::grid::thousands);
    match frac {
        Some(f) => format!("{sign}{int}.{f}"),
        None => format!("{sign}{int}"),
    }
}

thread_local! {
    static SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Reads the plan of `statement` into tab `tab`'s results and shows it; `analyze` asks for a
/// measured plan.
pub fn explain(tab: &str, statement: String, analyze: bool) {
    let state = ui();
    let Some(out) = state.outputs.with_untracked(|m| m.get(tab).copied()) else {
        return;
    };
    let Some(connection) = state
        .tabs
        .with_untracked(|t| t.iter().find(|t| t.id == tab).map(|t| t.connection.clone()))
    else {
        return;
    };
    if statement.trim().is_empty() {
        state.notice.set(Some(
            "Put the cursor in a statement to see its plan.".into(),
        ));
        return;
    }
    let seq = SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    out.plan.set(Some(PlanRequest {
        tab: tab.to_owned(),
        connection: connection.clone(),
        statement: statement.clone(),
        analyze,
        seq,
        state: PlanState::Reading,
    }));
    out.plan_shown.set(true);
    let scope = crate::tabs::scope_of(tab);
    leptos::task::spawn_local(async move {
        let reply = ipc::call::<_, Plan>(
            "explain",
            &serde_json::json!({
                "id": connection, "statement": statement, "analyze": analyze, "scope": scope,
            }),
        )
        .await;
        out.plan.update(|p| {
            if let Some(p) = p.as_mut().filter(|p| p.seq == seq) {
                p.state = match reply {
                    Ok(plan) => PlanState::Ready(plan),
                    Err(e) => PlanState::Failed(e.to_string()),
                };
            }
        });
    });
}

/// Stops the measured plan being read in `out`.
fn cancel(out: Output) {
    let Some(req) = out.plan.get_untracked() else {
        return;
    };
    out.plan.update(|p| {
        if let Some(p) = p.as_mut().filter(|p| p.seq == req.seq) {
            p.state = PlanState::Failed("The plan was cancelled.".into());
        }
    });
    leptos::task::spawn_local(async move {
        if let Err(e) = ipc::call::<_, ()>(
            "cancel_explain",
            &serde_json::json!({ "id": req.connection }),
        )
        .await
        {
            ui().notice.set(Some(e.to_string()));
        }
    });
}

/// The plan shown in a tab's results.
#[component]
pub fn PlanView(out: Output) -> impl IntoView {
    let state = ui();
    let picked = RwSignal::new(0usize);
    let raw = RwSignal::new(false);
    // A new plan starts with its first step picked.
    Effect::new(move |_| {
        out.plan.with(|p| p.as_ref().map(|p| p.seq));
        picked.set(0);
    });
    let can_measure = move || {
        out.plan.with(|p| {
            p.as_ref().is_some_and(|p| {
                state.live.with(|m| {
                    m.get(&p.connection)
                        .and_then(|l| l.capabilities.explain.as_ref())
                        .is_some_and(|e| e.analyze)
                })
            })
        })
    };
    let measure = move |_| {
        if let Some(req) = out.plan.get_untracked() {
            explain(&req.tab, req.statement, true);
        }
    };
    let copy_raw = move |_| {
        let Some(text) = out
            .plan
            .with_untracked(|p| match p.as_ref().map(|p| &p.state) {
                Some(PlanState::Ready(plan)) => Some(plan.raw.clone()),
                _ => None,
            })
        else {
            return;
        };
        leptos::task::spawn_local(async move {
            state.notice.set(Some(if ipc::to_clipboard(&text).await {
                "The plan is on the clipboard.".to_owned()
            } else {
                "The clipboard refused the text.".to_owned()
            }));
        });
    };
    move || {
        let Some(req) = out.plan.get() else {
            return view! { <div class="message">"Explain shows how the server runs a statement."</div> }.into_any();
        };
        let plan = match req.state {
            PlanState::Reading => {
                let text = if req.analyze {
                    "Running the statement to measure its plan…"
                } else {
                    "Reading the plan…"
                };
                return view! {
                    <div class="plan">
                        <div class="message plan-reading">
                            {text}
                            {req.analyze.then(|| view! {
                                <button class="btn small plan-cancel" on:click=move |_| cancel(out)>"Cancel"</button>
                            })}
                        </div>
                    </div>
                }
                .into_any();
            }
            PlanState::Failed(e) => {
                return view! { <div class="message error plan-error">{e}</div> }.into_any();
            }
            PlanState::Ready(plan) => plan,
        };
        let measured = plan.mode == ExplainMode::Analyze;
        let (title, note) = if measured {
            (
                "Measured plan",
                "The statement ran so that each step could be timed; its rows were not kept.",
            )
        } else if req.analyze {
            (
                "Estimated plan",
                "Only statements that read are run to measure them. This one could change data, so this is the optimizer's estimate.",
            )
        } else {
            (
                "Estimated plan",
                "The optimizer's estimate. The statement did not run.",
            )
        };
        let lines = lines(&plan);
        let has = |f: fn(&Line) -> bool| lines.iter().any(f);
        let has_estimate = has(|l| l.estimated_rows.is_some());
        let has_actual = has(|l| l.actual_rows.is_some());
        let has_cost = has(|l| l.cost.is_some());
        let has_time = has(|l| l.time_ms.is_some());
        let has_share = has(|l| l.share.is_some());
        let share_title = if measured && has_time {
            "The share of the time this step takes on its own"
        } else {
            "The share of the cost this step takes on its own"
        };
        let num = |v: Option<f64>| v.map(figure).unwrap_or_default();
        let raw_text = plan.raw.clone();
        let details = lines.clone();
        view! {
            <div class="plan">
                <div class="plan-bar">
                    <strong class="plan-title">{title}</strong>
                    <span class="plan-note">{note}</span>
                    <span class="spacer"></span>
                    {(!measured && !req.analyze && can_measure()).then(|| view! {
                        <button class="btn small plan-measure" on:click=measure
                            title="Runs the statement to time each step. Only statements that read are run.">"Measure"</button>
                    })}
                    <button class="btn small plan-raw-toggle" aria-pressed=move || raw.get().to_string()
                        on:click=move |_| raw.update(|r| *r = !*r)>{move || if raw.get() { "Show tree" } else { "Show text" }}</button>
                    <button class="btn small plan-copy" on:click=copy_raw>"Copy text"</button>
                </div>
                <div class="plan-body" hidden=move || raw.get()>
                    <div class="plan-tree-wrap">
                        <table class="plan-tree">
                            <thead><tr>
                                <th>"Step"</th>
                                <th>"On"</th>
                                {has_estimate.then(|| view! { <th class="num" title="Rows the optimizer expects">"Rows expected"</th> })}
                                {has_actual.then(|| view! { <th class="num" title="Rows the step returned">"Rows"</th> })}
                                {has_cost.then(|| view! { <th class="num" title="The optimizer's cost, in the server's own units, with the steps below">"Cost"</th> })}
                                {has_time.then(|| view! { <th class="num" title="Milliseconds, with the steps below">"Time (ms)"</th> })}
                                {has_share.then(|| view! { <th class="share" title=share_title>"Share"</th> })}
                            </tr></thead>
                            <tbody>
                                {lines.into_iter().enumerate().map(|(i, l)| {
                                    let pct = l.share.map(|s| s * 100.0);
                                    view! {
                                        <tr class:on=move || picked.get() == i class:hot=pct.is_some_and(|p| p >= 30.0)
                                            on:click=move |_| picked.set(i)>
                                            <td class="op" style:padding-inline-start=format!("{}px", 8 + l.depth * 16)>
                                                {(l.depth > 0).then(|| view! { <span class="branch" aria-hidden="true">"└ "</span> })}
                                                {l.operator.clone()}
                                            </td>
                                            <td class="target">{l.target.clone().unwrap_or_default()}</td>
                                            {has_estimate.then(|| view! { <td class="num">{num(l.estimated_rows)}</td> })}
                                            {has_actual.then(|| view! {
                                                <td class="num" class:miss=l.misestimate
                                                    title=l.misestimate.then_some("The estimate is ten times off or more")>{num(l.actual_rows)}</td>
                                            })}
                                            {has_cost.then(|| view! { <td class="num">{num(l.cost)}</td> })}
                                            {has_time.then(|| view! { <td class="num">{num(l.time_ms)}</td> })}
                                            {has_share.then(|| view! {
                                                <td class="share">{pct.map(|p| view! {
                                                    <span class="bar"><span style:width=format!("{p:.1}%")></span></span>
                                                    <span class="pct">{format!("{p:.0}%")}</span>
                                                })}</td>
                                            })}
                                        </tr>
                                    }
                                }).collect_view()}
                            </tbody>
                        </table>
                    </div>
                    <aside class="plan-props" aria-label="The step's details">
                        {move || details.get(picked.get()).map(|l| view! {
                            <strong>{l.operator.clone()}</strong>
                            {l.properties.is_empty().then(|| view! { <p class="detail">"No other details."</p> })}
                            <dl>
                                {l.properties.iter().map(|(k, v)| view! { <dt>{k.clone()}</dt><dd>{v.clone()}</dd> }).collect_view()}
                            </dl>
                        })}
                    </aside>
                </div>
                <pre class="plan-raw" hidden=move || !raw.get()>{raw_text}</pre>
            </div>
        }
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(op: &str, cost: f64, time: Option<f64>, children: Vec<PlanNode>) -> PlanNode {
        PlanNode {
            operator: op.into(),
            cost: Some(cost),
            time_ms: time,
            children,
            ..PlanNode::default()
        }
    }

    #[test]
    fn each_step_shows_its_own_share_of_the_whole() {
        let plan = Plan {
            mode: ExplainMode::Estimate,
            root: node(
                "Hash Join",
                100.0,
                None,
                vec![
                    node("Seq Scan", 60.0, None, vec![]),
                    node(
                        "Hash",
                        30.0,
                        None,
                        vec![node("Seq Scan", 25.0, None, vec![])],
                    ),
                ],
            ),
            raw: String::new(),
        };
        let l = lines(&plan);
        let ops: Vec<(usize, &str)> = l.iter().map(|l| (l.depth, l.operator.as_str())).collect();
        assert_eq!(
            ops,
            [
                (0, "Hash Join"),
                (1, "Seq Scan"),
                (1, "Hash"),
                (2, "Seq Scan")
            ]
        );
        let shares: Vec<f64> = l.iter().map(|l| l.share.unwrap()).collect();
        assert_eq!(shares, [0.1, 0.6, 0.05, 0.25]);
    }

    #[test]
    fn a_measured_plan_shares_out_the_time() {
        let mut scan = node("Seq Scan", 50.0, Some(8.0), vec![]);
        scan.estimated_rows = Some(10.0);
        scan.actual_rows = Some(5_000.0);
        let plan = Plan {
            mode: ExplainMode::Analyze,
            root: node("Sort", 60.0, Some(10.0), vec![scan]),
            raw: String::new(),
        };
        let l = lines(&plan);
        assert_eq!(l[0].share, Some(0.2));
        assert_eq!(l[1].share, Some(0.8));
        assert!(l[1].misestimate);
        assert!(!l[0].misestimate);
    }

    #[test]
    fn steps_without_figures_have_no_share() {
        let plan = Plan {
            mode: ExplainMode::Estimate,
            root: PlanNode {
                operator: "COLLSCAN".into(),
                ..PlanNode::default()
            },
            raw: String::new(),
        };
        assert_eq!(lines(&plan)[0].share, None);
        // A child costing more than its parent (a server rounding) is not a negative share.
        let odd = Plan {
            mode: ExplainMode::Estimate,
            root: node(
                "Limit",
                1.0,
                None,
                vec![node("Seq Scan", 5.0, None, vec![])],
            ),
            raw: String::new(),
        };
        assert_eq!(lines(&odd)[0].share, Some(0.0));
        assert_eq!(lines(&odd)[1].share, Some(1.0));
    }

    #[test]
    fn figures_are_short_and_grouped() {
        assert_eq!(figure(1234567.0), "1,234,567");
        assert_eq!(figure(12.5), "12.5");
        assert_eq!(figure(0.004), "0");
        assert_eq!(figure(1234.567), "1,234.57");
        assert_eq!(figure(-3.0), "-3");
        assert_eq!(figure(100.0), "100");
    }
}
