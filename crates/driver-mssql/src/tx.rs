//! Transactions the user commits or rolls back. `@@TRANCOUNT` says whether one is open, and
//! `XACT_STATE()` whether it can still be committed.

use crate::session::{MsSqlSession, int};
use async_trait::async_trait;
use treasury_core::tx::{MARK, Transactions, TxStatus};
use treasury_core::{Error, Result};

impl MsSqlSession {
    /// Runs batch `sql` on the session's connection.
    async fn run_batch(&self, sql: &str) -> Result<()> {
        self.alive()?;
        let mut guard = self.client.lock().await;
        let client = guard
            .as_mut()
            .ok_or_else(|| Error::protocol("The connection is closed."))?;
        MsSqlSession::batch(client, sql)
            .await
            .map_err(|e| self.map(&e, None))
    }
}

#[async_trait]
impl Transactions for MsSqlSession {
    async fn status(&self) -> Result<TxStatus> {
        self.alive()?;
        let mut guard = self.client.lock().await;
        let client = guard
            .as_mut()
            .ok_or_else(|| Error::protocol("The connection is closed."))?;
        let rows = client
            .simple_query("SELECT CAST(@@TRANCOUNT AS bigint), CAST(XACT_STATE() AS bigint)")
            .await
            .map_err(|e| self.map(&e, None))?
            .into_first_result()
            .await
            .map_err(|e| self.map(&e, None))?;
        let row = rows.first();
        let open = row.and_then(|r| int(r, 0)).unwrap_or(0) > 0;
        // -1: a transaction that can only be rolled back.
        let doomed = row.and_then(|r| int(r, 1)) == Some(-1);
        Ok(match (open, doomed) {
            (_, true) => TxStatus::Failed,
            (true, false) => TxStatus::Open,
            (false, false) => TxStatus::Idle,
        })
    }

    async fn begin(&self) -> Result<()> {
        self.run_batch("BEGIN TRANSACTION").await
    }

    async fn commit(&self) -> Result<()> {
        // A BEGIN TRANSACTION typed inside the open one nests; each level needs a COMMIT.
        self.run_batch("WHILE @@TRANCOUNT > 0 COMMIT TRANSACTION")
            .await
    }

    async fn rollback(&self) -> Result<()> {
        self.run_batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION")
            .await
    }

    async fn mark(&self) -> Result<()> {
        self.run_batch(&format!("SAVE TRANSACTION {MARK}")).await
    }

    async fn undo_to_mark(&self) -> Result<()> {
        self.run_batch(&format!("ROLLBACK TRANSACTION {MARK}"))
            .await
    }

    /// SQL Server keeps savepoints until the transaction ends; there is nothing to release.
    async fn release_mark(&self) -> Result<()> {
        Ok(())
    }
}
