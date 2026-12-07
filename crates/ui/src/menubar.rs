//! The menu bar across the top of the window: File, Edit, Navigate, SQL Editor, Database,
//! Window and Help. Every action of the app is in one of them, with its shortcut beside it.
//! The menus open with a click or with the arrow keys, and a pointer moving across the bar
//! while one is open opens the next.

use crate::actions as act;
use crate::state::{Dialog, EditorCommand, Picker, SideView, ui};
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// One line of a menu.
enum Line {
    Item(Item),
    Separator,
}

struct Item {
    label: &'static str,
    keys: &'static str,
    /// Names the entry for the interface tests.
    class: &'static str,
    enabled: bool,
    /// A setting the entry turns on and off, and whether it is on.
    checked: Option<bool>,
    run: Box<dyn Fn()>,
}

fn item(
    label: &'static str,
    keys: &'static str,
    class: &'static str,
    enabled: bool,
    run: impl Fn() + 'static,
) -> Line {
    Line::Item(Item {
        label,
        keys,
        class,
        enabled,
        checked: None,
        run: Box::new(run),
    })
}

fn check(
    label: &'static str,
    keys: &'static str,
    class: &'static str,
    enabled: bool,
    on: bool,
    run: impl Fn() + 'static,
) -> Line {
    Line::Item(Item {
        label,
        keys,
        class,
        enabled,
        checked: Some(on),
        run: Box::new(run),
    })
}

/// The menus, by title.
const TITLES: [&str; 7] = [
    "File",
    "Edit",
    "Navigate",
    "SQL Editor",
    "Database",
    "Window",
    "Help",
];

