//! Results: one tab per result set, a grid that keeps only the rows near the view, the
//! server's messages, export, and editing rows in place.
//!
//! Rows are fetched from the app in blocks as the view scrolls; the app reads them from the
//! server only as far as asked, so a million-row result costs what is on screen.
//!
//! When the app finds the table and key behind a result, its plain columns can be changed.
//! Edits collect here, marked in the grid, and are saved together once the user has read the
//! statements they become.

use crate::icons::{Icon, icon};
use crate::ipc;
use crate::state::{Dialog, Output, ui};
use leptos::prelude::*;
use std::collections::HashMap;
use treasury_core::exec::{ExecutionStatus, SetStatus};
use treasury_core::format::Cell;
use treasury_ipc::{
    CellEdit, CopyFormat, CopyView, EditInfo, Expiry, ExportFormat, ExportView, RowEdits,
    SelectionStats, WindowView,
};
use treasury_sql::narrow::Sort;
use wasm_bindgen::JsCast;

/// Sorting by a click on a column's header, which reads the rows again from the server.
#[derive(Clone, Copy)]
pub struct Sorting {
    /// The columns the rows are sorted by.
    pub order: Signal<Vec<Sort>>,
    /// Called with the clicked column's name, and whether shift was held.
    pub on_sort: Callback<(String, bool)>,
}

/// Filtering and sorting a query's result on the server: the query is read again with the
/// filter and the order laid over it.
#[derive(Clone, Copy)]
pub struct Narrowing {
    /// The filter is a MongoDB query document rather than a SQL condition.
    pub mongo: Signal<bool>,
    /// Called with a result, the filter and the order to read it with.
    pub on_narrow: Callback<(u64, String, Vec<Sort>)>,
}

/// Where `column` stands in `order`: its place from 1 and whether it is sorted largest first.
fn sorted_at(order: &[Sort], column: &str) -> Option<(usize, bool)> {
    order
        .iter()
        .position(|s| s.column == column)
        .map(|i| (i + 1, order[i].descending))
}

/// The height of a grid row, in pixels, as `--row` sets it in the stylesheet.
const ROW_COMFORTABLE: f64 = 24.0;
/// The height of a row when rows are packed tightly, as `--row` is then.
const ROW_COMPACT: f64 = 20.0;

/// The height of a grid row now, in pixels; read where it is tracked, so the rows in view follow
/// a change of density.
fn row_height() -> f64 {
    if ui().compact.get() {
        ROW_COMPACT
    } else {
        ROW_COMFORTABLE
    }
}
const BLOCK: u64 = 200;

pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A time to live in its two largest units: `45 s`, `5 min 3 s`, `2 h`, `3 d 4 h`.
fn duration(seconds: u64) -> String {
    let units = [(86_400, "d"), (3_600, "h"), (60, "min"), (1, "s")];
    let Some(first) = units.iter().position(|(n, _)| seconds >= *n) else {
        return "0 s".to_owned();
    };
    let (big, big_name) = units[first];
    let mut out = format!("{} {big_name}", seconds / big);
    if let Some((small, small_name)) = units.get(first + 1) {
        let rest = seconds % big / small;
        if rest > 0 {
            out.push_str(&format!(" {rest} {small_name}"));
        }
    }
    out
}

/// A key's expiry, for the result bar.
fn expiry_text(e: Expiry) -> String {
    match e {
        Expiry::Never => "Expires: never".to_owned(),
        Expiry::After(s) => format!("Expires in {}", duration(s)),
    }
}

/// A typed amount of a unit as seconds, or why it cannot be one.
fn expiry_seconds(amount: &str, unit: u64) -> Result<u64, &'static str> {
    let n: u64 = amount
        .trim()
        .parse()
        .map_err(|_| "Type the expiry as a whole number.")?;
    if n == 0 {
        return Err("An expiry of 0 deletes the key. Type 1 or more.");
    }
    n.checked_mul(unit).ok_or("That expiry is too far away.")
}

/// The pending value of a cell, if it was edited: `Some(None)` is NULL.
fn pending_value(edits: &RowEdits, row: u64, column: usize) -> Option<Option<String>> {
    edits
        .cells
        .iter()
        .rev()
        .find(|c| c.row == row && c.column == column)
        .map(|c| c.value.clone())
}

/// How many cells and rows the pending edits change.
fn change_count(edits: &RowEdits) -> usize {
    let mut cells: Vec<(u64, usize)> = edits
        .cells
        .iter()
        .filter(|c| !edits.deletes.contains(&c.row))
        .map(|c| (c.row, c.column))
        .collect();
    cells.sort_unstable();
    cells.dedup();
    let mut rows = edits.deletes.clone();
    rows.sort_unstable();
    rows.dedup();
    cells.len() + rows.len() + edits.inserts.len() + usize::from(edits.expire.is_some())
}

/// The rectangle between the cell first clicked and the one shift-clicked: rows and columns,
/// both ends included.
fn rectangle(anchor: (u64, usize), focus: (u64, usize)) -> ((u64, u64), (usize, usize)) {
    (
        (anchor.0.min(focus.0), anchor.0.max(focus.0)),
        (anchor.1.min(focus.1), anchor.1.max(focus.1)),
    )
}

/// What a new row shows in column `c`: the value typed, NULL, or that the default applies.
fn new_value(row: &[(usize, Option<String>)], c: usize) -> Option<Option<String>> {
    row.iter()
        .rev()
        .find(|(col, _)| *col == c)
        .map(|(_, v)| v.clone())
}

/// Focuses and selects the cell editor once it is in the page.
fn focus_cell_editor() {
    request_animation_frame(|| {
        let input = document()
            .query_selector(".cell-input")
            .ok()
            .flatten()
            .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok());
        if let Some(input) = input {
            let _ = input.focus();
            input.select();
        }
    });
}

/// What a result set without rows says: how many rows the statement changed.
fn changed(affected: Option<u64>) -> String {
    match affected {
        Some(1) => "1 row changed".into(),
        Some(n) => format!("{} rows changed", thousands(n)),
        None => "Done".into(),
    }
}

/// The footer's line for set `set` of a result: its rows, and how long the statement took once
/// it has finished; `None` when there is nothing to say yet.
fn foot_text(set: Option<&SetStatus>, finished: bool, elapsed_ms: Option<u64>) -> Option<String> {
    let rows = set.filter(|s| !s.columns.is_empty()).map(|s| {
        let shown = thousands(s.rows);
        if s.limited {
            format!("First {shown} rows (limited)")
        } else if s.complete && s.rows == 1 {
            "1 row".to_owned()
        } else if s.complete {
            format!("{shown} rows")
        } else {
            format!("{shown}+ rows, more as you scroll")
        }
    });
    let took = elapsed_ms
        .filter(|_| finished)
        .map(|ms| crate::overview::duration_text(ms as f64));
    match (rows, took) {
        (Some(r), Some(t)) => Some(format!("{r} in {t}")),
        (Some(r), None) => Some(r),
        (None, Some(t)) => Some(format!("Took {t}")),
        (None, None) => None,
    }
}

