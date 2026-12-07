//! The current database of a session. SQL Server has no session default schema to choose: each
//! user's default schema is set on the server.

use crate::session::{MsSqlSession, cell};
use async_trait::async_trait;
use treasury_core::scope::{Scope, Scoping};
use treasury_core::{Error, Result};

/// `name` as a bracketed identifier.
pub(crate) fn bracketed(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

#[async_trait]
impl Scoping for MsSqlSession {
    async fn databases(&self) -> Result<Vec<String>> {
        let rows = self
            .meta(
                "SELECT name FROM sys.databases WHERE HAS_DBACCESS(name) = 1 AND state = 0 ORDER BY name",
                &[],
            )
            .await?;
        Ok(rows.iter().filter_map(|r| cell(r, 0)).collect())
    }

    async fn schemas(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn current(&self) -> Result<Scope> {
        let rows = self.meta("SELECT DB_NAME()", &[]).await?;
        Ok(Scope {
            database: rows.first().and_then(|r| cell(r, 0)),
            schema: None,
        })
    }

    async fn enter(&self, scope: &Scope) -> Result<()> {
        let Some(db) = &scope.database else {
            return Ok(());
        };
        // A plain batch: run through sp_executesql, as parameterised queries are, USE would only
        // last until that call returns.
        let sql = format!("USE {}", bracketed(db));
        self.alive()?;
        let mut guard = self.client.lock().await;
        let client = guard.as_mut().ok_or_else(|| self.lost())?;
        match tokio::time::timeout(self.metadata_timeout, Self::batch(client, &sql)).await {
            Ok(r) => r.map_err(|e| self.map(&e, Some(&sql))),
            Err(_) => {
                let _ = client.cancel_query().await;
                Err(Error::timeout(self.metadata_timeout))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_bracketed() {
        assert_eq!(bracketed("shop"), "[shop]");
        assert_eq!(bracketed("a]b"), "[a]]b]");
    }
}
