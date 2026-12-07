//! What the menu bar, the toolbar and the command palette do. Each action lives here once, so
//! the three always do the same thing, and each says when it can be used.

use crate::ipc;
use crate::sidebar::{Link, link_of};
use crate::state::{Dialog, EditorCommand, SideView, ui};
use leptos::prelude::*;
use treasury_core::config::{ConnectionConfig, ConnectionId, Environment};
use treasury_core::tx::TxStatus;
use treasury_ipc::{LiveView, Setting, TxView};

/// The connection the toolbar and the Database menu act on: the one selected in the navigator,
/// or else the active one.
pub fn target() -> Option<ConnectionId> {
    let state = ui();
    state
        .selected
        .get()
        .map(|(c, _)| c)
        .or_else(|| state.active.get())
}

fn config_of(id: &ConnectionId) -> Option<ConnectionConfig> {
    ui().connections.with(|list| {
        list.iter()
            .find(|c| &c.config.id == id)
            .map(|c| c.config.clone())
    })
}

fn live_of(id: &ConnectionId) -> Option<LiveView> {
    ui().live.with(|m| m.get(id).cloned())
}

/// The active connection, when it is open.
fn active_live() -> Option<(ConnectionId, LiveView)> {
    let id = ui().active.get()?;
    let live = live_of(&id)?;
    Some((id, live))
}

/// A SQL editor tab is shown, so the SQL Editor actions have something to work on.
pub fn sql_tab_shown() -> bool {
    let state = ui();
    state.current().is_some() && state.current_object().is_none()
}

/// Asks the shown SQL editor to do `command`.
pub fn editor(command: EditorCommand) {
    ui().command.set(Some(command));
}

pub fn can_open_editor() -> bool {
    ui().active.get().is_some()
}

/// A new SQL editor tab on the active connection.
pub fn new_sql_editor() {
    if can_open_editor() {
        crate::tabs::new_tab();
    }
}

/// Closes the shown tab, asking first when it holds unsaved text.
pub fn close_tab() {
    if let Some(id) = ui().current_untracked() {
        crate::tabs::request_close(id);
    }
}

pub fn can_connect() -> bool {
    target().is_some_and(|id| matches!(link_of(&id), Link::Closed | Link::Failed))
}

pub fn connect() {
    if let Some(id) = target() {
        crate::sidebar::open(id);
    }
}

pub fn is_open() -> bool {
    target().is_some_and(|id| link_of(&id) == Link::Open)
}

pub fn disconnect() {
    if let Some(id) = target().filter(|id| link_of(id) == Link::Open) {
        crate::navigator::disconnect(id);
    }
}

/// Reads the target connection's objects again.
pub fn refresh() {
    if let Some(id) = target().filter(|id| link_of(id) == Link::Open) {
        crate::navigator::refresh(&id);
    }
}

pub fn can_edit_connection() -> bool {
    target().is_some()
}

pub fn edit_connection() {
    if let Some(c) = target().and_then(|id| config_of(&id)) {
        ui().dialog.set(Dialog::Connection(Box::new(c)));
    }
}

pub fn can_show_overview() -> bool {
    target()
        .and_then(|id| live_of(&id))
        .is_some_and(|l| l.capabilities.health)
}

pub fn show_overview() {
    if let Some(id) = target().filter(|_| can_show_overview()) {
        ui().dialog.set(Dialog::Overview(id));
    }
}

/// The active connection's transaction, when it can have one.
pub fn transaction() -> Option<(ConnectionId, TxView)> {
    let (id, live) = active_live()?;
    live.capabilities
        .transactions
        .then_some((id, live.transaction))
}

pub fn can_commit() -> bool {
    transaction().is_some_and(|(_, v)| v.status == TxStatus::Open)
}

pub fn commit() {
    if let Some((id, _)) = transaction().filter(|_| can_commit()) {
        crate::tx::commit(id);
    }
}

pub fn can_roll_back() -> bool {
    transaction().is_some_and(|(_, v)| v.status != TxStatus::Idle)
}

pub fn roll_back() {
    if let Some((id, _)) = transaction().filter(|_| can_roll_back()) {
        crate::tx::rollback(id);
    }
}

pub fn manual_commit() -> bool {
    transaction().is_some_and(|(_, v)| v.manual)
}

pub fn toggle_manual_commit() {
    if let Some((id, v)) = transaction() {
        crate::tx::set_manual(id, !v.manual);
    }
}

/// Writes can be locked and unlocked on the active connection: it opens read-only, or it is a
/// production connection.
pub fn can_lock_writes() -> bool {
    let state = ui();
    active_live().is_some()
        && state
            .active_config()
            .is_some_and(|c| c.read_only || c.environment == Environment::Production)
}

pub fn read_only() -> bool {
    active_live().is_some_and(|(_, l)| l.read_only)
}

/// Unlocks writes on the active connection for a while, or locks them again.
pub fn toggle_writes() {
    let state = ui();
    let Some((id, live)) = active_live().filter(|_| can_lock_writes()) else {
        return;
    };
    let cmd = if live.read_only {
        "unlock_writes"
    } else {
        "lock_writes"
    };
    leptos::task::spawn_local(async move {
        match ipc::call::<_, LiveView>(cmd, &serde_json::json!({ "id": id })).await {
            Ok(l) => state.live.update(|m| {
                m.insert(id, l);
            }),
            Err(e) => state.notice.set(Some(e.to_string())),
        }
    });
}

pub fn toggle_limit() {
    ui().limit.update(|l| *l = !*l);
}

pub fn show_side(view: SideView) {
    ui().side_view.set(view);
}

/// Shows or hides system schemas and databases in the navigator, and remembers the choice.
pub fn toggle_system_objects() {
    let state = ui();
    let show = !state.show_system.get_untracked();
    state.show_system.set(show);
    crate::home::set_setting(Setting::SystemObjects, serde_json::Value::Bool(show));
}

/// The theme chosen: "light", "dark" or "system".
pub fn theme() -> String {
    document()
        .document_element()
        .and_then(|r| r.get_attribute("data-theme"))
        .unwrap_or_else(|| "system".to_owned())
}

pub fn set_theme(theme: &'static str) {
    crate::dialogs::apply_theme(theme);
    crate::home::set_setting(Setting::Theme, serde_json::Value::String(theme.to_owned()));
}

/// Asks GitHub for a newer release now, and says what it found.
pub fn check_for_update() {
    let state = ui();
    state
        .notice
        .set(Some("Looking for a newer release…".to_owned()));
    leptos::task::spawn_local(async move {
        match crate::app::check_for_update().await {
            Ok(Some(u)) => {
                state.notice.set(None);
                state.update.set(Some(u));
            }
            Ok(None) => state
                .notice
                .set(Some("This is the newest release of Treasury.".to_owned())),
            Err(e) => state.notice.set(Some(e)),
        }
    });
}

/// Opens the project page in the browser.
pub fn open_site() {
    leptos::task::spawn_local(async move {
        if let Err(e) = ipc::call::<_, ()>(
            "open_link",
            &serde_json::json!({ "link": treasury_ipc::Link::Site }),
        )
        .await
        {
            ui().notice.set(Some(e.to_string()));
        }
    });
}
