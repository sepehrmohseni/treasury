//! The value viewer: one value of a result in full, where the grid and the row panel cut long
//! values short. JSON and XML are shown indented, JSON with its keys in the order the server
//! sent them; binary data as a hex dump, and as the picture when it is an image.

use crate::ipc;
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use treasury_ipc::CellView;

/// Whether `text` may be JSON worth indenting: an object or an array.
pub fn looks_like_json(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with('{') || t.starts_with('[')
}

/// The value at `row` and `column` of set `set` of result `result`.
#[component]
pub fn ValueDialog(
    result: u64,
    set: usize,
    row: u64,
    column: usize,
    name: String,
    type_name: String,
) -> impl IntoView {
    let state = ui();
    // The value, and its indented form when it is JSON.
    let got = RwSignal::new(None::<Result<(CellView, Option<String>), String>>);
    leptos::task::spawn_local(async move {
        let reply = ipc::call::<_, CellView>(
            "cell_view",
            &serde_json::json!({ "result": result, "set": set, "row": row, "column": column }),
        )
        .await;
        got.set(Some(match reply {
            Ok(c) => {
                let pretty = (!c.null && !c.cut && (c.json || looks_like_json(&c.text)))
                    .then(|| crate::editor::reindent_json(&c.text))
                    .flatten()
                    .or_else(|| c.xml.clone());
                Ok((c, pretty))
            }
            Err(e) => Err(e.to_string()),
        }));
    });
    let indent = RwSignal::new(true);
    let wrap = RwSignal::new(true);
    // Binary data shows as a hex dump unless plain hex is asked for.
    let dump = RwSignal::new(true);
    let can_indent = move || got.with(|g| matches!(g, Some(Ok((_, Some(_))))));
    let binary = move || got.with(|g| matches!(g, Some(Ok((c, _))) if c.dump.is_some()));
    let shown = move || {
        got.with(|g| match g {
            Some(Ok((c, pretty))) if !c.null => Some(match (pretty, &c.dump) {
                (_, Some(d)) if dump.get() => d.clone(),
                (Some(p), _) if indent.get() => p.clone(),
                _ => c.text.clone(),
            }),
            _ => None,
        })
    };
    let copy = move |_| {
        let Some(text) = shown() else {
            return;
        };
        leptos::task::spawn_local(async move {
            state.notice.set(Some(if ipc::to_clipboard(&text).await {
                "Copied the value.".to_owned()
            } else {
                "The clipboard refused the text.".to_owned()
            }));
        });
    };
    let close = move || state.dialog.set(Dialog::None);
    let title = format!("{name}, row {}", crate::grid::thousands(row + 1));
    view! {
        <div class="backdrop">
            <div class="dialog wide value-viewer" role="dialog" aria-modal="true" aria-labelledby="vv-title"
                on:keydown=move |ev| if ev.key() == "Escape" { close() }>
                <header id="vv-title">{title}" "<span class="badge">{type_name}</span></header>
                <div class="body">
                    {move || match got.get() {
                        None => view! { <p class="detail">"Reading…"</p> }.into_any(),
                        Some(Err(e)) => view! { <p class="message error">{e}</p> }.into_any(),
                        Some(Ok((c, _))) if c.null => view! { <p class="value-null">"NULL"</p> }.into_any(),
                        Some(Ok((c, _))) => view! {
                            {c.bytes.map(|n| view! {
                                <p class="detail value-size">{format!("{} of binary data", treasury_core::format::human_bytes(n))}</p>
                            })}
                            {c.image.clone().map(|src| {
                                // A value that only starts like an image is left to the hex dump.
                                let broken = RwSignal::new(false);
                                view! {
                                    <img class="value-image" src=src alt="The image this value holds"
                                        class:broken=move || broken.get()
                                        on:error=move |_| broken.set(true) />
                                }
                            })}
                            <pre class="value-text" class:wrap=move || wrap.get() && !(binary() && dump.get())>{shown}</pre>
                            {c.cut.then(|| view! {
                                <p class="note warn">"Only the first 4,000,000 characters are shown. Export the result for the whole value."</p>
                            })}
                            {c.bytes.filter(|n| *n > 64 * 1024).map(|_| view! {
                                <p class="detail">"The hex dump shows the first 65,536 bytes. Export the result for the whole value."</p>
                            })}
                        }.into_any(),
                    }}
                </div>
                <footer>
                    {move || if binary() {
                        view! {
                            <label class="detail"><input type="checkbox" class="vv-dump" prop:checked=move || dump.get()
                                on:change=move |ev| dump.set(event_target_checked(&ev)) />" Hex dump"</label>
                        }.into_any()
                    } else {
                        view! {
                            <label class="detail"><input type="checkbox" class="vv-indent" prop:checked=move || indent.get()
                                disabled=move || !can_indent()
                                on:change=move |ev| indent.set(event_target_checked(&ev)) />" Indent"</label>
                        }.into_any()
                    }}
                    <label class="detail vv-wrap-label"><input type="checkbox" class="vv-wrap" prop:checked=move || wrap.get()
                        on:change=move |ev| wrap.set(event_target_checked(&ev)) />" Wrap lines"</label>
                    <button class="btn vv-copy" on:click=copy disabled=move || shown().is_none()>"Copy"</button>
                    <button class="btn primary" on:click=move |_| close()>"Close"</button>
                </footer>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn objects_and_arrays_may_be_json() {
        assert!(super::looks_like_json("  {\"a\": 1}"));
        assert!(super::looks_like_json("[1]"));
        assert!(!super::looks_like_json("hello"));
        assert!(!super::looks_like_json("12"));
    }
}