/// The figures for a selection, short enough for the footer.
fn stats_text(s: &SelectionStats) -> String {
    let mut parts = vec![format!("{} cells", thousands(s.cells))];
    if s.numbers > 0 {
        let about = if s.approximate { "about " } else { "" };
        let figures = [
            ("sum", s.sum.as_deref(), about),
            ("avg", s.average.as_deref(), about),
            ("min", s.min.as_deref(), ""),
            ("max", s.max.as_deref(), ""),
        ];
        for (name, value, about) in figures {
            if let Some(v) = value {
                parts.push(format!("{name} {about}{v}"));
            }
        }
    } else {
        parts.push(format!("{} distinct", thousands(s.distinct)));
    }
    if s.cut {
        parts.push("of the first rows".to_owned());
    }
    parts.join(" · ")
}

/// Every figure for a selection, one per line, for the footer's tooltip.
fn stats_detail(s: &SelectionStats) -> String {
    let mut lines = vec![
        format!("Cells: {}", thousands(s.cells)),
        format!("Not NULL: {}", thousands(s.values)),
        format!("Distinct: {}", thousands(s.distinct)),
        format!("Numbers: {}", thousands(s.numbers)),
    ];
    for (name, value) in [
        ("Sum", &s.sum),
        ("Average", &s.average),
        ("Smallest", &s.min),
        ("Largest", &s.max),
    ] {
        if let Some(v) = value {
            lines.push(format!("{name}: {v}"));
        }
    }
    if s.approximate {
        lines.push(
            "The sum and average are rounded: a floating-point number is among the values.".into(),
        );
    }
    if s.cut {
        lines.push("Only the first 100,000 rows of the selection were read.".into());
    }
    lines.join("\n")
}

/// The result tabs: each set of each result, as `(result index, set index, label)`. With
/// several results ("Run all"), each label starts with the statement's number, and a statement
/// without sets yet still gets a tab saying how it stands.
fn tabs_of(
    results: &[u64],
    statuses: &HashMap<u64, ExecutionStatus>,
) -> Vec<(usize, usize, String)> {
    let many = results.len() > 1;
    let mut tabs = Vec::new();
    for (ri, rid) in results.iter().enumerate() {
        let status = statuses.get(rid);
        let sets = status.map_or(&[][..], |s| s.sets.as_slice());
        if sets.is_empty() && many {
            let what = match status {
                Some(s) if s.error.is_some() => "Failed",
                Some(s) if s.finished => "Done",
                _ => "Running…",
            };
            tabs.push((ri, 0, format!("{} · {what}", ri + 1)));
        }
        for (si, set) in sets.iter().enumerate() {
            let label = match (set.columns.is_empty(), many, sets.len()) {
                (true, _, _) => changed(set.affected),
                (false, true, 1) => "Result".to_owned(),
                (false, _, _) => format!("Result {}", si + 1),
            };
            tabs.push((
                ri,
                si,
                if many {
                    format!("{} · {label}", ri + 1)
                } else {
                    label
                },
            ));
        }
    }
    tabs
}

/// Above a query's result: the filter box, and the order its rows are read in. Both are laid
/// over the query on the server.
#[component]
fn ResultFilter(
    rid: u64,
    narrowed: RwSignal<HashMap<u64, crate::state::Narrowed>>,
    narrowing: Narrowing,
) -> impl IntoView {
    let view = Memo::new(move |_| narrowed.with(|m| m.get(&rid).cloned()).unwrap_or_default());
    // What the box holds; the filter itself changes only when it is applied.
    let draft = RwSignal::new(view.get_untracked().filter);
    let apply = move || {
        narrowing
            .on_narrow
            .run((rid, draft.get_untracked(), view.get_untracked().order));
    };
    let clear = move || {
        draft.set(String::new());
        narrowing
            .on_narrow
            .run((rid, String::new(), view.get_untracked().order));
    };
    let unsort = move |_| {
        narrowing
            .on_narrow
            .run((rid, view.get_untracked().filter, Vec::new()));
    };
    let mongo = narrowing.mongo;
    view! {
        <div class="data-head result-filter">
        <div class="data-filter" role="search" aria-label="Filter the result">
            <span class="filter-label" aria-hidden="true">{move || if mongo.get() { "Filter" } else { "WHERE" }}</span>
            <input class="filter-input" type="text" spellcheck="false" autocomplete="off"
                aria-label=move || if mongo.get() { "Filter the documents with a query document" } else { "Filter the rows with a SQL condition" }
                placeholder=move || if mongo.get() {
                    r#"A query document over the result, for example {"status": "open"}; Enter applies it"#
                } else {
                    "A SQL condition over the result's columns, for example total > 100; Enter applies it"
                }
                prop:value=move || draft.get()
                on:input=move |ev| draft.set(event_target_value(&ev))
                on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                    "Enter" => {
                        ev.prevent_default();
                        apply();
                    }
                    "Escape" => draft.set(view.get_untracked().filter),
                    _ => {}
                } />
            <button class="btn small filter-apply" title="Run the statement again for the rows that match"
                on:click=move |_| apply()>"Apply"</button>
            <button class="btn small filter-clear" title="Run the statement again for every row"
                disabled=move || view.with(|v| v.filter.is_empty()) && draft.with(String::is_empty)
                on:click=move |_| clear()>"Clear"</button>
            {move || {
                let order = view.with(|v| v.order.clone());
                (!order.is_empty()).then(|| view! {
                    <span class="sort-state" title="Click a column header to sort by it; shift-click to sort by several">
                        {format!("Sorted by {}", crate::objects::order_text(&order))}
                    </span>
                    <button class="btn small sort-clear" on:click=unsort>"Clear sort"</button>
                })
            }}
        </div>
        {move || view.with(|v| v.error.clone()).map(|e| view! {
            <div class="note danger data-error" role="alert">{e}</div>
        })}
        </div>
    }
}

