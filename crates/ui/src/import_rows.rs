//! Import rows, from the navigator: a CSV, TSV or spreadsheet file read into a table in three
//! steps. Source: the file and how to read it, with its first rows. Columns: which table column
//! each file column goes into, and the values that do not fit. Review: the statements the rows
//! become, then the import, with its progress and Stop. The runtime reads and checks the file;
//! nothing is written before Import.

use crate::ipc;
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use std::time::Duration;
use treasury_core::config::ConnectionId;
use treasury_core::schema::ObjectNode;
use treasury_ipc::{ImportProgress, RowImport, RowImportPreview};

/// The steps, as the dialog names them.
const STEPS: [&str; 3] = ["Source", "Columns", "Review"];

/// The delimiters offered, with their names.
const DELIMITERS: [(char, &str); 4] = [
    (',', "Comma"),
    (';', "Semicolon"),
    ('\t', "Tab"),
    ('|', "Vertical bar"),
];

fn delimiter_name(c: char) -> String {
    DELIMITERS
        .iter()
        .find(|(d, _)| *d == c)
        .map_or_else(|| format!("“{c}”"), |(_, n)| (*n).to_owned())
}

fn rows_text(n: u64) -> String {
    match n {
        1 => "1 row".to_owned(),
        n => format!("{} rows", crate::grid::thousands(n)),
    }
}

/// Asks how far the import on `connection` is until `importing` turns off, or the dialog that
/// owns the signals is closed.
fn follow(
    connection: ConnectionId,
    importing: RwSignal<bool>,
    progress: RwSignal<Option<ImportProgress>>,
) {
    set_timeout(
        move || {
            if importing.try_get_untracked() != Some(true) {
                return;
            }
            leptos::task::spawn_local(async move {
                if let Ok(p) = ipc::call::<_, Option<ImportProgress>>(
                    "import_rows_progress",
                    &serde_json::json!({ "id": connection }),
                )
                .await
                    && p.is_some()
                    && importing.try_get_untracked() == Some(true)
                {
                    progress.try_set(p);
                }
                follow(connection, importing, progress);
            });
        },
        Duration::from_millis(250),
    );
}

