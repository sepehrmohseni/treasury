//! Transactions the user ends: manual commit mode. In it, the first statement that changes
//! something opens a transaction, and what follows waits in it until the user commits or rolls
//! back. A session that supports this says whether a transaction is open, opens one and ends it.

use crate::error::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Whether a transaction is open on a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TxStatus {
    /// None is open: each statement is kept as it ends.
    #[default]
    Idle,
    /// One is open, and its changes wait for a commit or a rollback.
    Open,
    /// One is open, but a statement in it failed, so the server refuses everything else until it
    /// is rolled back (PostgreSQL), or can only roll it back (SQL Server).
    Failed,
}

/// Opening, inspecting and ending transactions on a session.
#[async_trait]
pub trait Transactions: Send + Sync {
    /// Whether a transaction is open, asked of the server, so a transaction opened or ended by
    /// a typed statement, or ended by the server (MySQL commits before DDL), is seen too.
    async fn status(&self) -> Result<TxStatus>;

    /// Opens a transaction.
    async fn begin(&self) -> Result<()>;

    /// Commits the open transaction, every level of it.
    async fn commit(&self) -> Result<()>;

    /// Rolls the open transaction back, every level of it. Does nothing when none is open.
    async fn rollback(&self) -> Result<()>;

    /// Marks a point inside the open transaction that [`Transactions::undo_to_mark`] returns
    /// to: a savepoint. Work that must happen whole inside the user's transaction (an import)
    /// marks it first.
    async fn mark(&self) -> Result<()>;

    /// Undoes everything since the mark, keeping the transaction open and usable.
    async fn undo_to_mark(&self) -> Result<()>;

    /// Forgets the mark, keeping what was done since it.
    async fn release_mark(&self) -> Result<()>;
}

/// The savepoint [`Transactions::mark`] makes.
pub const MARK: &str = "treasury_mark";