#[component]
pub fn Results(
    /// The tab's results and how they stand.
    out: Output,
    /// Called with a result whose edits were saved, to run its statement again.
    #[prop(into)]
    on_saved: Callback<u64>,
    /// Sorting on the server, for a table's Data page; without it the headers do not sort.
    #[prop(optional_no_strip)]
    sorting: Option<Sorting>,
    /// Filtering and sorting a query's result on the server, for a SQL editor's results.
    #[prop(optional_no_strip)]
    narrowing: Option<Narrowing>,
) -> impl IntoView {
    let state = ui();
    let panel = state.row_panel;
    let toggle_panel = move || {
        let open = !panel.get_untracked();
        panel.set(open);
        crate::home::set_setting(
            treasury_ipc::Setting::RowPanel,
            serde_json::Value::Bool(open),
        );
    };
    let results = out.results;
    let statuses = out.statuses;
    // The result shown, and which of its sets.
    let pick = RwSignal::new((0usize, 0usize));
    let result = Memo::new(move |_| {
        let i = pick.get().0;
        results.with(|r| r.get(i).copied())
    });
    let set = Memo::new(move |_| pick.get().1);
    let status = Memo::new(move |_| {
        result
            .get()
            .and_then(|r| statuses.with(|m| m.get(&r).cloned()))
    });
    // Whether the shown set has columns: a statement that only reports a count has none, and
    // then the row panel, the chart and export have nothing to work with.
    let has_columns = Memo::new(move |_| {
        status.with(|st| {
            st.as_ref()
                .and_then(|st| st.sets.get(set.get()))
                .is_some_and(|s| !s.columns.is_empty())
        })
    });
    // The shown result, when its rows can be filtered and sorted on the server.
    let narrowed = out.narrowed;
    let narrowable = Memo::new(move |_| {
        narrowing?;
        result
            .get()
            .filter(|r| narrowed.with(|m| m.contains_key(r)))
    });
    let sorting = sorting.or_else(|| {
        let n = narrowing?;
        Some(Sorting {
            order: Signal::derive(move || {
                narrowable
                    .get()
                    .and_then(|r| narrowed.with(|m| m.get(&r).map(|v| v.order.clone())))
                    .unwrap_or_default()
            }),
            on_sort: Callback::new(move |(column, add): (String, bool)| {
                let Some(r) = narrowable.get_untracked() else {
                    return;
                };
                let Some(v) = narrowed.with_untracked(|m| m.get(&r).cloned()) else {
                    return;
                };
                let order = treasury_sql::narrow::cycled(&v.order, &column, add);
                n.on_narrow.run((r, v.filter, order));
            }),
        })
    });
    let blocks = RwSignal::new(HashMap::<u64, Vec<Vec<Cell>>>::new());
    let loading = RwSignal::new(Vec::<u64>::new());
    let scroll = RwSignal::new(0.0f64);
    let height = RwSignal::new(400.0f64);
    let viewport = NodeRef::<leptos::html::Div>::new();
    // Editing.
    let info = RwSignal::new(None::<EditInfo>);
    let asked = RwSignal::new(None::<(u64, usize)>);
    let unsaved = out.pending;
    let pending = RwSignal::new(RowEdits::default());
    Effect::new(move |_| unsaved.set(pending.with(change_count)));
    let selected = RwSignal::new(None::<(u64, usize)>);
    // Where a shift-click selection starts.
    let anchor = RwSignal::new(None::<(u64, usize)>);
    let editing = RwSignal::new(None::<(u64, usize)>);
    // A cell of a new row being typed in: the row's place among the new rows, and the column.
    let editing_new = RwSignal::new(None::<(usize, usize)>);
    let draft = RwSignal::new(String::new());
    // A field of the row panel being changed, and what it holds so far.
    let panel_editing = RwSignal::new(None::<(u64, usize)>);
    let panel_draft = RwSignal::new(String::new());
    // The key's expiry being changed: whether the editor is open, the amount and the unit's
    // length in seconds.
    let expiry_open = RwSignal::new(false);
    let expiry_amount = RwSignal::new(String::new());
    let expiry_unit = RwSignal::new(60u64);

    let reset_edits = move || {
        info.set(None);
        asked.set(None);
        pending.set(RowEdits::default());
        selected.set(None);
        anchor.set(None);
        editing.set(None);
        editing_new.set(None);
        panel_editing.set(None);
        expiry_open.set(false);
    };

    let set_expiry = move |_| match expiry_seconds(
        &expiry_amount.get_untracked(),
        expiry_unit.get_untracked(),
    ) {
        Ok(seconds) => {
            pending.update(|p| p.expire = Some(Expiry::After(seconds)));
            expiry_open.set(false);
        }
        Err(why) => state.notice.set(Some(why.to_owned())),
    };
    let never_expire = move |_| {
        pending.update(|p| p.expire = Some(Expiry::Never));
        expiry_open.set(false);
    };

    // A click selects a cell; a shift-click selects the rectangle up to it.
    let pick_cell = move |ev: &web_sys::MouseEvent, at: (u64, usize)| {
        if !(ev.shift_key() && anchor.get_untracked().is_some()) {
            anchor.set(Some(at));
        }
        selected.set(Some(at));
    };
    let selection = move || {
        anchor
            .get()
            .zip(selected.get())
            .map(|(a, f)| rectangle(a, f))
    };

    // The value viewer, for one cell in full.
    let open_value = move |at: Option<(u64, usize)>| {
        let (Some(rid), Some((row, column))) = (result.get_untracked(), at) else {
            return;
        };
        let s = set.get_untracked();
        let Some(col) = status.with_untracked(|st| {
            st.as_ref()
                .and_then(|st| st.sets.get(s))
                .and_then(|set| set.columns.get(column).cloned())
        }) else {
            return;
        };
        state.dialog.set(Dialog::Value {
            result: rid,
            set: s,
            row,
            column,
            name: col.name,
            type_name: col.type_name,
        });
    };

    // Figures for a selection of more than one cell, read from the app; a later selection's
    // answer replaces an earlier one's, whichever arrives first.
    let stats = RwSignal::new(None::<SelectionStats>);
    let stats_seq = StoredValue::new(0u64);
    Effect::new(move |_| {
        let area = selection();
        let rid = result.get();
        let s = set.get();
        let seq = stats_seq.get_value() + 1;
        stats_seq.set_value(seq);
        stats.set(None);
        let (Some(rid), Some(((r0, r1), (c0, c1)))) = (rid, area) else {
            return;
        };
        if r0 == r1 && c0 == c1 {
            return;
        }
        leptos::task::spawn_local(async move {
            let reply = ipc::call::<_, SelectionStats>(
                "selection_stats",
                &serde_json::json!({
                    "result": rid, "set": s, "start": r0, "end": r1 + 1,
                    "columns": (c0..=c1).collect::<Vec<_>>(),
                }),
            )
            .await;
            if stats_seq.get_value() == seq
                && let Ok(st) = reply
            {
                stats.set(Some(st));
            }
        });
    });

    let refresh = move |rid: u64| {
        leptos::task::spawn_local(async move {
            let mut status =
                ipc::call::<_, ExecutionStatus>("status", &serde_json::json!({ "result": rid }))
                    .await;
            // Every set read in full but not finished: the server may have nothing more to
            // send, which only reading on shows. Then the time it took and the history follow.
            if let Ok(s) = &status
                && !s.finished
                && !s.sets.is_empty()
                && s.sets.iter().all(|set| set.complete)
            {
                status = ipc::call::<_, ExecutionStatus>(
                    "settle",
                    &serde_json::json!({ "result": rid }),
                )
                .await;
            }
            if let Ok(s) = status {
                // A statement that has just finished is in the history now.
                let was = statuses.with_untracked(|m| m.get(&rid).is_some_and(|o| o.finished));
                let finished = s.finished;
                statuses.update(|m| {
                    m.insert(rid, s);
                });
                if finished && !was {
                    state.history_changed();
                }
            }
        });
    };

    let fetch = move |rid: u64, block: u64| {
        if blocks.with_untracked(|b| b.contains_key(&block))
            || loading.with_untracked(|l| l.contains(&block))
        {
            return;
        }
        loading.update(|l| l.push(block));
        let s = set.get_untracked();
        leptos::task::spawn_local(async move {
            let w = ipc::call::<_, WindowView>(
                "window",
                &serde_json::json!({ "result": rid, "set": s, "start": block * BLOCK, "count": BLOCK }),
            )
            .await;
            loading.update(|l| l.retain(|b| *b != block));
            match w {
                Ok(w) => blocks.update(|b| {
                    b.insert(block, w.rows);
                }),
                Err(e) => state.notice.set(Some(e.to_string())),
            }
            refresh(rid);
        });
    };

    // Which result to show when the list changes: the one a run produced, the latest
    // statement of a script, or the statement run again after its rows were saved.
    Effect::new(move |prev: Option<Vec<u64>>| {
        let now = results.get();
        statuses.update(|m| m.retain(|rid, _| now.contains(rid)));
        for rid in &now {
            if !statuses.with_untracked(|m| m.contains_key(rid)) {
                refresh(*rid);
            }
        }
        let shown = match &prev {
            Some(p) if now.len() > p.len() => now.len() - 1,
            Some(p) if now.len() == p.len() => now
                .iter()
                .zip(p)
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| pick.get_untracked().0),
            _ => 0,
        };
        pick.set((shown.min(now.len().saturating_sub(1)), 0));
        now
    });

    // Another result or set starts from the top, with nothing pending.
    Effect::new(move |_| {
        let (rid, _) = (result.get(), set.get());
        blocks.set(HashMap::new());
        scroll.set(0.0);
        if let Some(el) = viewport.get_untracked() {
            el.set_scroll_top(0);
        }
        reset_edits();
        if let Some(rid) = rid {
            fetch(rid, 0);
        }
    });

    // Fetch the blocks the view needs.
    Effect::new(move |_| {
        let (Some(rid), Some(st)) = (result.get(), status.get()) else {
            return;
        };
        let Some(s) = st.sets.get(set.get()) else {
            return;
        };
        let first = (scroll.get() / row_height()) as u64;
        let last = first + (height.get() / row_height()) as u64 + 40;
        let known = s.rows;
        for block in (first / BLOCK)..=(last / BLOCK) {
            if block * BLOCK < known || (!s.complete && block * BLOCK <= known) {
                fetch(rid, block);
            }
        }
    });

    // Once a result set's columns are known, ask whether its rows can be edited.
    Effect::new(move |_| {
        let (Some(rid), Some(st)) = (result.get(), status.get()) else {
            return;
        };
        let i = set.get();
        if asked.get_untracked() == Some((rid, i))
            || st.sets.get(i).is_none_or(|s| s.columns.is_empty())
        {
            return;
        }
        asked.set(Some((rid, i)));
        leptos::task::spawn_local(async move {
            let reply = ipc::call::<_, EditInfo>(
                "edit_info",
                &serde_json::json!({ "result": rid, "set": i }),
            )
            .await;
            // The answer is for a result that may have been replaced meanwhile.
            if asked.get_untracked() == Some((rid, i)) {
                info.set(Some(reply.unwrap_or_else(|e| EditInfo {
                    reason: Some(e.to_string()),
                    ..EditInfo::default()
                })));
            }
        });
    });

    // The review dialog saved the edits: read the rows again.
    Effect::new(move |_| {
        if let Some(rid) = state
            .saved
            .get()
            .filter(|s| Some(*s) == result.get_untracked())
        {
            state.saved.set(None);
            pending.set(RowEdits::default());
            on_saved.run(rid);
        }
    });

    let on_scroll = move |_| {
        if let Some(el) = viewport.get_untracked() {
            scroll.set(f64::from(el.scroll_top()));
            height.set(f64::from(el.client_height()));
        }
    };

    let editable = move |column: usize| {
        info.with(|i| {
            i.as_ref()
                .is_some_and(|i| i.columns.get(column).copied().unwrap_or(false))
        })
    };

    let start_edit = move |row: u64, column: usize, text: String| {
        draft.set(text);
        selected.set(Some((row, column)));
        editing.set(Some((row, column)));
        focus_cell_editor();
    };

    // Ends editing `row`, `column`, keeping the draft unless it is what the cell already shows.
    let commit = move |row: u64, column: usize, shown: Option<String>| {
        if editing.get_untracked() != Some((row, column)) {
            return;
        }
        editing.set(None);
        let value = draft.get_untracked();
        if shown.as_deref() == Some(value.as_str()) {
            return;
        }
        pending.update(|p| {
            p.cells.push(CellEdit {
                row,
                column,
                value: Some(value),
            });
        });
    };

    // Opens field `column` of `row` in the row panel for a new value, holding `text` to start.
    let start_panel_edit = move |row: u64, column: usize, text: String| {
        panel_draft.set(text);
        selected.set(Some((row, column)));
        panel_editing.set(Some((row, column)));
        request_animation_frame(|| {
            let field = document()
                .query_selector(".row-panel .field-input")
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<web_sys::HtmlTextAreaElement>().ok());
            if let Some(field) = field {
                let _ = field.focus();
                field.select();
            }
        });
    };

    // Ends changing a field of the row panel, keeping the new value unless it is what the
    // field already shows.
    let commit_panel = move |row: u64, column: usize, shown: Option<String>| {
        if panel_editing.get_untracked() != Some((row, column)) {
            return;
        }
        panel_editing.set(None);
        let value = panel_draft.get_untracked();
        if shown.as_deref() == Some(value.as_str()) {
            return;
        }
        pending.update(|p| {
            p.cells.push(CellEdit {
                row,
                column,
                value: Some(value),
            });
        });
    };

    let set_null = move |_| {
        if let Some((row, column)) = selected.get_untracked().filter(|(_, c)| editable(*c)) {
            pending.update(|p| {
                p.cells.push(CellEdit {
                    row,
                    column,
                    value: None,
                });
            });
        }
    };

    // Ends typing in a cell of a new row, keeping what was typed.
    let commit_new = move |row: usize, column: usize| {
        if editing_new.get_untracked() != Some((row, column)) {
            return;
        }
        editing_new.set(None);
        let value = draft.get_untracked();
        pending.update(|p| {
            if let Some(r) = p.inserts.get_mut(row) {
                r.retain(|(c, _)| *c != column);
                r.push((column, Some(value)));
            }
        });
    };

    let add_row = move |_| pending.update(|p| p.inserts.push(Vec::new()));

    // Copies the selection as text in `format`, as the app renders it.
    let copy = move |format: CopyFormat| {
        let (Some(rid), Some(((r0, r1), (c0, c1)))) = (result.get_untracked(), selection()) else {
            return;
        };
        let s = set.get_untracked();
        let single = r0 == r1 && c0 == c1;
        leptos::task::spawn_local(async move {
            let reply = ipc::call::<_, CopyView>(
                "copy_rows",
                &serde_json::json!({
                    "result": rid, "set": s, "start": r0, "end": r1 + 1,
                    "columns": (c0..=c1).collect::<Vec<_>>(), "format": format,
                }),
            )
            .await;
            match reply {
                Ok(c) => {
                    // One cell is pasted as its value alone.
                    let text = if single && format == CopyFormat::Tsv {
                        c.text.trim_end_matches(['\n', '\r']).to_owned()
                    } else {
                        c.text
                    };
                    let rows = if c.rows == 1 {
                        "1 row".to_owned()
                    } else {
                        format!("{} rows", thousands(c.rows))
                    };
                    state.notice.set(Some(if !ipc::to_clipboard(&text).await {
                        "The clipboard refused the text.".to_owned()
                    } else if c.cut {
                        format!("Copied the first {rows} as {}.", format.label())
                    } else if single && format == CopyFormat::Tsv {
                        "Copied the value.".to_owned()
                    } else {
                        format!("Copied {rows} as {}.", format.label())
                    }));
                }
                Err(e) => state.notice.set(Some(e.to_string())),
            }
        });
    };

    let toggle_delete = move |_| {
        if let Some((row, _)) = selected.get_untracked() {
            pending.update(|p| {
                if p.deletes.contains(&row) {
                    p.deletes.retain(|r| *r != row);
                } else {
                    p.deletes.push(row);
                }
            });
        }
    };

    let review = move |_| {
        let Some(rid) = result.get_untracked() else {
            return;
        };
        let s = set.get_untracked();
        let edits = pending.get_untracked();
        leptos::task::spawn_local(async move {
            match ipc::call::<_, Vec<String>>(
                "edit_review",
                &serde_json::json!({ "result": rid, "set": s, "edits": edits }),
            )
            .await
            {
                Ok(statements) => state.dialog.set(Dialog::ReviewEdits {
                    result: rid,
                    set: s,
                    statements,
                    edits,
                }),
                Err(e) => state.notice.set(Some(e.to_string())),
            }
        });
    };

    let export = move |format: ExportFormat| {
        let Some(rid) = result.get_untracked() else {
            return;
        };
        let s = set.get_untracked();
        leptos::task::spawn_local(async move {
            let name = format!("result.{}", format.extension());
            let Some(path) = ipc::save_file("Export result", &name).await else {
                return;
            };
            state.notice.set(Some("Exporting…".into()));
            match ipc::call::<_, ExportView>(
                "export_result",
                &serde_json::json!({ "result": rid, "set": s, "path": path, "format": format }),
            )
            .await
            {
                Ok(r) => state.notice.set(Some(format!(
                    "Exported {} rows to {}",
                    thousands(r.rows),
                    r.path.display()
                ))),
                Err(e) => state.notice.set(Some(e.to_string())),
            }
        });
    };

    view! {
        <section class="results" aria-label="Results">
            <div class="result-tabs" role="tablist">
                {move || {
                    let tabs = results.with(|r| statuses.with(|m| tabs_of(r, m)));
                    tabs.into_iter().map(|(ri, si, label)| view! {
                        <button role="tab" class:on=move || !out.plan_shown.get() && pick.get() == (ri, si)
                            aria-selected=move || (!out.plan_shown.get() && pick.get() == (ri, si)).to_string()
                            on:click=move |_| { out.plan_shown.set(false); pick.set((ri, si)); }>{label}</button>
                    }).collect_view()
                }}
                {move || out.plan.with(Option::is_some).then(|| view! {
                    <button role="tab" class="plan-tab" class:on=move || out.plan_shown.get()
                        aria-selected=move || out.plan_shown.get().to_string()
                        on:click=move |_| out.plan_shown.set(true)>"Plan"</button>
                })}
            </div>
            <div class="result-head">
                {move || {
                    let n = narrowing?;
                    let rid = narrowable.get()?;
                    (!out.plan_shown.get()).then(|| view! { <ResultFilter rid=rid narrowed=narrowed narrowing=n /> })
                }}
            </div>
            {move || out.plan_shown.get().then(|| view! { <crate::plan::PlanView out=out /> })}
            <div class="result-body" hidden=move || out.plan_shown.get()>
            {move || out.chart_shown.get().then(|| view! {
                <crate::chart::ChartView result=result set=set status=status />
            })}
            <div class="grid" node_ref=viewport on:scroll=on_scroll role="grid" tabindex="0"
                hidden=move || out.chart_shown.get()
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    let typing = editing.get_untracked().is_some() || editing_new.get_untracked().is_some();
                    if !typing && (ev.ctrl_key() || ev.meta_key()) && ev.key().eq_ignore_ascii_case("c") {
                        ev.prevent_default();
                        copy(CopyFormat::Tsv);
                    } else if ev.key() == "F7" {
                        ev.prevent_default();
                        toggle_panel();
                    } else if !typing && ev.shift_key() && ev.key() == "Enter" {
                        ev.prevent_default();
                        open_value(selected.get_untracked());
                    }
                }>
                {move || {
                    let st = status.get();
                    let error = st.as_ref().and_then(|s| s.error.clone());
                    let Some(s) = st.as_ref().and_then(|st| st.sets.get(set.get()).cloned()) else {
                        return match (result.get(), error) {
                            (_, Some(e)) => view! { <div class="message error">{e.to_string()}</div> }.into_any(),
                            (Some(_), None) => view! { <div class="message">"Running…"</div> }.into_any(),
                            (None, None) => view! { <div class="message">"Run a statement to see its result here."</div> }.into_any(),
                        };
                    };
                    if s.columns.is_empty() {
                        let text = match s.affected {
                            Some(1) => "1 row changed.".to_owned(),
                            Some(n) => format!("{} rows changed.", thousands(n)),
                            None => "Done.".to_owned(),
                        };
                        return view! { <div class="message">{text}</div> }.into_any();
                    }
                    let numeric: Vec<bool> = s.columns.iter().map(|c| c.kind.is_numeric()).collect();
                    let can_edit: Vec<bool> = (0..s.columns.len()).map(editable).collect();
                    let total = s.rows;
                    let first = ((scroll.get() / row_height()) as u64).min(total);
                    let count = (height.get() / row_height()) as u64 + 40;
                    let last = (first + count).min(total);
                    let rows = blocks.with(|b| {
                        (first..last).map(|i| {
                            let cells = b.get(&(i / BLOCK)).and_then(|blk| blk.get((i % BLOCK) as usize)).cloned();
                            (i, cells)
                        }).collect::<Vec<_>>()
                    });
                    let edits = pending.get();
                    let sel = selected.get();
                    let open = editing.get();
                    let open_new = editing_new.get();
                    let area = selection();
                    let ncols = s.columns.len();
                    let in_area = move |i: u64, c: usize| area.is_some_and(|((r0, r1), (c0, c1))| (r0..=r1).contains(&i) && (c0..=c1).contains(&c));
                    // Rows to add, above the others so they are seen.
                    let new_rows = edits.inserts.iter().enumerate().map(|(n, row)| {
                        let cells = (0..ncols).map(|c| {
                            let may_edit = can_edit.get(c).copied().unwrap_or(false);
                            if open_new == Some((n, c)) {
                                return view! {
                                    <td class="editing">
                                        <input class="cell-input" aria-label="Value for the new row" prop:value=draft.get_untracked()
                                            on:input=move |ev| draft.set(event_target_value(&ev))
                                            on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                                                "Enter" => { ev.prevent_default(); commit_new(n, c); }
                                                "Escape" => editing_new.set(None),
                                                _ => {}
                                            }
                                            on:blur=move |_| commit_new(n, c) />
                                    </td>
                                }.into_any();
                            }
                            let (label, faint) = match (may_edit, new_value(row, c)) {
                                (false, _) => ("".to_owned(), true),
                                (true, None) => ("default".to_owned(), true),
                                (true, Some(None)) => ("NULL".to_owned(), true),
                                (true, Some(Some(t))) => (t, false),
                            };
                            let start = if faint { String::new() } else { label.clone() };
                            view! {
                                <td class:null=faint class:changed=!faint
                                    on:dblclick=move |_| if may_edit {
                                        draft.set(start.clone());
                                        editing_new.set(Some((n, c)));
                                        focus_cell_editor();
                                    }>{label}</td>
                            }.into_any()
                        }).collect_view();
                        view! {
                            <tr class="new-row">
                                <td class="rownum">
                                    <button class="remove-new" aria-label="Remove this new row" title="Remove this new row"
                                        on:click=move |_| { editing_new.set(None); pending.update(|p| { if n < p.inserts.len() { p.inserts.remove(n); } }); }>"×"</button>
                                </td>
                                {cells}
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <table>
                            <thead><tr>
                                <th class="rownum">"#"</th>
                                {s.columns.iter().map(|c| match sorting.filter(|_| narrowing.is_none() || narrowable.get().is_some()) {
                                    Some(so) => {
                                        let name = c.name.clone();
                                        let at = so.order.with(|o| sorted_at(o, &name));
                                        let several = so.order.with(Vec::len) > 1;
                                        let mark = at.map(|(n, down)| {
                                            let arrow = if down { "↓" } else { "↑" };
                                            if several { format!("{arrow}{n}") } else { arrow.to_owned() }
                                        });
                                        let aria = at.map(|(_, down)| if down { "descending" } else { "ascending" });
                                        let label = name.clone();
                                        view! {
                                            <th class:sorted=at.is_some() aria-sort=aria title=c.type_name.clone()>
                                                <button class="col-sort" title="Sort by this column on the server; shift-click to sort by several"
                                                    on:click=move |ev| so.on_sort.run((name.clone(), ev.shift_key()))>
                                                    {label}
                                                    {mark.map(|m| view! { <span class="sort-mark">{m}</span> })}
                                                </button>
                                                <span class="type">{c.type_name.clone()}</span>
                                            </th>
                                        }.into_any()
                                    }
                                    None => view! {
                                        <th title=c.type_name.clone()>{c.name.clone()}<span class="type">{c.type_name.clone()}</span></th>
                                    }.into_any(),
                                }).collect_view()}
                            </tr></thead>
                            <tbody>
                                {new_rows}
                                <tr class="spacer-row"><td style:height=format!("{}px", first as f64 * row_height())></td></tr>
                                {rows.into_iter().map(|(i, cells)| {
                                    let deleted = edits.deletes.contains(&i);
                                    view! {
                                        <tr class:deleted=deleted>
                                            <td class="rownum" on:click=move |ev| {
                                                // The row number selects the whole row; with shift, the rows up to it.
                                                if !(ev.shift_key() && anchor.get_untracked().is_some()) {
                                                    anchor.set(Some((i, 0)));
                                                }
                                                selected.set(Some((i, ncols.saturating_sub(1))));
                                            }>{(i + 1).to_string()}</td>
                                            {match cells {
                                                Some(cells) => cells.into_iter().enumerate().map(|(c, cell)| {
                                                    let num = numeric.get(c).copied().unwrap_or(false);
                                                    let changed = pending_value(&edits, i, c);
                                                    let (text, null) = match &changed {
                                                        Some(Some(t)) => (t.clone(), false),
                                                        Some(None) => (String::new(), true),
                                                        None => (cell.text.clone(), cell.null),
                                                    };
                                                    let shown = (!null).then(|| text.clone());
                                                    let is_sel = sel == Some((i, c));
                                                    let inside = !is_sel && in_area(i, c);
                                                    let may_edit = can_edit.get(c).copied().unwrap_or(false) && !deleted;
                                                    if open == Some((i, c)) {
                                                        let (on_key, on_blur) = (shown.clone(), shown);
                                                        return view! {
                                                            <td class="editing">
                                                                <input class="cell-input" aria-label="New value" prop:value=draft.get_untracked()
                                                                    on:input=move |ev| draft.set(event_target_value(&ev))
                                                                    on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                                                                        "Enter" => { ev.prevent_default(); commit(i, c, on_key.clone()); }
                                                                        "Escape" => editing.set(None),
                                                                        _ => {}
                                                                    }
                                                                    on:blur=move |_| commit(i, c, on_blur.clone()) />
                                                            </td>
                                                        }.into_any();
                                                    }
                                                    let start_text = text.clone();
                                                    let label = if null { "NULL".to_owned() } else { text.clone() };
                                                    view! {
                                                        <td class:num=num class:null=null class:changed=changed.is_some() class:sel=is_sel class:inrange=inside
                                                            title=if null { String::new() } else { text }
                                                            on:click=move |ev| pick_cell(&ev, (i, c))
                                                            on:dblclick=move |_| if may_edit { start_edit(i, c, start_text.clone()) }>
                                                            {label}
                                                        </td>
                                                    }.into_any()
                                                }).collect_view().into_any(),
                                                None => view! { <td class="null">"…"</td> }.into_any(),
                                            }}
                                        </tr>
                                    }
                                }).collect_view()}
                                <tr class="spacer-row"><td style:height=format!("{}px", (total - last) as f64 * row_height())></td></tr>
                            </tbody>
                        </table>
                    }.into_any()
                }}
                {move || status.get().filter(|s| !s.notices.is_empty()).map(|s| view! {
                    <div class="notices">{s.notices.iter().map(|n| view! { <div>{n.message.clone()}</div> }).collect_view()}</div>
                })}
            </div>
            {move || (panel.get() && has_columns.get()).then(|| view! {
                <aside class="row-panel" aria-label="Selected row">
                    <div class="row-panel-bar">
                        <strong>{move || selected.get().map_or("Row".to_owned(), |(r, _)| format!("Row {}", thousands(r + 1)))}</strong>
                        <button class="btn small row-panel-value" disabled=move || selected.get().is_none()
                            title="The selected value in full (Shift+Enter)"
                            on:click=move |_| open_value(selected.get_untracked())>"Open value"</button>
                        <button class="row-panel-close" aria-label="Close the row panel" title="Close (F7)"
                            on:click=move |_| toggle_panel()>"×"</button>
                    </div>
                    {move || {
                        let st = status.get();
                        let Some(s) = st.as_ref().and_then(|st| st.sets.get(set.get()).cloned()).filter(|s| !s.columns.is_empty()) else {
                            return view! { <p class="message">"No rows to show."</p> }.into_any();
                        };
                        let Some((row, column)) = selected.get() else {
                            return view! { <p class="message">"Select a cell to see its row here."</p> }.into_any();
                        };
                        let Some(cells) = blocks.with(|b| b.get(&(row / BLOCK)).and_then(|blk| blk.get((row % BLOCK) as usize)).cloned()) else {
                            return view! { <p class="message">"Reading…"</p> }.into_any();
                        };
                        let edits = pending.get();
                        let deleted = edits.deletes.contains(&row);
                        let panel_open = panel_editing.get();
                        view! {
                            {deleted.then(|| view! { <p class="note danger">"This row will be deleted when the changes are saved."</p> })}
                            <dl class="row-fields">
                                {s.columns.iter().zip(cells).enumerate().map(|(c, (col, cell))| {
                                    let changed = pending_value(&edits, row, c);
                                    let (text, null) = match &changed {
                                        Some(Some(t)) => (t.clone(), false),
                                        Some(None) => (String::new(), true),
                                        None => (cell.text.clone(), cell.null),
                                    };
                                    let cut = changed.is_none() && cell.truncated;
                                    // A whole value of a column that can be edited is changed in
                                    // place; anything else opens in the value viewer.
                                    let may_edit = editable(c) && !deleted && !cut;
                                    let name = view! {
                                        <dt class:on=c == column>
                                            <span class="fname">{col.name.clone()}</span>
                                            <span class="type">{col.type_name.clone()}</span>
                                        </dt>
                                    };
                                    if panel_open == Some((row, c)) {
                                        let shown = (!null).then(|| text.clone());
                                        let (on_key, on_blur) = (shown.clone(), shown);
                                        return view! {
                                            {name}
                                            <dd class="editing">
                                                <textarea class="field-input" rows="3" spellcheck="false"
                                                    aria-label=format!("New value of {}", col.name)
                                                    prop:value=panel_draft.get_untracked()
                                                    on:input=move |ev| panel_draft.set(event_target_value(&ev))
                                                    on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                                                        "Enter" if !ev.shift_key() => { ev.prevent_default(); commit_panel(row, c, on_key.clone()); }
                                                        "Escape" => { ev.stop_propagation(); panel_editing.set(None); }
                                                        _ => {}
                                                    }
                                                    on:blur=move |_| commit_panel(row, c, on_blur.clone())></textarea>
                                                <span class="detail">"Enter keeps it, Shift+Enter starts a new line, Escape leaves it as it was."</span>
                                            </dd>
                                        }.into_any();
                                    }
                                    let start_text = if null { String::new() } else { text.clone() };
                                    view! {
                                        {name}
                                        <dd class:null=null class:changed=changed.is_some() class:can-edit=may_edit
                                            title=if may_edit { "Double-click to change it" } else { "Double-click for the value in full" }
                                            on:dblclick=move |_| if may_edit { start_panel_edit(row, c, start_text.clone()) } else { open_value(Some((row, c))) }>
                                            {if null { "NULL".to_owned() } else { text }}
                                            {cut.then(|| view! { <span class="cut">"Cut short here. Double-click for the whole value."</span> })}
                                        </dd>
                                    }.into_any()
                                }).collect_view()}
                            </dl>
                        }.into_any()
                    }}
                </aside>
            })}
            </div>
            <div class="result-foot" hidden=move || out.plan_shown.get()>
                {move || status.get().and_then(|st| foot_text(st.sets.get(set.get()), st.finished, st.elapsed_ms))
                    .map(|text| view! { <span class="rows-text">{text}</span> })}
                {move || stats.get().map(|st| view! {
                    <span class="sel-stats" title=stats_detail(&st)>{stats_text(&st)}</span>
                })}
                {move || info.get().map(|i| match (i.table, i.reason) {
                    (Some(t), _) => view! {
                        <span class="detail edit-state">{format!("Rows of {t} can be edited: double-click a cell")}</span>
                    }.into_any(),
                    (None, Some(why)) => {
                        let title = why.clone();
                        view! { <span class="detail edit-state" title=title>{why}</span> }.into_any()
                    }
                    (None, None) => ().into_any(),
                })}
                <span class="spacer" style:flex="1"></span>
                {move || selection().map(|_| view! {
                    <select class="btn small copy-as" aria-label="Copy the selection as" on:change=move |ev| {
                        let v = event_target_value(&ev);
                        if let Some(f) = CopyFormat::ALL.iter().find(|f| f.label() == v) {
                            copy(*f);
                        }
                        // Back to the label, so the same format can be picked again.
                        use wasm_bindgen::JsCast;
                        if let Some(el) = ev.target().and_then(|t| t.dyn_into::<web_sys::HtmlSelectElement>().ok()) {
                            el.set_selected_index(0);
                        }
                    }>
                        <option selected disabled>"Copy as…"</option>
                        {CopyFormat::ALL.iter().map(|f| view! { <option>{f.label()}</option> }).collect_view()}
                    </select>
                })}
                {move || info.with(|i| i.as_ref().is_some_and(|i| i.table.is_some())).then(|| view! {
                    <button class="tool add-row" aria-label="Add row" title="Add a row" on:click=add_row>{icon(Icon::Plus)}</button>
                })}
                {move || info.with(|i| i.as_ref().and_then(|i| i.expiry)).map(|current| {
                    let label = move || match pending.with(|p| p.expire) {
                        Some(e) => format!("{} (unsaved)", expiry_text(e)),
                        None => expiry_text(current),
                    };
                    view! {
                        <button class="btn small expiry" title="The key's expiry as it was when the result arrived. Change it here; it is saved with the other changes."
                            aria-expanded=move || expiry_open.get().to_string()
                            on:click=move |_| expiry_open.update(|o| *o = !*o)>{label}</button>
                        {move || expiry_open.get().then(|| view! {
                            <span class="expiry-edit" role="group" aria-label="New expiry">
                                <label>"Expire in "
                                    <input class="expiry-amount" type="number" min="1" step="1" prop:value=move || expiry_amount.get()
                                        on:input=move |ev| expiry_amount.set(event_target_value(&ev))
                                        on:keydown=move |ev: web_sys::KeyboardEvent| if ev.key() == "Enter" { set_expiry(()); } />
                                </label>
                                <select class="expiry-unit" aria-label="Unit" on:change=move |ev| expiry_unit.set(event_target_value(&ev).parse().unwrap_or(60))>
                                    <option value="1" selected=move || expiry_unit.get() == 1>"seconds"</option>
                                    <option value="60" selected=move || expiry_unit.get() == 60>"minutes"</option>
                                    <option value="3600" selected=move || expiry_unit.get() == 3600>"hours"</option>
                                    <option value="86400" selected=move || expiry_unit.get() == 86400>"days"</option>
                                </select>
                                <button class="btn small primary expiry-set" on:click=move |_| set_expiry(())>"Set"</button>
                                <button class="btn small expiry-never" on:click=never_expire>"Never expire"</button>
                            </span>
                        })}
                    }
                })}
                {move || {
                    let row_selected = selected.get().is_some() && info.with(|i| i.as_ref().is_some_and(|i| i.table.is_some()));
                    row_selected.then(|| {
                        let deleting = selected.get().is_some_and(|(r, _)| pending.with(|p| p.deletes.contains(&r)));
                        view! {
                            <button class="tool set-null" aria-label="Set NULL" title="Set the cell to NULL" on:click=set_null disabled=move || !selected.get().is_some_and(|(_, c)| editable(c))>{icon(Icon::Ban)}</button>
                            <button class="btn small tool delete-row" aria-label=if deleting { "Keep row" } else { "Delete row" }
                                title=if deleting { "Keep the row" } else { "Delete the row when the changes are saved" }
                                aria-pressed=deleting.to_string()
                                on:click=toggle_delete>{icon(Icon::Trash)}</button>
                        }
                    })
                }}
                {move || {
                    let n = pending.with(change_count);
                    (n > 0).then(|| view! {
                        <span class="pending">{if n == 1 { "1 change".to_owned() } else { format!("{n} changes") }}</span>
                        <button class="btn small" on:click=move |_| { pending.set(RowEdits::default()); editing.set(None); editing_new.set(None); }>"Discard"</button>
                        <button class="btn small primary" on:click=review>"Review changes"</button>
                    })
                }}
                {move || has_columns.get().then(|| view! {
                    <button class="tool chart-toggle" aria-label="Chart" aria-pressed=move || out.chart_shown.get().to_string()
                        title="Draw the rows as bars or lines in place of the grid"
                        on:click=move |_| out.chart_shown.update(|c| *c = !*c)>{icon(Icon::ChartColumn)}</button>
                    <button class="tool row-panel-toggle" aria-label="Row panel" aria-pressed=move || panel.get().to_string()
                        title="Show the selected row beside the grid, one field per line (F7)"
                        on:click=move |_| toggle_panel()>{icon(Icon::PanelRight)}</button>
                })}
                {move || result.get().filter(|_| has_columns.get()).map(|_| view! {
                    <span class="export-as-wrap" title="Save every row of the result to a file">
                        {icon(Icon::Download)}
                        <select class="btn small export-as" aria-label="Export the rows as" on:change=move |ev| {
                            let v = event_target_value(&ev);
                            if let Some(f) = ExportFormat::ALL.iter().find(|f| f.label() == v) {
                                export(*f);
                            }
                            // Back to the label, so the same format can be picked again.
                            use wasm_bindgen::JsCast;
                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<web_sys::HtmlSelectElement>().ok()) {
                                el.set_selected_index(0);
                            }
                        }>
                            <option selected disabled>"Export…"</option>
                            {ExportFormat::ALL.iter().map(|f| view! { <option>{f.label()}</option> }).collect_view()}
                        </select>
                    </span>
                })}
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(row: u64, column: usize, value: Option<&str>) -> CellEdit {
        CellEdit {
            row,
            column,
            value: value.map(str::to_owned),
        }
    }

    #[test]
    fn expiries_read_in_their_two_largest_units() {
        assert_eq!(duration(45), "45 s");
        assert_eq!(duration(303), "5 min 3 s");
        assert_eq!(duration(7_200), "2 h");
        assert_eq!(duration(3 * 86_400 + 4 * 3_600 + 59), "3 d 4 h");
        assert_eq!(expiry_text(Expiry::Never), "Expires: never");
        assert_eq!(expiry_text(Expiry::After(90)), "Expires in 1 min 30 s");
    }

    #[test]
    fn a_typed_expiry_is_a_whole_positive_number() {
        assert_eq!(expiry_seconds(" 2 ", 3_600), Ok(7_200));
        assert!(expiry_seconds("0", 60).is_err());
        assert!(expiry_seconds("1.5", 60).is_err());
        assert!(expiry_seconds("-1", 60).is_err());
        assert!(expiry_seconds(&u64::MAX.to_string(), 60).is_err());
    }

    #[test]
    fn the_latest_edit_of_a_cell_is_what_it_shows() {
        let e = RowEdits {
            cells: vec![
                cell(1, 0, Some("a")),
                cell(1, 0, None),
                cell(2, 1, Some("b")),
            ],
            deletes: vec![],
            inserts: vec![],
            expire: None,
        };
        assert_eq!(pending_value(&e, 1, 0), Some(None));
        assert_eq!(pending_value(&e, 2, 1), Some(Some("b".into())));
        assert_eq!(pending_value(&e, 0, 0), None);
    }

    fn status(sets: Vec<SetStatus>, finished: bool) -> ExecutionStatus {
        ExecutionStatus {
            id: 0,
            sets,
            notices: vec![],
            dropped_notices: 0,
            finished,
            error: None,
            elapsed_ms: None,
        }
    }

    fn set(columns: usize, affected: Option<u64>) -> SetStatus {
        SetStatus {
            columns: (0..columns)
                .map(|i| {
                    treasury_core::exec::Column::new(
                        format!("c{i}"),
                        "int",
                        treasury_core::exec::ValueKind::Integer,
                    )
                })
                .collect(),
            rows: 0,
            complete: true,
            limited: false,
            affected,
            exported_rest: false,
        }
    }

    #[test]
    fn result_tabs_name_each_statement_of_a_script() {
        let mut m = HashMap::new();
        m.insert(1, status(vec![set(2, None), set(1, None)], true));
        assert_eq!(
            tabs_of(&[1], &m)
                .into_iter()
                .map(|t| t.2)
                .collect::<Vec<_>>(),
            ["Result 1", "Result 2"]
        );
        m.insert(2, status(vec![set(0, Some(3))], true));
        m.insert(3, status(vec![set(2, None)], true));
        m.insert(4, status(vec![], false));
        assert_eq!(
            tabs_of(&[2, 3, 4], &m),
            [
                (0, 0, "1 · 3 rows changed".to_owned()),
                (1, 0, "2 · Result".to_owned()),
                (2, 0, "3 · Running…".to_owned()),
            ]
        );
    }

    #[test]
    fn a_shift_click_selects_the_rectangle_between() {
        assert_eq!(rectangle((5, 3), (2, 1)), ((2, 5), (1, 3)));
        assert_eq!(rectangle((1, 0), (1, 0)), ((1, 1), (0, 0)));
    }

    #[test]
    fn new_rows_show_the_last_value_typed() {
        let row = vec![(1, Some("a".into())), (2, None), (1, Some("b".into()))];
        assert_eq!(new_value(&row, 1), Some(Some("b".into())));
        assert_eq!(new_value(&row, 2), Some(None));
        assert_eq!(new_value(&row, 0), None);
    }

    #[test]
    fn changes_count_cells_and_deleted_rows_once() {
        let e = RowEdits {
            cells: vec![
                cell(1, 0, Some("a")),
                cell(1, 0, Some("b")),
                cell(3, 0, Some("c")),
            ],
            deletes: vec![3, 4, 4],
            inserts: vec![],
            expire: None,
        };
        // Row 1's cell, and rows 3 and 4 (row 3's cell goes with it).
        assert_eq!(change_count(&e), 3);
    }

    #[test]
    fn the_footer_says_how_long_a_finished_statement_took() {
        let mut rows = set(2, None);
        rows.rows = 1_200;
        rows.complete = true;
        assert_eq!(
            foot_text(Some(&rows), true, Some(42)).as_deref(),
            Some("1,200 rows in 42 ms")
        );
        assert_eq!(
            foot_text(Some(&rows), true, None).as_deref(),
            Some("1,200 rows")
        );
        rows.complete = false;
        // Still being read: no time yet.
        assert_eq!(
            foot_text(Some(&rows), false, Some(42)).as_deref(),
            Some("1,200+ rows, more as you scroll")
        );
        let changed = set(0, Some(3));
        assert_eq!(
            foot_text(Some(&changed), true, Some(1_500)).as_deref(),
            Some("Took 1.5 s")
        );
        assert_eq!(foot_text(None, false, None), None);
    }

    #[test]
    fn selection_figures_read_briefly() {
        let s = SelectionStats {
            cells: 4,
            values: 3,
            distinct: 3,
            numbers: 3,
            sum: Some("1,234.5".into()),
            average: Some("411.5".into()),
            min: Some("1".into()),
            max: Some("1,000".into()),
            approximate: true,
            cut: false,
        };
        assert_eq!(
            stats_text(&s),
            "4 cells · sum about 1,234.5 · avg about 411.5 · min 1 · max 1,000"
        );
        assert!(stats_detail(&s).contains("rounded"));
        let text = SelectionStats {
            cells: 2,
            values: 2,
            distinct: 1,
            cut: true,
            ..SelectionStats::default()
        };
        assert_eq!(
            stats_text(&text),
            "2 cells · 1 distinct · of the first rows"
        );
    }
}
