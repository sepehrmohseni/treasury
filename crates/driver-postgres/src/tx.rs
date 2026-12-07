//! Transactions the user commits or rolls back. PostgreSQL reports a session's transaction state
//! only in its protocol, which the client library keeps to itself, so a savepoint asks: it is
//! refused outside a transaction block, and refused differently inside one that failed.

use crate::session::PgSession;
use async_trait::async_trait;
use tokio_postgres::error::SqlState;
use treasury_core::Result;
use treasury_core::tx::{MARK, Transactions, TxStatus};

/// The savepoint that asks.
const PROBE: &str = "treasury_probe";

#[async_trait]
impl Transactions for PgSession {
    async fn status(&self) -> Result<TxStatus> {
        self.alive()?;
        match self
            .client
            .batch_execute(&format!("SAVEPOINT {PROBE}"))
            .await
        {
            Ok(()) => {
                self.client
                    .batch_execute(&format!("RELEASE SAVEPOINT {PROBE}"))
                    .await
                    .map_err(|e| self.map(&e))?;
                Ok(TxStatus::Open)
            }
            Err(e) if e.code() == Some(&SqlState::NO_ACTIVE_SQL_TRANSACTION) => Ok(TxStatus::Idle),
            Err(e) if e.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => {
                Ok(TxStatus::Failed)
            }
            Err(e) => Err(self.map(&e)),
        }
    }

    async fn begin(&self) -> Result<()> {
        self.alive()?;
        self.client
            .batch_execute("BEGIN")
            .await
            .map_err(|e| self.map(&e))
    }

    async fn commit(&self) -> Result<()> {
        self.alive()?;
        self.client
            .batch_execute("COMMIT")
            .await
            .map_err(|e| self.map(&e))
    }

    async fn rollback(&self) -> Result<()> {
        self.alive()?;
        self.client
            .batch_execute("ROLLBACK")
            .await
            .map_err(|e| self.map(&e))
    }

    async fn mark(&self) -> Result<()> {
        self.batch(&format!("SAVEPOINT {MARK}")).await
    }

    async fn undo_to_mark(&self) -> Result<()> {
        self.batch(&format!("ROLLBACK TO SAVEPOINT {MARK}")).await
    }

    async fn release_mark(&self) -> Result<()> {
        self.batch(&format!("RELEASE SAVEPOINT {MARK}")).await
    }
}

impl PgSession {
    async fn batch(&self, sql: &str) -> Result<()> {
        self.alive()?;
        self.client
            .batch_execute(sql)
            .await
            .map_err(|e| self.map(&e))
    }
}
