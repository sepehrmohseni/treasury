//! Manual commit mode in the main toolbar: the switch between keeping each statement as it
//! ends and waiting for Commit, the Commit and Roll back buttons, and how many statements wait.
//! A connection's tabs share its session, so they share its transaction. Disconnecting or
//! quitting with statements waiting asks first whether to commit or roll them back.

use crate::icons::{Icon, icon};
use crate::ipc;
use crate::state::{Dialog, ui};
use leptos::prelude::*;
use treasury_core::analyze::StatementClass;
use treasury_core::config::ConnectionId;
use treasury_core::tx::TxStatus;
use treasury_ipc::TxView;

/// Keeps `view` as connection `id`'s transaction.
fn set(id: &ConnectionId, view: TxView) {
    ui().live.update(|m| {
        if let Some(l) = m.get_mut(id) {
            l.transaction = view;
        }
    });
}

/// Connection `id`'s transaction as last seen, if it can hold one.
fn view_of(id: &ConnectionId) -> Option<TxView> {
    ui().live.with_untracked(|m| {
        m.get(id)
            .filter(|l| l.capabilities.transactions)
            .map(|l| l.transaction)
    })
}

/// Asks connection `id`'s server whether a transaction is open.
pub fn refresh(id: ConnectionId) {
    if view_of(&id).is_none() {
        return;
    }
    leptos::task::spawn_local(async move {
        if let Ok(v) = ipc::call::<_, TxView>("transaction", &serde_json::json!({ "id": id })).await
        {
            set(&id, v);
        }
    });
}

/// Whether `statement` starts with a keyword that opens or ends a transaction.
fn controls_transaction(statement: &str) -> bool {
    let first = statement
        .trim_start()
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(
        first.as_str(),
        "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "END" | "ABORT" | "SAVE" | "SAVEPOINT"
    )
}

/// After `statement`, of `class`, started as result `rid` on connection `id` (`None` when it
/// did not start): the transaction is read again once it may have changed, and again when a
/// change or a transaction statement ends, which may end or spoil the transaction.
pub fn after_run(id: &ConnectionId, class: StatementClass, statement: &str, rid: Option<u64>) {
    let Some(view) = view_of(id) else {
        return;
    };
    let keyword = controls_transaction(statement);
    let changes = class != StatementClass::Read;
    if !(changes || keyword || view.manual || view.status != TxStatus::Idle) {
        return;
    }
    refresh(id.clone());
    if let Some(rid) = rid.filter(|_| changes || keyword) {
        let id = id.clone();
        leptos::task::spawn_local(async move {
            let _ = ipc::call::<_, treasury_core::exec::ExecutionStatus>(
                "finish",
                &serde_json::json!({ "result": rid }),
            )
            .await;
            refresh(id);
        });
    }
}

/// Runs transaction command `cmd` on connection `id` and shows what came of it.
fn act(id: ConnectionId, cmd: &'static str, args: serde_json::Value, done: &'static str) {
    let state = ui();
    leptos::task::spawn_local(async move {
        match ipc::call::<_, TxView>(cmd, &args).await {
            Ok(v) => {
                set(&id, v);
                if !done.is_empty() {
                    state.notice.set(Some(done.to_owned()));
                }
            }
            Err(e) => state.notice.set(Some(e.to_string())),
        }
    });
}

/// Commits connection `id`'s open transaction.
pub fn commit(id: ConnectionId) {
    let args = serde_json::json!({ "id": id });
    act(id, "commit_transaction", args, "Committed.");
}

/// Rolls connection `id`'s open transaction back.
pub fn rollback(id: ConnectionId) {
    let args = serde_json::json!({ "id": id });
    act(id, "rollback_transaction", args, "Rolled back.");
}

/// Switches connection `id` to manual commit, or back to keeping each statement.
pub fn set_manual(id: ConnectionId, manual: bool) {
    let args = serde_json::json!({ "id": id, "manual": manual });
    act(id, "set_manual_commit", args, "");
}

/// "3 statements wait for Commit", or what a failed transaction needs.
fn waiting_text(v: TxView) -> String {
    match (v.status, v.statements) {
        (TxStatus::Failed, _) => "A statement failed: roll back".to_owned(),
        (TxStatus::Idle, _) => "Nothing to commit".to_owned(),
        (TxStatus::Open, 0) => "Transaction open".to_owned(),
        (TxStatus::Open, 1) => "1 statement to commit".to_owned(),
        (TxStatus::Open, n) => format!("{n} statements to commit"),
    }
}

