//! The SQL editor's two pickers in the toolbar: the connection the tab runs on (Ctrl+9) and the
//! database or schema its statements run in (Ctrl+0); and beside the tab strip, the list of
//! open tabs (Ctrl+E). Each opens a short list with a filter.

use crate::icons::{Icon, icon};
use crate::ipc;
use crate::state::{Picker, ui};
use crate::tabs;
use leptos::prelude::*;
use treasury_core::config::ConnectionId;
use treasury_core::scope::Scope;
use treasury_ipc::ScopeChoices;
use wasm_bindgen::JsCast;

/// One entry of an open picker.
#[derive(Clone, Debug, PartialEq)]
struct Item {
    label: String,
    detail: String,
    /// The entry in effect now.
    current: bool,
    pick: Pick,
}

#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Connection(ConnectionId),
    Database(String),
    Schema(String),
    Tab(String),
}

/// The SQL tab shown now, if the one shown is a SQL tab.
fn sql_tab() -> Option<crate::state::Tab> {
    let state = ui();
    let id = state.current()?;
    state.tab(&id).filter(|t| t.object.is_none())
}

/// What a tab's scope picker shows: the database, or the database and schema, it works in.
pub fn scope_label(scope: Option<&Scope>) -> String {
    match scope {
        Some(Scope {
            database: Some(d),
            schema: Some(s),
        }) => format!("{d} / {s}"),
        Some(Scope {
            database: Some(d), ..
        }) => d.clone(),
        Some(Scope {
            schema: Some(s), ..
        }) => s.clone(),
        _ => "No database".into(),
    }
}

/// Where the shown tab works: its own choice over its connection's default.
fn effective_scope() -> Option<Scope> {
    let state = ui();
    let tab = sql_tab()?;
    let default = state
        .live
        .with(|m| m.get(&tab.connection).and_then(|l| l.scope.clone()));
    match (default, tab.scope) {
        (Some(d), Some(c)) => Some(d.overlaid(&c)),
        (d, c) => c.or(d),
    }
}

/// Whether tab `id` has a statement still running.
fn running(id: &str) -> bool {
    ui().outputs.with(|m| {
        m.get(id).is_some_and(|o| {
            o.results.with(|rs| {
                rs.iter()
                    .any(|r| o.statuses.with(|s| s.get(r).is_none_or(|st| !st.finished)))
            })
        })
    })
}

/// Opens or closes picker `which`: the connection picker while the tab runs nothing, the
/// scope picker on a connection that can switch.
pub fn toggle(which: Picker) {
    let state = ui();
    let allowed = match (which, sql_tab()) {
        (Picker::Tabs, _) => state.tabs.with_untracked(|t| !t.is_empty()),
        (_, None) => return,
        (Picker::Connection, Some(t)) => !running(&t.id),
        (Picker::Scope, Some(t)) => state
            .live
            .with_untracked(|m| m.get(&t.connection).and_then(|l| l.capabilities.scope))
            .is_some(),
    };
    if !allowed && state.picker.get_untracked() != Some(which) {
        return;
    }
    state.picker.update(|p| {
        *p = if *p == Some(which) { None } else { Some(which) };
    });
}

