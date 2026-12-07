//! The keyboard shortcuts dialog: every key the app answers to, by where it works. F1 opens it,
//! and so does the command palette.

use crate::state::{Dialog, ui};
use leptos::prelude::*;

/// The shortcuts, by where they work, as keys and what they do.
pub const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Anywhere",
        &[
            ("Ctrl+K", "Find a connection, table, saved query or action"),
            ("Ctrl+Shift+N", "Add a connection"),
            ("Ctrl+]", "Open a new SQL editor on the active connection"),
            ("Ctrl+W", "Close the tab shown"),
            ("F10", "Move to the menu bar; the arrow keys open its menus"),
            ("Ctrl+9", "Choose the connection the SQL tab runs on"),
            (
                "Ctrl+0",
                "Choose the database or schema the SQL tab runs in",
            ),
            ("Ctrl+E", "List the open tabs, to show one"),
            ("F1", "These shortcuts"),
        ],
    ),
    (
        "Editor",
        &[
            ("Ctrl+Enter", "Run the statement under the cursor"),
            (
                "Shift+Ctrl+Enter",
                "Run every statement, or those selected, one after another",
            ),
            ("Shift+Ctrl+E", "Explain the statement: its plan"),
            ("Shift+Alt+F", "Format the statement, or the selection"),
            ("Ctrl+S", "Save the tab as a query"),
            ("Ctrl+Space", "Suggest table and column names"),
            ("Ctrl+/", "Comment the lines out, or back in"),
            ("Tab, Shift+Tab", "Indent or outdent the lines"),
            ("Escape then Tab", "Leave the editor"),
        ],
    ),
    (
        "Results",
        &[
            ("Click, Shift+click", "Select a cell, or the cells up to it"),
            ("Ctrl+C", "Copy the selected cells"),
            (
                "Double-click",
                "Change a cell, where the rows can be edited",
            ),
            ("Enter, Escape", "Keep or drop the change being typed"),
            ("F7", "Show or hide the selected row beside the grid"),
            (
                "Click a column header",
                "Sort a table's rows by it; Shift adds a column",
            ),
        ],
    ),
];

#[component]
pub fn ShortcutsDialog() -> impl IntoView {
    let state = ui();
    let close = move || state.dialog.set(Dialog::None);
    view! {
        <div class="backdrop">
            <div class="dialog shortcuts" role="dialog" aria-modal="true" aria-labelledby="sc-title"
                on:keydown=move |ev| if ev.key() == "Escape" { close() }>
                <header id="sc-title">"Keyboard shortcuts"</header>
                <div class="body">
                    {SHORTCUTS.iter().map(|(group, keys)| view! {
                        <section>
                            <h3>{*group}</h3>
                            <dl class="keys">
                                {keys.iter().map(|(k, what)| view! {
                                    <dt>{k.split(", ").map(|k| view! { <kbd>{k.to_owned()}</kbd> }).collect_view()}</dt>
                                    <dd>{*what}</dd>
                                }).collect_view()}
                            </dl>
                        </section>
                    }).collect_view()}
                    <p class="detail">"On a Mac, Cmd works in place of Ctrl."</p>
                </div>
                <footer>
                    <button class="btn primary" on:click=move |_| close()>"Close"</button>
                </footer>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_shortcut_says_what_it_does() {
        for (group, keys) in super::SHORTCUTS {
            assert!(!keys.is_empty(), "{group}");
            for (k, what) in *keys {
                assert!(!k.is_empty() && !what.is_empty());
                // User-facing text: no exclamation marks or em dashes.
                assert!(!what.contains(['!', '\u{2014}']), "{what}");
            }
        }
    }
}
