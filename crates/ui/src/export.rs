//! Export data, from the navigator: every row of a table, view or collection streamed to a file
//! without opening it first. The runtime reviews the read like a statement typed in the editor
//! and runs it without the row limit.

use crate::ipc;
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use treasury_core::config::ConnectionId;
use treasury_core::schema::ObjectNode;
use treasury_ipc::{ExportFormat, ExportView};

/// A file name for the rows of `name`: characters some systems refuse in file names become `_`.
pub fn file_name(name: &str, format: ExportFormat) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let stem = stem.trim().trim_matches('.');
    let stem = if stem.is_empty() { "export" } else { stem };
    format!("{stem}.{}", format.extension())
}

#[component]
pub fn ExportDialog(connection: ConnectionId, node: ObjectNode) -> impl IntoView {
    let state = ui();
    let format = RwSignal::new(ExportFormat::Csv);
    let statement = state.connections.with_untracked(|list| {
        list.iter()
            .find(|c| c.config.id == connection)
            .and_then(|c| crate::editor::browse_statement(&c.config, &node))
    });
    let name = node.name.clone();
    let start = {
        let (name, statement) = (name.clone(), statement.clone());
        move |_| {
            let Some(statement) = statement.clone() else {
                return;
            };
            let (connection, name, f) = (connection.clone(), name.clone(), format.get_untracked());
            state.dialog.set(Dialog::None);
            leptos::task::spawn_local(async move {
                let Some(path) = ipc::save_file("Export data", &file_name(&name, f)).await else {
                    return;
                };
                state
                    .notice
                    .set(Some(format!("Exporting the rows of {name}…")));
                let done = ipc::call::<_, ExportView>(
                    "export_query",
                    &serde_json::json!({
                        "id": connection, "statement": statement, "path": path, "format": f,
                    }),
                )
                .await;
                state.notice.set(Some(match done {
                    Ok(r) => format!(
                        "Exported {} rows of {name} to {}",
                        crate::grid::thousands(r.rows),
                        r.path.display()
                    ),
                    Err(e) => e.to_string(),
                }));
            });
        }
    };
    view! {
        <div class="backdrop">
            <div class="dialog export" role="dialog" aria-modal="true" aria-labelledby="ex-title"
                on:keydown=move |ev| if ev.key() == "Escape" { state.dialog.set(Dialog::None) }>
                <header id="ex-title">{format!("Export data: {name}")}</header>
                <div class="body">
                    <div class="segmented" role="group" aria-label="File format">
                        {ExportFormat::ALL.into_iter().map(|f| view! {
                            <button class=format!("ex-{}", f.extension())
                                class:on=move || format.get() == f aria-pressed=move || (format.get() == f).to_string()
                                on:click=move |_| format.set(f)>{f.label()}</button>
                        }).collect_view()}
                    </div>
                    <p class="detail">"Every row is read and written to the file as it arrives, without the row limit. The status bar says when the file is complete."</p>
                    {move || (format.get() == ExportFormat::Xlsx).then(|| view! {
                        <p class="detail">"An Excel sheet holds 1,048,575 rows; more go on in the next sheet."</p>
                    })}
                    {statement.is_none().then(|| view! {
                        <p class="message error">"The rows of this object cannot be read."</p>
                    })}
                </div>
                <footer>
                    <button class="btn" on:click=move |_| state.dialog.set(Dialog::None)>"Cancel"</button>
                    <button class="btn primary ex-start" disabled=statement.is_none() on:click=start>"Export…"</button>
                </footer>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_hold_no_path() {
        assert_eq!(file_name("orders", ExportFormat::Xlsx), "orders.xlsx");
        assert_eq!(file_name("a/b:c", ExportFormat::Csv), "a_b_c.csv");
        assert_eq!(file_name("..", ExportFormat::Json), "export.json");
        assert_eq!(file_name(" sales ", ExportFormat::Parquet), "sales.parquet");
    }
}
