//! The main toolbar under the menu bar: connections, a new SQL editor, the transaction, whether
//! writes are allowed, and the editor's connection and database. Every button is an icon with
//! its name in a tooltip, the way database clients lay them out.

use crate::actions as act;
use crate::icons::{Icon, icon};
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use treasury_core::config::{Engine, Environment};

/// A short mark for each engine, shown before connection names: the icon set has no database
/// logos, and two letters tell engines apart at a glance.
pub fn engine_mark(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "PG",
        Engine::MySql => "My",
        Engine::MariaDb => "Ma",
        Engine::SqlServer => "MS",
        Engine::MongoDb => "Mo",
        Engine::Redis => "Rd",
        Engine::Valkey => "Vk",
        Engine::Cassandra => "Ca",
        Engine::ScyllaDb => "Sc",
        Engine::Snowflake => "Sf",
        Engine::Databricks => "Db",
        Engine::Oracle => "Or",
        Engine::Db2 => "D2",
    }
}

/// The engine's name, for tooltips beside its mark.
pub fn engine_name(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "PostgreSQL",
        Engine::MySql => "MySQL",
        Engine::MariaDb => "MariaDB",
        Engine::SqlServer => "SQL Server",
        Engine::MongoDb => "MongoDB",
        Engine::Redis => "Redis",
        Engine::Valkey => "Valkey",
        Engine::Cassandra => "Cassandra",
        Engine::ScyllaDb => "ScyllaDB",
        Engine::Snowflake => "Snowflake",
        Engine::Databricks => "Databricks",
        Engine::Oracle => "Oracle",
        Engine::Db2 => "Db2",
    }
}

/// An icon button: `label` is its accessible name and, with `keys`, its tooltip.
fn tool(
    class: &'static str,
    i: Icon,
    label: &'static str,
    keys: &'static str,
    enabled: impl Fn() -> bool + Send + Sync + 'static,
    run: impl Fn() + 'static,
) -> impl IntoView {
    let title = if keys.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({keys})")
    };
    view! {
        <button class=format!("tool {class}") aria-label=label title=title
            disabled=move || !enabled() on:click=move |_| run()>
            {icon(i)}
        </button>
    }
}

#[component]
pub fn MainToolbar() -> impl IntoView {
    let state = ui();
    let live = move || {
        state
            .active
            .get()
            .and_then(|id| state.live.with(|m| m.get(&id).cloned()))
    };
    let production = move || {
        state
            .active_config()
            .is_some_and(|c| c.environment == Environment::Production)
    };
    view! {
        <div class="toolbar main-toolbar" role="toolbar" aria-label="Main toolbar">
            <button class="tool tb-new-connection" aria-label="New connection" title="New connection (Ctrl+Shift+N)"
                on:click=move |_| crate::sidebar::add_connection()>
                <span class="icon-stack">{icon(Icon::Database)}<span class="icon-badge">{icon(Icon::Plus)}</span></span>
            </button>
            <span class="tool-sep" role="separator"></span>
            {tool("tb-connect", Icon::Plug, "Connect", "", act::can_connect, act::connect)}
            {tool("tb-disconnect", Icon::Unplug, "Disconnect", "", act::is_open, act::disconnect)}
            {tool("tb-refresh", Icon::Refresh, "Refresh objects", "", act::is_open, act::refresh)}
            <span class="tool-sep" role="separator"></span>
            {tool("tb-new-editor", Icon::FilePlus, "New SQL editor", "Ctrl+]", act::can_open_editor, act::new_sql_editor)}
            {move || (live().is_some() || production()).then(|| view! { <span class="tool-sep" role="separator"></span> })}
            <crate::tx::TxControls />
            {move || production().then(|| view! { <span class="badge production">"Production"</span> })}
            {move || live().map(|l| if l.read_only {
                view! { <span class="badge ro">"Read-only"</span> }.into_any()
            } else {
                view! { <span class="badge rw">{match l.unlocked_secs {
                    Some(s) => format!("Writes unlocked, {} min left", s.div_ceil(60)),
                    None => "Writes allowed".to_owned(),
                }}</span> }.into_any()
            })}
            {move || act::can_lock_writes().then(|| {
                let ro = act::read_only();
                view! {
                    <button class="tool tb-lock" aria-pressed=ro.to_string()
                        aria-label=if ro { "Unlock writes" } else { "Lock writes" }
                        title=if ro { "Unlock writes for a while" } else { "Lock writes again" }
                        on:click=move |_| act::toggle_writes()>
                        {icon(if ro { Icon::Lock } else { Icon::LockOpen })}
                    </button>
                }
            })}
            {move || act::sql_tab_shown().then(|| view! { <span class="tool-sep" role="separator"></span> })}
            <crate::pickers::Pickers />
            <span class="spacer"></span>
            {tool("tb-palette", Icon::Search, "Find anything", "Ctrl+K", || true, move || state.dialog.set(Dialog::Palette))}
            {tool("settings", Icon::Settings, "Settings", "", || true, move || state.dialog.set(Dialog::Settings))}
        </div>
    }
}
