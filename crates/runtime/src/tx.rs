//! Manual commit mode. In it, the first statement that changes rows or the schema opens a
//! transaction on the user's session, and what follows, saved grid edits included, waits in it
//! until Commit or Roll back. The tabs of a connection share its session, so they share the
//! transaction too. Outside it, a transaction opened with a typed BEGIN is followed the same way.
//!
//! Whether a transaction is open is asked of the server whenever it matters, so one ended by a
//! typed COMMIT, by MySQL before DDL, or by a lost connection is seen as ended.

use crate::{Live, Runtime, guard_error};
use std::sync::{MutexGuard, PoisonError};
use treasury_core::analyze::{Flags, StatementClass, TxControl};
use treasury_core::config::ConnectionId;
use treasury_core::tx::{Transactions, TxStatus};
use treasury_core::{Error, Result};
use treasury_ipc::TxView;

/// What Treasury keeps of a connection's transaction.
#[derive(Debug, Default)]
pub(crate) struct TxState {
    /// Changes wait for Commit.
    pub manual: bool,
    /// A transaction was open when last seen.
    pub open: bool,
    /// Statements and saved edits since it opened.
    pub statements: u32,
}

/// Whether a statement of `class` waits for Commit in manual commit mode: what changes rows or
/// the schema. Administrative statements are left out, as several cannot run inside a
/// transaction (VACUUM, CREATE DATABASE).
pub(crate) fn waits(class: StatementClass) -> bool {
    matches!(
        class,
        StatementClass::Write | StatementClass::Ddl | StatementClass::Unknown
    )
}

impl Live {
    pub(crate) fn tx(&self) -> MutexGuard<'_, TxState> {
        self.tx.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the toolbar shows, given the server's answer `status`.
    pub(crate) fn tx_view(&self, status: TxStatus) -> TxView {
        let mut t = self.tx();
        t.open = status != TxStatus::Idle;
        if !t.open {
            t.statements = 0;
        }
        TxView {
            manual: t.manual,
            status,
            statements: t.statements,
        }
    }

    /// The session's transactions, or why there are none.
    fn transactions(&self) -> Result<&dyn Transactions> {
        self.session
            .transactions()
            .ok_or_else(|| Error::unsupported("This connection cannot hold a transaction open."))
    }

    /// Before a statement of `class` starts on the session, with the session held: in manual
    /// commit mode, opens a transaction unless one is. Returns whether the statement counts
    /// toward the open transaction once it starts.
    pub(crate) async fn before(&self, class: StatementClass) -> Result<bool> {
        let Some(tx) = self.session.transactions() else {
            return Ok(false);
        };
        if !waits(class) {
            return Ok(false);
        }
        if !self.tx().manual {
            return Ok(self.tx().open);
        }
        match tx.status().await? {
            TxStatus::Idle => {
                tx.begin().await?;
                let mut t = self.tx();
                t.open = true;
                t.statements = 0;
                Ok(true)
            }
            TxStatus::Open => {
                self.tx().open = true;
                Ok(true)
            }
            // The server refuses it with its own message.
            TxStatus::Failed => Ok(false),
        }
    }

    /// After a statement with `flags` started on the session; `counts` is what [`Live::before`]
    /// said, and `changes` how many changes it made.
    pub(crate) fn after(&self, flags: &Flags, counts: bool, changes: u32) {
        let mut t = self.tx();
        match flags.transaction {
            Some(TxControl::Begin { .. }) => {
                t.open = true;
                t.statements = 0;
            }
            Some(TxControl::Commit | TxControl::Rollback) => {
                t.open = false;
                t.statements = 0;
            }
            Some(TxControl::Savepoint) | None => {
                if counts {
                    t.statements = t.statements.saturating_add(changes);
                }
            }
        }
    }

    /// A transaction is open, as last seen.
    pub(crate) fn tx_open(&self) -> bool {
        self.tx().open
    }
}

impl Runtime {
    /// The connections with a transaction open as last seen, with the statements in each,
    /// without waiting: empty when the connections are busy being opened or closed.
    pub fn open_transactions(&self) -> Vec<(ConnectionId, u32)> {
        let Ok(all) = self.live.try_lock() else {
            return Vec::new();
        };
        all.iter()
            .filter_map(|(id, live)| {
                let t = live.tx();
                t.open.then(|| (id.clone(), t.statements))
            })
            .collect()
    }

    /// Connection `id`'s transaction: its mode, and whether one is open, asked of the server.
    pub async fn transaction(&self, id: &ConnectionId) -> Result<TxView> {
        let live = self.live(id).await?;
        let Some(tx) = live.session.transactions() else {
            return Ok(live.tx_view(TxStatus::Idle));
        };
        // Not held against statements starting: asking waits behind one that is running.
        let status = tx.status().await?;
        Ok(live.tx_view(status))
    }

    /// Switches connection `id` between keeping each statement as it ends and waiting for
    /// Commit. Leaving manual commit mode is refused while a transaction is open.
    pub async fn set_manual_commit(&self, id: &ConnectionId, manual: bool) -> Result<TxView> {
        let live = self.live(id).await?;
        let tx = live.transactions()?;
        let _held = live.session_scope.lock().await;
        let status = tx.status().await?;
        if !manual && status != TxStatus::Idle {
            return Err(guard_error(
                "Commit or roll back the open transaction first.",
            ));
        }
        live.tx().manual = manual;
        Ok(live.tx_view(status))
    }

    /// Commits connection `id`'s open transaction. Refused when a statement in it failed, which
    /// leaves only a rollback, and while writes are locked.
    pub async fn commit(&self, id: &ConnectionId) -> Result<TxView> {
        let live = self.live(id).await?;
        let tx = live.transactions()?;
        let mut there = live.session_scope.lock().await;
        match tx.status().await? {
            TxStatus::Idle => {}
            TxStatus::Failed => {
                return Err(guard_error(
                    "A statement in the transaction failed, so it can only be rolled back.",
                ));
            }
            TxStatus::Open => {
                if live.read_only() {
                    return Err(guard_error(
                        "Writes are locked. Unlock writes to commit, or roll back.",
                    ));
                }
                tx.commit().await?;
            }
        }
        // A rolled back transaction takes a SET made in it along; after a commit the session is
        // read again too, to be sure.
        *there = None;
        Ok(live.tx_view(TxStatus::Idle))
    }

    /// Rolls connection `id`'s open transaction back.
    pub async fn rollback(&self, id: &ConnectionId) -> Result<TxView> {
        let live = self.live(id).await?;
        let tx = live.transactions()?;
        let mut there = live.session_scope.lock().await;
        tx.rollback().await?;
        *there = None;
        Ok(live.tx_view(TxStatus::Idle))
    }
}