/// The toolbar's transaction controls for the active connection.
#[component]
pub fn TxControls() -> impl IntoView {
    let state = ui();
    let shown = move || {
        let id = state.active.get()?;
        let v = state.live.with(|m| {
            m.get(&id)
                .filter(|l| l.capabilities.transactions)
                .map(|l| l.transaction)
        })?;
        Some((id, v))
    };
    move || {
        shown().map(|(id, v)| {
            let open = v.status != TxStatus::Idle;
            let (switch_id, commit_id, rollback_id) = (id.clone(), id.clone(), id);
            view! {
                <div class="tx-controls" class:open=open class:failed=v.status == TxStatus::Failed>
                    <button class="btn small tx-mode" aria-pressed=v.manual.to_string()
                        title=if v.manual {
                            "Changes wait for Commit. Click to keep each statement as it ends."
                        } else {
                            "Each statement is kept as it ends. Click to make changes wait for Commit."
                        }
                        on:click=move |_| set_manual(switch_id.clone(), !v.manual)>
                        {if v.manual { "Manual commit" } else { "Auto-commit" }}
                    </button>
                    {(v.manual || open).then(|| view! {
                        <span class="tx-count" role="status">{waiting_text(v)}</span>
                        <button class="btn small tx-commit" disabled=v.status != TxStatus::Open
                            title="Keep the changes that wait"
                            on:click=move |_| commit(commit_id.clone())>{icon(Icon::Check)}"Commit"</button>
                        <button class="btn small tx-rollback" disabled=!open
                            title="Undo the changes that wait"
                            on:click=move |_| rollback(rollback_id.clone())>{icon(Icon::Undo)}"Roll back"</button>
                    })}
                </div>
            }
        })
    }
}

/// Disconnects connection `id`, asking first what becomes of a transaction left open.
pub fn disconnect_asking(id: ConnectionId, disconnect: impl Fn(ConnectionId) + 'static) {
    let state = ui();
    if view_of(&id).is_none() {
        disconnect(id);
        return;
    }
    leptos::task::spawn_local(async move {
        match ipc::call::<_, TxView>("transaction", &serde_json::json!({ "id": id })).await {
            Ok(v) if v.status != TxStatus::Idle => {
                set(&id, v);
                state.dialog.set(Dialog::EndTransactions {
                    connections: vec![(id, v.statements)],
                    quit: false,
                });
            }
            _ => disconnect(id),
        }
    });
}

/// Asks what becomes of the open transactions before the window closes.
pub fn ask_before_quitting() {
    let state = ui();
    leptos::task::spawn_local(async move {
        if let Ok(connections) = ipc::call0::<Vec<(ConnectionId, u32)>>("open_transactions").await {
            state.dialog.set(Dialog::EndTransactions {
                connections,
                quit: true,
            });
        }
    });
}

/// What becomes of the transactions of `connections` (with the statements in each) before
/// disconnecting the one of them, or quitting.
#[component]
pub fn EndTransactionsDialog(connections: Vec<(ConnectionId, u32)>, quit: bool) -> impl IntoView {
    let state = ui();
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let names: Vec<String> = connections
        .iter()
        .map(|(id, n)| {
            let name = state
                .connections
                .with_untracked(|cs| {
                    cs.iter()
                        .find(|c| &c.config.id == id)
                        .map(|c| c.config.name.clone())
                })
                .unwrap_or_default();
            match n {
                0 => format!("{name}: a transaction is open"),
                1 => format!("{name}: 1 statement"),
                n => format!("{name}: {n} statements"),
            }
        })
        .collect();
    let end = move |keep: bool| {
        let connections = connections.clone();
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            let outcome = if quit {
                ipc::call::<_, ()>("quit", &serde_json::json!({ "commit": keep })).await
            } else {
                let mut outcome = Ok(());
                for (id, _) in &connections {
                    let cmd = if keep {
                        "commit_transaction"
                    } else {
                        "rollback_transaction"
                    };
                    match ipc::call::<_, TxView>(cmd, &serde_json::json!({ "id": id })).await {
                        Ok(v) => set(id, v),
                        Err(e) => {
                            outcome = Err(e);
                            break;
                        }
                    }
                }
                if outcome.is_ok() {
                    for (id, _) in connections {
                        crate::navigator::disconnect_now(id);
                    }
                }
                outcome
            };
            busy.set(false);
            match outcome {
                Ok(()) => state.dialog.set(Dialog::None),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    let end_too = end.clone();
    let who = if names.len() == 1 {
        "This connection holds"
    } else {
        "These connections hold"
    };
    let (what, commit_label, rollback_label) = if quit {
        ("quitting", "Commit and quit", "Roll back and quit")
    } else {
        (
            "disconnecting",
            "Commit and disconnect",
            "Roll back and disconnect",
        )
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="alertdialog" aria-modal="true" aria-labelledby="et-title">
                <header id="et-title">"Changes wait for Commit"</header>
                <div class="body">
                    <p>{format!("{who} changes that are not committed. Commit them or roll them back before {what}.")}</p>
                    <ul class="tx-pending">
                        {names.into_iter().map(|n| view! { <li>{n}</li> }).collect_view()}
                    </ul>
                    {move || error.get().map(|e| view! { <p class="message error">{e}</p> })}
                </div>
                <footer>
                    <button class="btn" on:click=move |_| state.dialog.set(Dialog::None)>"Go back"</button>
                    <button class="btn danger end-rollback" disabled=move || busy.get()
                        on:click=move |_| end(false)>{rollback_label}</button>
                    <button class="btn primary end-commit" disabled=move || busy.get()
                        on:click=move |_| end_too(true)>{commit_label}</button>
                </footer>
            </div>
        </div>
    }
}
