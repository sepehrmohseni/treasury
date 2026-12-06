//! Generate SQL: a table's SELECT, INSERT, UPDATE and DELETE, written from its columns, to copy
//! or to open in a SQL editor. The values are left as `?`, so a template changes nothing until
//! they are filled in.

use crate::ipc;
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use treasury_core::config::ConnectionId;
use treasury_core::schema::{ObjectDetails, ObjectNode};
use treasury_sql::generate::{Template, template};

#[component]
pub fn GenerateDialog(connection: ConnectionId, node: ObjectNode) -> impl IntoView {
    let state = ui();
    let kind = RwSignal::new(Template::Select);
    let details = RwSignal::new(None::<Result<ObjectDetails, String>>);
    {
        let args = serde_json::json!({ "id": connection, "path": node.path });
        leptos::task::spawn_local(async move {
            let got = ipc::call::<_, ObjectDetails>("details", &args)
                .await
                .map_err(|e| e.to_string());
            details.set(Some(got));
        });
    }
    let config = state.connections.with_untracked(|list| {
        list.iter()
            .find(|c| c.config.id == connection)
            .map(|c| c.config.clone())
    });
    let dialect = config
        .as_ref()
        .and_then(|c| crate::editor::dialect_of(c.engine));
    let table = config
        .as_ref()
        .and_then(|c| crate::editor::sql_table(c, &node));
    // The statement, or why there is none; empty while the columns are being read.
    let text = Memo::new(move |_| -> Result<String, String> {
        let (Some(d), Some(table)) = (dialect, table.clone()) else {
            return Err("This connection does not use SQL.".into());
        };
        let found = details.get();
        let d_ = match found.as_ref() {
            None => return Err(String::new()),
            Some(Err(e)) => return Err(e.clone()),
            Some(Ok(d_)) => d_,
        };
        let columns: Vec<String> = d_.columns.iter().map(|c| c.name.clone()).collect();
        let key: Vec<String> = d_.primary_key().into_iter().map(str::to_owned).collect();
        template(d, &table, &columns, &key, kind.get()).ok_or_else(|| {
            "Treasury could not read the columns, so it can only write a SELECT.".to_owned()
        })
    });
    let name = node.name.clone();
    let copy = move |_| {
        let Ok(t) = text.get_untracked() else {
            return;
        };
        leptos::task::spawn_local(async move {
            state.notice.set(Some(if ipc::to_clipboard(&t).await {
                "Copied the statement.".to_owned()
            } else {
                "The clipboard refused the text.".to_owned()
            }));
        });
    };
    let to_editor = {
        let (connection, name) = (connection.clone(), name.clone());
        move |_| {
            let Ok(t) = text.get_untracked() else {
                return;
            };
            let (connection, title) = (
                connection.clone(),
                format!("{} {name}", kind.get_untracked().label()),
            );
            state.dialog.set(Dialog::None);
            state.active.set(Some(connection.clone()));
            leptos::task::spawn_local(async move {
                crate::tabs::open(connection, title, t, None).await;
            });
        }
    };
    view! {
        <div class="backdrop">
            <div class="dialog wide generate" role="dialog" aria-modal="true" aria-labelledby="gen-title"
                on:keydown=move |ev| if ev.key() == "Escape" { state.dialog.set(Dialog::None) }>
                <header id="gen-title">{format!("Generate SQL: {name}")}</header>
                <div class="body">
                    <div class="segmented" role="tablist" aria-label="Statement">
                        {Template::ALL.into_iter().map(|t| view! {
                            <button role="tab" class=format!("gen-{}", t.label().to_lowercase())
                                class:on=move || kind.get() == t aria-selected=move || (kind.get() == t).to_string()
                                on:click=move |_| kind.set(t)>{t.label()}</button>
                        }).collect_view()}
                    </div>
                    {move || match text.get() {
                        Ok(t) => view! { <pre class="gen-text">{crate::editor::highlighted(dialect, &t)}</pre> }.into_any(),
                        Err(e) if e.is_empty() => view! { <p class="detail">"Reading the columns…"</p> }.into_any(),
                        Err(e) => view! { <p class="message error">{e}</p> }.into_any(),
                    }}
                    {move || (kind.get() != Template::Select).then(|| view! {
                        <p class="detail">"Put the values where the ? marks are before running it."</p>
                    })}
                </div>
                <footer>
                    <button class="btn gen-copy" on:click=copy disabled=move || text.with(Result::is_err)>"Copy"</button>
                    <button class="btn gen-open" on:click=to_editor disabled=move || text.with(Result::is_err)>"Open in SQL editor"</button>
                    <button class="btn primary" on:click=move |_| state.dialog.set(Dialog::None)>"Close"</button>
                </footer>
            </div>
        </div>
    }
}
