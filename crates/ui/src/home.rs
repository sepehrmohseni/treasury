//! What the workspace shows with no connection open: the two ways to start on the first run,
//! and afterwards the shortcuts that get anywhere from here.

use crate::ipc;
use crate::sidebar::{add_connection, import_connections};
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use treasury_ipc::Setting;

/// Saves setting `key`; if that fails, the status bar says so.
pub fn set_setting(key: Setting, value: serde_json::Value) {
    leptos::task::spawn_local(async move {
        if let Err(e) = ipc::call::<_, ()>(
            "set_setting",
            &serde_json::json!({ "key": key, "value": value }),
        )
        .await
        {
            ui().notice
                .set(Some(format!("Treasury could not save the setting: {e}")));
        }
    });
}

/// Setting `key` as saved, or `None` when it was never saved or cannot be read.
pub async fn setting(key: Setting) -> Option<serde_json::Value> {
    ipc::call::<_, Option<serde_json::Value>>("setting", &serde_json::json!({ "key": key }))
        .await
        .ok()
        .flatten()
}

#[component]
pub fn Home() -> impl IntoView {
    let state = ui();
    let first_run = move || state.connections.with(Vec::is_empty);
    let shortcut = |label: &'static str, keys: &'static str, class: &'static str, run: fn()| {
        view! {
            <li>
                <button class=format!("home-link {class}") on:click=move |_| run()>{label}</button>
                <kbd>{keys}</kbd>
            </li>
        }
    };
    view! {
        <main class="home-pane">
            <Show when=first_run fallback=move || view! {
                <div class="home">
                    <h1>"Open a connection"</h1>
                    <p>"Click a connection on the left to open it. Its databases, schemas and tables open under it, and a SQL editor opens here."</p>
                    <ul class="home-keys">
                        {shortcut("New connection", "Ctrl+Shift+N", "h-new", add_connection)}
                        {shortcut("Go to anything", "Ctrl+K", "h-goto", || ui().dialog.set(Dialog::Palette))}
                        {shortcut("Keyboard shortcuts", "F1", "h-keys", || ui().dialog.set(Dialog::Shortcuts))}
                        {shortcut("Menu bar", "F10", "h-menu", crate::menubar::focus_bar)}
                    </ul>
                </div>
            }>
                <div class="home first-run">
                    <img src="icon.svg" alt="" class="home-mark" />
                    <h1>"Connect to a database"</h1>
                    <p>"Treasury opens PostgreSQL, MySQL, MariaDB, SQL Server, MongoDB, Redis and Valkey. Passwords go to your system keychain, never to a settings file."</p>
                    <div class="actions">
                        <button class="btn primary" on:click=move |_| add_connection()>"Add connection"</button>
                        <button class="btn" on:click=move |_| import_connections()>"Import connections"</button>
                    </div>
                </div>
            </Show>
        </main>
    }
}