/// The lines of menu `index`, as things stand now.
fn lines(index: usize) -> Vec<Line> {
    let state = ui();
    let sql = act::sql_tab_shown();
    let dialog = move |d: fn() -> Dialog| move || state.dialog.set(d());
    match index {
        0 => vec![
            item(
                "New connection…",
                "Ctrl+Shift+N",
                "m-new-connection",
                true,
                crate::sidebar::add_connection,
            ),
            item(
                "Import connections…",
                "",
                "m-import-connections",
                true,
                crate::sidebar::import_connections,
            ),
            Line::Separator,
            item(
                "New SQL editor",
                "Ctrl+]",
                "m-new-editor",
                act::can_open_editor(),
                act::new_sql_editor,
            ),
            item(
                "Save query",
                "Ctrl+S",
                "m-save-query",
                sql,
                crate::tabs::save_current,
            ),
            item(
                "Close tab",
                "Ctrl+W",
                "m-close-tab",
                state.current().is_some(),
                act::close_tab,
            ),
            Line::Separator,
            item(
                "Settings…",
                "",
                "m-settings",
                true,
                dialog(|| Dialog::Settings),
            ),
        ],
        1 => vec![
            item("Format SQL", "Shift+Alt+F", "m-format", sql, || {
                act::editor(EditorCommand::Format)
            }),
            item(
                "Comment or uncomment lines",
                "Ctrl+/",
                "m-comment",
                sql,
                || act::editor(EditorCommand::ToggleComment),
            ),
            Line::Separator,
            item(
                "Find anything…",
                "Ctrl+K",
                "m-palette",
                true,
                dialog(|| Dialog::Palette),
            ),
        ],
        2 => vec![
            item(
                "Go to anything…",
                "Ctrl+K",
                "m-goto",
                true,
                dialog(|| Dialog::Palette),
            ),
            item(
                "Open tabs…",
                "Ctrl+E",
                "m-tabs",
                !state.tabs.with(Vec::is_empty),
                || crate::pickers::toggle(Picker::Tabs),
            ),
            Line::Separator,
            item(
                "Connection of the editor…",
                "Ctrl+9",
                "m-pick-connection",
                sql,
                || crate::pickers::toggle(Picker::Connection),
            ),
            item(
                "Database or schema of the editor…",
                "Ctrl+0",
                "m-pick-scope",
                sql,
                || crate::pickers::toggle(Picker::Scope),
            ),
        ],
        3 => vec![
            item("Execute statement", "Ctrl+Enter", "m-run", sql, || {
                act::editor(EditorCommand::Run)
            }),
            item(
                "Execute script",
                "Shift+Ctrl+Enter",
                "m-run-all",
                sql,
                || act::editor(EditorCommand::RunAll),
            ),
            item(
                "Explain execution plan",
                "Shift+Ctrl+E",
                "m-explain",
                sql,
                || act::editor(EditorCommand::Explain),
            ),
            item("Cancel", "", "m-cancel", state.current().is_some(), || {
                act::editor(EditorCommand::Cancel)
            }),
            Line::Separator,
            item("Format SQL", "Shift+Alt+F", "m-format", sql, || {
                act::editor(EditorCommand::Format)
            }),
            item(
                "Save query",
                "Ctrl+S",
                "m-save-query",
                sql,
                crate::tabs::save_current,
            ),
            Line::Separator,
            check(
                "Limit plain SELECTs",
                "",
                "m-limit",
                true,
                state.limit.get(),
                act::toggle_limit,
            ),
        ],
        4 => vec![
            item(
                "New connection…",
                "Ctrl+Shift+N",
                "m-new-connection",
                true,
                crate::sidebar::add_connection,
            ),
            item(
                "Edit connection…",
                "",
                "m-edit-connection",
                act::can_edit_connection(),
                act::edit_connection,
            ),
            Line::Separator,
            item("Connect", "", "m-connect", act::can_connect(), act::connect),
            item(
                "Disconnect",
                "",
                "m-disconnect",
                act::is_open(),
                act::disconnect,
            ),
            item(
                "Refresh objects",
                "",
                "m-refresh",
                act::is_open(),
                act::refresh,
            ),
            Line::Separator,
            item("Commit", "", "m-commit", act::can_commit(), act::commit),
            item(
                "Roll back",
                "",
                "m-rollback",
                act::can_roll_back(),
                act::roll_back,
            ),
            check(
                "Manual commit",
                "",
                "m-manual",
                act::transaction().is_some(),
                act::manual_commit(),
                act::toggle_manual_commit,
            ),
            check(
                "Read-only",
                "",
                "m-read-only",
                act::can_lock_writes(),
                act::read_only(),
                act::toggle_writes,
            ),
            Line::Separator,
            item(
                "Server overview…",
                "",
                "m-overview",
                act::can_show_overview(),
                act::show_overview,
            ),
        ],
        5 => {
            let side = state.side_view.get();
            let theme = act::theme();
            vec![
                check(
                    "Connections",
                    "",
                    "m-side-connections",
                    true,
                    side == SideView::Connections,
                    || act::show_side(SideView::Connections),
                ),
                check(
                    "Saved queries",
                    "",
                    "m-side-queries",
                    true,
                    side == SideView::Queries,
                    || act::show_side(SideView::Queries),
                ),
                check(
                    "History",
                    "",
                    "m-side-history",
                    true,
                    side == SideView::History,
                    || act::show_side(SideView::History),
                ),
                Line::Separator,
                check(
                    "Show system objects",
                    "",
                    "m-system",
                    true,
                    state.show_system.get(),
                    act::toggle_system_objects,
                ),
                Line::Separator,
                check("Light theme", "", "m-light", true, theme == "light", || {
                    act::set_theme("light")
                }),
                check("Dark theme", "", "m-dark", true, theme == "dark", || {
                    act::set_theme("dark")
                }),
                check(
                    "Theme of the system",
                    "",
                    "m-system-theme",
                    true,
                    theme == "system",
                    || act::set_theme("system"),
                ),
                Line::Separator,
                item(
                    "Settings…",
                    "",
                    "m-settings",
                    true,
                    dialog(|| Dialog::Settings),
                ),
            ]
        }
        _ => vec![
            item(
                "Keyboard shortcuts",
                "F1",
                "m-shortcuts",
                true,
                dialog(|| Dialog::Shortcuts),
            ),
            item("Project page", "", "m-site", true, act::open_site),
            item(
                "Check for updates",
                "",
                "m-update",
                true,
                act::check_for_update,
            ),
            Line::Separator,
            item(
                "About Treasury",
                "",
                "m-about",
                true,
                dialog(|| Dialog::About),
            ),
        ],
    }
}

/// The enabled entries of the open menu.
fn entries() -> Vec<web_sys::HtmlElement> {
    let Ok(list) = document().query_selector_all(".menu-pop button:not(:disabled)") else {
        return Vec::new();
    };
    (0..list.length())
        .filter_map(|i| list.item(i))
        .filter_map(|n| n.dyn_into::<web_sys::HtmlElement>().ok())
        .collect()
}

fn focus_entry(step: i32) {
    let items = entries();
    if items.is_empty() {
        return;
    }
    let active = document().active_element();
    let at = items.iter().position(|e| {
        active
            .as_ref()
            .is_some_and(|a| a == e.unchecked_ref::<web_sys::Element>())
    });
    let n = items.len() as i32;
    let next = match at {
        Some(i) => (i as i32 + step).rem_euclid(n),
        None if step < 0 => n - 1,
        None => 0,
    };
    if let Some(e) = items.get(next as usize) {
        let _ = e.focus();
    }
}

