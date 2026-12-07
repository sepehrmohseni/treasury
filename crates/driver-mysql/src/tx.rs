//! Transactions the user commits or rolls back. MySQL has no variable that says whether a
//! transaction is open, so a savepoint asks: outside a transaction it ends with the statement
//! that made it, and rolling back to it fails.

use crate::error;
use crate::session::MySqlSession;
use async_trait::async_trait;
use mysql_async::prelude::Queryable;
use treasury_core::Result;
use treasury_core::tx::{MARK, Transactions, TxStatus};

/// The savepoint that asks.
const PROBE: &str = "treasury_probe";
/// "SAVEPOINT does not exist".
const ER_SP_DOES_NOT_EXIST: u16 = 1305;

impl MySqlSession {
    /// Runs `sql` on the session's connection.
    async fn run(&self, sql: impl Into<String>) -> Result<()> {
        let sql: String = sql.into();
        let (host, port) = (self.host.clone(), self.port);
        self.with_conn(move |conn| {
            Box::pin(async move {
                conn.query_drop(sql)
                    .await
                    .map_err(|e| error::map(&e, &host, port, None))
            })
        })
        .await
    }
}

#[async_trait]
impl Transactions for MySqlSession {
    async fn status(&self) -> Result<TxStatus> {
        let (host, port) = (self.host.clone(), self.port);
        self.with_conn(move |conn| {
            Box::pin(async move {
                let map = |e: &mysql_async::Error| error::map(e, &host, port, None);
                conn.query_drop(format!("SAVEPOINT {PROBE}"))
                    .await
                    .map_err(|e| map(&e))?;
                match conn
                    .query_drop(format!("ROLLBACK TO SAVEPOINT {PROBE}"))
                    .await
                {
                    Ok(()) => {
                        conn.query_drop(format!("RELEASE SAVEPOINT {PROBE}"))
                            .await
                            .map_err(|e| map(&e))?;
                        Ok(TxStatus::Open)
                    }
                    Err(mysql_async::Error::Server(e)) if e.code == ER_SP_DOES_NOT_EXIST => {
                        Ok(TxStatus::Idle)
                    }
                    Err(e) => Err(map(&e)),
                }
            })
        })
        .await
    }

    async fn begin(&self) -> Result<()> {
        self.run("START TRANSACTION").await
    }

    async fn commit(&self) -> Result<()> {
        self.run("COMMIT").await
    }

    async fn rollback(&self) -> Result<()> {
        self.run("ROLLBACK").await
    }

    async fn mark(&self) -> Result<()> {
        self.run(format!("SAVEPOINT {MARK}")).await
    }

    async fn undo_to_mark(&self) -> Result<()> {
        self.run(format!("ROLLBACK TO SAVEPOINT {MARK}")).await
    }

    async fn release_mark(&self) -> Result<()> {
        self.run(format!("RELEASE SAVEPOINT {MARK}")).await
    }
}