/// The connection and scope buttons, and the open list.
#[component]
pub fn Pickers() -> impl IntoView {
    let state = ui();
    let tab = Memo::new(move |_| sql_tab());
    let connection_name = move || {
        let id = tab.get().map(|t| t.connection)?;
        state.connections.with(|cs| {
            cs.iter()
                .find(|c| c.config.id == id)
                .map(|c| c.config.name.clone())
        })
    };
    let engine = move || {
        let id = tab.get().map(|t| t.connection)?;
        state.connections.with(|cs| {
            cs.iter()
                .find(|c| c.config.id == id)
                .map(|c| c.config.engine)
        })
    };
    let support = move || {
        let id = tab.get().map(|t| t.connection)?;
        state
            .live
            .with(|m| m.get(&id).and_then(|l| l.capabilities.scope))
    };
    let busy = move || tab.get().is_some_and(|t| running(&t.id));
    let scope_title = move || match support() {
        Some(s) if s.schemas => "The schema this tab's statements run in (Ctrl+0)",
        _ => "The database this tab's statements run in (Ctrl+0)",
    };
    view! {
        <div class="pickers" hidden=move || tab.get().is_none()>
            <button class="btn small picker conn-picker" aria-haspopup="listbox"
                aria-expanded=move || (state.picker.get() == Some(Picker::Connection)).to_string()
                title=move || if busy() {
                    "Wait for the statement to finish, or cancel it, to move the tab"
                } else {
                    "The connection this tab runs on (Ctrl+9)"
                }
                disabled=busy
                on:click=move |_| toggle(Picker::Connection)>
                {move || engine().map(|e| view! {
                    <span class="engine" title=crate::toolbar::engine_name(e)>{crate::toolbar::engine_mark(e)}</span>
                })}
                <span class="picker-label">{move || connection_name().unwrap_or_else(|| "Choose a connection".into())}</span>
                <span class="caret">{icon(Icon::ChevronDown)}</span>
            </button>
            <Show when=move || support().is_some()>
                <button class="btn small picker scope-picker" aria-haspopup="listbox"
                    aria-expanded=move || (state.picker.get() == Some(Picker::Scope)).to_string()
                    title=scope_title
                    on:click=move |_| toggle(Picker::Scope)>
                    {icon(Icon::ListTree)}
                    <span class="picker-label">{move || scope_label(effective_scope().as_ref())}</span>
                    <span class="caret">{icon(Icon::ChevronDown)}</span>
                </button>
            </Show>
            {move || state.picker.get().filter(|w| *w != Picker::Tabs).map(|which| view! { <PickerList which /> })}
        </div>
    }
}

/// The button beside the tab strip that lists every open tab, and the list.
#[component]
pub fn TabList() -> impl IntoView {
    let state = ui();
    view! {
        <div class="pickers tab-list">
            <button class="etab-list" aria-haspopup="listbox" aria-label="All tabs"
                title="All tabs (Ctrl+E)"
                aria-expanded=move || (state.picker.get() == Some(Picker::Tabs)).to_string()
                on:click=move |_| toggle(Picker::Tabs)>{icon(Icon::ChevronDown)}</button>
            {move || (state.picker.get() == Some(Picker::Tabs)).then(|| view! { <PickerList which=Picker::Tabs /> })}
        </div>
    }
}