fn focus_title(index: usize) {
    if let Some(e) = document()
        .query_selector(&format!(".menubar .menu-title[data-menu=\"{index}\"]"))
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = e.focus();
    }
}

/// Puts the focus on the menu bar's first title, for F10.
pub fn focus_bar() {
    focus_title(0);
}

/// Opens menu `index` and puts the focus on its first entry.
fn open_with_keys(index: usize) {
    ui().menubar.set(Some(index));
    request_animation_frame(|| focus_entry(1));
}

#[component]
pub fn MenuBar() -> impl IntoView {
    let state = ui();
    let _ = window_event_listener(leptos::ev::mousedown, move |ev| {
        let inside = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|e| e.closest(".menubar").ok().flatten())
            .is_some();
        if !inside && state.menubar.with_untracked(Option::is_some) {
            state.menubar.set(None);
        }
    });
    let count = TITLES.len();
    let keys = move |index: usize| {
        move |ev: web_sys::KeyboardEvent| {
            let open = state.menubar.get_untracked().is_some();
            match ev.key().as_str() {
                "ArrowDown" | "Enter" | " " if !open => {
                    ev.prevent_default();
                    open_with_keys(index);
                }
                "ArrowDown" => {
                    ev.prevent_default();
                    focus_entry(1);
                }
                "ArrowUp" => {
                    ev.prevent_default();
                    if open {
                        focus_entry(-1);
                    } else {
                        state.menubar.set(Some(index));
                        request_animation_frame(|| focus_entry(-1));
                    }
                }
                "ArrowRight" | "ArrowLeft" => {
                    ev.prevent_default();
                    let at = state.menubar.get_untracked().unwrap_or(index);
                    let next = if ev.key() == "ArrowRight" {
                        (at + 1) % count
                    } else {
                        (at + count - 1) % count
                    };
                    if open {
                        open_with_keys(next);
                    }
                    focus_title(next);
                }
                "Escape" if open => {
                    ev.prevent_default();
                    let at = state.menubar.get_untracked().unwrap_or(index);
                    state.menubar.set(None);
                    focus_title(at);
                }
                "Tab" => state.menubar.set(None),
                _ => {}
            }
        }
    };
    view! {
        <nav class="menubar" role="menubar" aria-label="Main menu">
            {TITLES.iter().enumerate().map(|(i, title)| view! {
                <div class="menu-root" on:keydown=keys(i)>
                    <button class="menu-title" role="menuitem" aria-haspopup="menu" data-menu=i.to_string()
                        aria-expanded=move || (state.menubar.get() == Some(i)).to_string()
                        on:mousedown=move |ev| {
                            // A click on the open menu's title closes it; mousedown, so the
                            // listener that closes menus on clicks elsewhere has not run yet.
                            ev.prevent_default();
                            let open = state.menubar.get_untracked() == Some(i);
                            state.menubar.set((!open).then_some(i));
                        }
                        on:mouseenter=move |_| if state.menubar.get_untracked().is_some() { state.menubar.set(Some(i)) }>
                        {*title}
                    </button>
                    {move || (state.menubar.get() == Some(i)).then(|| view! { <MenuList index=i /> })}
                </div>
            }).collect_view()}
        </nav>
    }
}

#[component]
fn MenuList(index: usize) -> impl IntoView {
    let state = ui();
    let title = TITLES.get(index).copied().unwrap_or_default();
    view! {
        <ul class="menu-pop" role="menu" aria-label=title>
            {untrack(|| lines(index)).into_iter().map(|line| match line {
                Line::Separator => view! { <li role="separator" class="menu-sep"></li> }.into_any(),
                Line::Item(it) => {
                    let run = it.run;
                    let role = if it.checked.is_some() { "menuitemcheckbox" } else { "menuitem" };
                    view! {
                        <li role="none">
                            <button role=role class=it.class disabled=!it.enabled
                                aria-checked=it.checked.map(|c| c.to_string())
                                on:mouseenter=|ev| {
                                    if let Some(e) = ev.target().and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) {
                                        let _ = e.focus();
                                    }
                                }
                                on:click=move |_| {
                                    state.menubar.set(None);
                                    run();
                                }>
                                <span class="menu-check">
                                    {it.checked.unwrap_or(false).then(|| crate::icons::icon(crate::icons::Icon::Check))}
                                </span>
                                <span class="menu-label">{it.label}</span>
                                <span class="menu-keys">{it.keys}</span>
                            </button>
                        </li>
                    }.into_any()
                }
            }).collect_view()}
        </ul>
    }
}