#[component]
pub fn ImportRowsDialog(connection: ConnectionId, node: ObjectNode) -> impl IntoView {
    let state = ui();
    let step = RwSignal::new(0usize);
    let request = RwSignal::new(RowImport::new(String::new()));
    let preview = RwSignal::new(None::<RowImportPreview>);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(false);
    let importing = RwSignal::new(false);
    let progress = RwSignal::new(None::<ImportProgress>);
    let name = node.name.clone();
    let path = node.path.clone();

    // Reads the file again with the current choices.
    let load = {
        let (connection, path) = (connection.clone(), path.clone());
        move || {
            let Some(req) = request.try_get_untracked() else {
                return;
            };
            if req.path.trim().is_empty() {
                preview.set(None);
                return;
            }
            loading.set(true);
            error.set(None);
            let (connection, path) = (connection.clone(), path.clone());
            leptos::task::spawn_local(async move {
                let got = ipc::call::<_, RowImportPreview>(
                    "import_rows_preview",
                    &serde_json::json!({ "id": connection, "path": path, "request": req }),
                )
                .await;
                // The dialog was closed, or a newer choice was made, while this one was read.
                if request.try_with_untracked(|r| *r != req) != Some(false) {
                    return;
                }
                loading.try_set(false);
                match got {
                    Ok(p) => {
                        preview.try_set(Some(p));
                    }
                    Err(e) => {
                        preview.try_set(None);
                        error.try_set(Some(e.to_string()));
                    }
                }
            });
        }
    };
    // A new file, sheet or way of reading it: its columns are matched by name again.
    let reread = {
        let load = load.clone();
        move |change: &dyn Fn(&mut RowImport)| {
            let changed = request.try_update(|r| {
                change(r);
                r.mapping = None;
            });
            if changed.is_some() {
                load();
            }
        }
    };
    let choose = {
        let reread = reread.clone();
        move |_| {
            let reread = reread.clone();
            leptos::task::spawn_local(async move {
                if let Some(p) = ipc::pick_file("Import rows from a file").await {
                    reread(&|r: &mut RowImport| {
                        r.path.clone_from(&p);
                        r.sheet = None;
                        r.delimiter = None;
                    });
                }
            });
        }
    };
    let map_column = {
        let load = load.clone();
        move |file_column: usize, target: Option<String>| {
            let Some(p) = preview.get_untracked() else {
                return;
            };
            let mut mapping = p.mapping.clone();
            mapping.resize(p.file_columns.len(), None);
            // A table column takes one file column: the one chosen last.
            if target.is_some() {
                for m in &mut mapping {
                    if *m == target {
                        *m = None;
                    }
                }
            }
            mapping[file_column] = target;
            request.update(|r| r.mapping = Some(mapping));
            load();
        }
    };
    let start = {
        let (connection, path, name) = (connection.clone(), path.clone(), name.clone());
        move |_| {
            let req = request.get_untracked();
            let waits = preview.with_untracked(|p| p.as_ref().is_some_and(|p| p.waits));
            importing.set(true);
            progress.set(None);
            error.set(None);
            follow(connection.clone(), importing, progress);
            let (connection, path, name) = (connection.clone(), path.clone(), name.clone());
            leptos::task::spawn_local(async move {
                let done = ipc::call::<_, u64>(
                    "import_rows",
                    &serde_json::json!({ "id": connection, "path": path, "request": req }),
                )
                .await;
                importing.try_set(false);
                crate::tx::refresh(connection.clone());
                match done {
                    Ok(n) => {
                        let mut text = format!("Imported {} into {name}.", rows_text(n));
                        if waits {
                            text.push_str(" The rows wait for Commit.");
                        }
                        state.notice.set(Some(text));
                        state.dialog.set(Dialog::None);
                    }
                    Err(e) => {
                        error.try_set(Some(e.to_string()));
                    }
                }
            });
        }
    };
    let stop = {
        let connection = connection.clone();
        move |_| {
            let connection = connection.clone();
            leptos::task::spawn_local(async move {
                let _ = ipc::call::<_, ()>(
                    "import_rows_cancel",
                    &serde_json::json!({ "id": connection }),
                )
                .await;
            });
        }
    };
    let close = move || {
        if !importing.get_untracked() {
            state.dialog.set(Dialog::None);
        }
    };

    // What keeps each step from going on.
    let blocked = move || -> Option<&'static str> {
        if loading.get() {
            return Some("Reading the file…");
        }
        let Some(p) = preview.get() else {
            return Some("Choose a file to read.");
        };
        if p.rows == 0 {
            return Some("The file holds no rows to import.");
        }
        if step.get() >= 1 && !p.problems.is_empty() {
            return Some("Leave out the columns whose values do not fit, or fix the file.");
        }
        None
    };

    let source = {
        let reread_path = reread.clone();
        let reread_sheet = reread.clone();
        let reread_delimiter = reread.clone();
        let reread_header = reread.clone();
        let load_empty = load.clone();
        view! {
            <div class="field">
                <label for="ir-path">"File"</label>
                <div class="ir-file">
                    <input id="ir-path" type="text" spellcheck="false" placeholder="CSV, TSV, Excel or OpenDocument file"
                        prop:value=move || request.with(|r| r.path.clone())
                        on:change=move |ev| {
                            let p = event_target_value(&ev);
                            reread_path(&|r: &mut RowImport| {
                                r.path.clone_from(&p);
                                r.sheet = None;
                                r.delimiter = None;
                            });
                        } />
                    <button type="button" class="btn ir-choose" on:click=choose>"Choose…"</button>
                </div>
            </div>
            {move || preview.get().filter(|p| p.workbook).map(|p| {
                let reread = reread_sheet.clone();
                view! {
                    <div class="field">
                        <label for="ir-sheet">"Sheet"</label>
                        <select id="ir-sheet" on:change=move |ev| {
                            let s = event_target_value(&ev);
                            reread(&|r: &mut RowImport| r.sheet = Some(s.clone()));
                        }>
                            {p.sheets.iter().map(|s| view! {
                                <option value=s.clone() selected={p.sheet.as_ref() == Some(s)}>{s.clone()}</option>
                            }).collect_view()}
                        </select>
                    </div>
                }
            })}
            {move || preview.get().filter(|p| !p.workbook).map(|p| {
                let reread = reread_delimiter.clone();
                let chosen = request.with_untracked(|r| r.delimiter);
                let found = p.delimiter.map(delimiter_name).unwrap_or_default();
                view! {
                    <div class="field">
                        <label for="ir-delimiter">"Delimiter"</label>
                        <select id="ir-delimiter" on:change=move |ev| {
                            let v = event_target_value(&ev);
                            reread(&|r: &mut RowImport| r.delimiter = v.chars().next());
                        }>
                            <option value="" selected={chosen.is_none()}>{format!("Found in the file: {found}")}</option>
                            {DELIMITERS.iter().map(|(d, n)| view! {
                                <option value=d.to_string() selected={chosen == Some(*d)}>{*n}</option>
                            }).collect_view()}
                        </select>
                    </div>
                    {p.encoding.clone().map(|e| view! {
                        <div class="field"><label>"Encoding"</label><span class="ir-encoding">{e}</span></div>
                    })}
                }
            })}
            <div class="field">
                <span></span>
                <label><input id="ir-header" type="checkbox" prop:checked=move || request.with(|r| r.header)
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        reread_header(&|r: &mut RowImport| r.header = on);
                    } />"The first row names the columns"</label>
            </div>
            <div class="field">
                <span></span>
                <label><input id="ir-empty-null" type="checkbox" prop:checked=move || request.with(|r| r.empty_is_null)
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        request.update(|r| r.empty_is_null = on);
                        load_empty();
                    } />"Empty cells are NULL"</label>
            </div>
            {move || preview.get().map(|p| view! {
                <p class="detail ir-count">{format!(
                    "{} to import. The first {} are shown.",
                    rows_text(p.rows),
                    p.sample.len()
                )}</p>
                <div class="ir-sample">
                    <table>
                        <thead><tr>{p.file_columns.iter().map(|c| view! { <th>{c.clone()}</th> }).collect_view()}</tr></thead>
                        <tbody>
                            {p.sample.iter().map(|row| view! {
                                <tr>{(0..p.file_columns.len()).map(|i| match row.get(i).cloned().flatten() {
                                    Some(t) => view! { <td>{t}</td> }.into_any(),
                                    None => view! { <td class="null">"empty"</td> }.into_any(),
                                }).collect_view()}</tr>
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
            })}
        }
    };

    let columns = move || {
        preview.get().map(|p| {
            let map_column = map_column.clone();
            view! {
                <p class="detail">{format!(
                    "Each column of the file goes into the column of {} chosen for it, or is left out. Columns with the same name were matched.",
                    p.table
                )}</p>
                <table class="ir-mapping">
                    <thead><tr><th>"File column"</th><th>"First value"</th><th>"Table column"</th></tr></thead>
                    <tbody>
                        {p.file_columns.iter().enumerate().map(|(i, c)| {
                            let current = p.mapping.get(i).cloned().flatten();
                            let first = p.sample.first().and_then(|r| r.get(i).cloned().flatten());
                            let map_column = map_column.clone();
                            view! {
                                <tr>
                                    <td>{c.clone()}</td>
                                    <td class="ir-first">{first.unwrap_or_default()}</td>
                                    <td>
                                        <select class="ir-target" aria-label=format!("Table column for {c}")
                                            on:change=move |ev| {
                                                let v = event_target_value(&ev);
                                                map_column(i, (!v.is_empty()).then_some(v));
                                            }>
                                            <option value="" selected={current.is_none()}>"Leave out"</option>
                                            {p.columns.iter().map(|t| view! {
                                                <option value=t.name.clone() selected={current.as_ref() == Some(&t.name)}>
                                                    {format!("{} ({})", t.name, t.type_name)}
                                                </option>
                                            }).collect_view()}
                                        </select>
                                    </td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table>
                {(!p.problems.is_empty()).then(|| view! {
                    <div class="note danger ir-problems" role="alert">
                        {match p.bad_rows {
                            0 => None,
                            n => Some(view! { <strong>{format!(
                                "{} {} values that do not fit their column:",
                                crate::grid::thousands(n),
                                if n == 1 { "row holds" } else { "rows hold" }
                            )}</strong> }),
                        }}
                        <ul>{p.problems.iter().map(|m| view! { <li>{m.clone()}</li> }).collect_view()}</ul>
                    </div>
                })}
            }
        })
    };

    let review = move || {
        preview.get().map(|p| {
            let rows = p.rows;
            let more = p.rows.saturating_sub(p.statements.len() as u64);
            let mut text = p.statements.join("\n");
            if more > 0 {
                text.push_str(&format!("\n-- and {} more", rows_text(more)));
            }
            view! {
                <p class="detail">{format!(
                    "{} go into {} in one transaction: all of them, or none.",
                    rows_text(p.rows),
                    p.table
                )}</p>
                {p.waits.then(|| view! {
                    <p class="note warn">"A transaction is open on this connection. The rows join it and wait for Commit."</p>
                })}
                <pre class="statements ir-statements">{text}</pre>
                {move || importing.get().then(|| {
                    let (done, total) = progress.get().map_or((0, rows), |g| (g.done, g.total));
                    view! {
                        <div class="ir-progress" role="status">
                            <progress max=total.to_string() value=done.to_string()></progress>
                            <span>{format!("Imported {} of {}", crate::grid::thousands(done), rows_text(total))}</span>
                        </div>
                    }
                })}
            }
        })
    };

    view! {
        <div class="backdrop">
            <div class="dialog wide import-rows" role="dialog" aria-modal="true" aria-labelledby="ir-title"
                on:keydown=move |ev| if ev.key() == "Escape" { close() }>
                <header id="ir-title">{format!("Import rows into {name}")}</header>
                <ol class="ir-steps">
                    {STEPS.iter().enumerate().map(|(i, s)| view! {
                        <li class:on=move || step.get() == i class:done={move || step.get() > i}>{*s}</li>
                    }).collect_view()}
                </ol>
                <div class="body">
                    <div class="ir-page" style:display=move || if step.get() == 0 { "contents" } else { "none" }>{source}</div>
                    {move || if step.get() == 1 { columns() } else { None }}
                    {move || if step.get() == 2 { review() } else { None }}
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <footer>
                    <span class="detail ir-blocked">{move || blocked().unwrap_or_default()}</span>
                    {move || if importing.get() {
                        view! { <button class="btn ir-stop" on:click=stop.clone()>"Stop"</button> }.into_any()
                    } else {
                        view! { <button class="btn" on:click=move |_| close()>"Cancel"</button> }.into_any()
                    }}
                    <button class="btn ir-back" disabled=move || step.get() == 0 || importing.get()
                        on:click=move |_| step.update(|s| *s = s.saturating_sub(1))>"Back"</button>
                    {move || if step.get() < 2 {
                        view! {
                            <button class="btn primary ir-next" disabled=move || blocked().is_some()
                                on:click=move |_| step.update(|s| *s += 1)>"Next"</button>
                        }.into_any()
                    } else {
                        let rows = preview.with(|p| p.as_ref().map_or(0, |p| p.rows));
                        view! {
                            <button class="btn primary ir-import" disabled=move || blocked().is_some() || importing.get()
                                on:click=start.clone()>{format!("Import {}", rows_text(rows))}</button>
                        }.into_any()
                    }}
                </footer>
            </div>
        </div>
    }
}