/// The open list of picker `which`.
#[component]
fn PickerList(which: Picker) -> impl IntoView {
    let state = ui();
    let filter = RwSignal::new(String::new());
    let selected = RwSignal::new(0usize);
    let input: NodeRef<leptos::html::Input> = NodeRef::new();
    // The database and schema lists come from the server; `Err` is why they could not.
    let choices: RwSignal<Option<Result<ScopeChoices, String>>> = RwSignal::new(None);
    if which == Picker::Scope
        && let Some(t) = sql_tab()
    {
        leptos::task::spawn_local(async move {
            let reply =
                ipc::call::<_, ScopeChoices>("scopes", &serde_json::json!({ "id": t.connection }))
                    .await;
            choices.set(Some(reply.map_err(|e| e.to_string())));
        });
    }
    let items = move || -> Vec<Item> {
        if which == Picker::Tabs {
            let shown = state.current();
            let all = state.tabs.with(|ts| {
                ts.iter()
                    .map(|t| Item {
                        label: t.title.clone(),
                        detail: state
                            .connections
                            .with(|cs| {
                                cs.iter()
                                    .find(|c| c.config.id == t.connection)
                                    .map(|c| c.config.name.clone())
                            })
                            .unwrap_or_default(),
                        current: shown.as_ref() == Some(&t.id),
                        pick: Pick::Tab(t.id.clone()),
                    })
                    .collect::<Vec<_>>()
            });
            let f = filter.get().to_lowercase();
            return all
                .into_iter()
                .filter(|i| {
                    f.is_empty()
                        || i.label.to_lowercase().contains(&f)
                        || i.detail.to_lowercase().contains(&f)
                })
                .collect();
        }
        let Some(t) = sql_tab() else {
            return Vec::new();
        };
        let all = match which {
            Picker::Connection => state.connections.with(|cs| {
                cs.iter()
                    .map(|c| Item {
                        label: c.config.name.clone(),
                        detail: format!(
                            "{}, {}",
                            c.config.engine.display_name(),
                            crate::sidebar::env_label(c.config.environment)
                        ),
                        current: c.config.id == t.connection,
                        pick: Pick::Connection(c.config.id.clone()),
                    })
                    .collect::<Vec<_>>()
            }),
            Picker::Scope => {
                let now = effective_scope().unwrap_or_default();
                match choices.get() {
                    Some(Ok(c)) => c
                        .databases
                        .iter()
                        .map(|d| Item {
                            label: d.clone(),
                            detail: "Database".into(),
                            current: now.database.as_ref() == Some(d),
                            pick: Pick::Database(d.clone()),
                        })
                        .chain(c.schemas.iter().map(|s| Item {
                            label: s.clone(),
                            detail: "Schema".into(),
                            current: now.schema.as_ref() == Some(s),
                            pick: Pick::Schema(s.clone()),
                        }))
                        .collect(),
                    _ => Vec::new(),
                }
            }
            Picker::Tabs => Vec::new(),
        };
        let f = filter.get().to_lowercase();
        all.into_iter()
            .filter(|i| f.is_empty() || i.label.to_lowercase().contains(&f))
            .collect()
    };
    let close = move || state.picker.set(None);
    let choose = move |item: Item| {
        close();
        if let Pick::Tab(id) = item.pick {
            tabs::show(id);
            return;
        }
        let Some(t) = sql_tab() else {
            return;
        };
        match item.pick {
            Pick::Tab(_) => {}
            Pick::Connection(c) => tabs::move_to(&t.id, c),
            Pick::Database(d) => {
                let now = t.scope.unwrap_or_default();
                tabs::set_scope(
                    &t.id,
                    Some(Scope {
                        database: Some(d),
                        schema: now.schema,
                    }),
                );
            }
            Pick::Schema(s) => {
                let now = t.scope.unwrap_or_default();
                tabs::set_scope(
                    &t.id,
                    Some(Scope {
                        database: now.database,
                        schema: Some(s),
                    }),
                );
            }
        }
    };
    // Closes on a click anywhere else.
    let outside = window_event_listener(leptos::ev::mousedown, move |ev| {
        let inside = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|e| e.closest(".pickers").ok().flatten())
            .is_some();
        if !inside {
            state.picker.set(None);
        }
    });
    on_cleanup(move || outside.remove());
    request_animation_frame(move || {
        if let Some(i) = input.get_untracked() {
            let _ = i.focus();
        }
    });
    let on_key = move |ev: web_sys::KeyboardEvent| {
        let n = items().len();
        match ev.key().as_str() {
            "ArrowDown" if n > 0 => {
                ev.prevent_default();
                selected.update(|s| *s = (*s + 1) % n);
            }
            "ArrowUp" if n > 0 => {
                ev.prevent_default();
                selected.update(|s| *s = (*s + n - 1) % n);
            }
            "Enter" => {
                ev.prevent_default();
                if let Some(item) = items().get(selected.get_untracked()).cloned() {
                    choose(item);
                }
            }
            "Escape" => {
                ev.prevent_default();
                close();
            }
            _ => {}
        }
    };
    let (label, placeholder) = match which {
        Picker::Connection => ("Connections", "Filter connections"),
        Picker::Scope => ("Databases and schemas", "Filter"),
        Picker::Tabs => ("Open tabs", "Filter tabs"),
    };
    view! {
        <div class="picker-pop" class:scope=which == Picker::Scope class:tabs=which == Picker::Tabs>
            <input node_ref=input class="picker-filter" placeholder=placeholder aria-label=placeholder
                prop:value=move || filter.get()
                on:input=move |ev| { filter.set(event_target_value(&ev)); selected.set(0); }
                on:keydown=on_key />
            <ul class="picker-list" role="listbox" aria-label=label>
                {move || items().into_iter().enumerate().map(|(i, item)| {
                    let pick = item.clone();
                    view! {
                        <li role="option" class:on=move || selected.get() == i class:current=item.current
                            aria-selected=move || (selected.get() == i).to_string()
                            on:mouseenter=move |_| selected.set(i)
                            on:mousedown=move |ev| { ev.prevent_default(); choose(pick.clone()); }>
                            <span class="mark" aria-hidden="true">{if item.current { "●" } else { "" }}</span>
                            <span class="label">{item.label}</span>
                            <span class="detail">{item.detail}</span>
                        </li>
                    }
                }).collect_view()}
            </ul>
            {move || match (which, choices.get()) {
                (Picker::Scope, None) => Some(view! { <p class="picker-note">"Reading the list…"</p> }.into_any()),
                (Picker::Scope, Some(Err(e))) => Some(view! { <p class="picker-note error">{e}</p> }.into_any()),
                _ if items().is_empty() => Some(view! { <p class="picker-note">"Nothing matches."</p> }.into_any()),
                _ => None,
            }}
        </div>
    }
}
