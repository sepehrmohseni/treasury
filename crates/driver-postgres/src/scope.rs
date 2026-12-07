//! The default schema of a session. The database is the connection's own: PostgreSQL cannot
//! switch databases on an open connection.

use crate::session::PgSession;
use async_trait::async_trait;
use treasury_core::scope::{Scope, Scoping};
use treasury_core::{Error, Result};

/// `name` as a quoted identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The entries of a `search_path` setting as `SHOW search_path` prints it, unquoted where they
/// were quoted. `$user` stays as written.
fn entries(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                chars.next();
                cur.push('"');
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => out.push(std::mem::take(&mut cur)),
            c if c.is_whitespace() && !in_quotes => {}
            c => cur.push(c),
        }
    }
    out.push(cur);
    out.retain(|e| !e.is_empty());
    out
}

/// The `search_path` that makes `schema` the default and keeps the rest of `original` after it,
/// so functions and types in `public` and extension schemas still resolve.
pub(crate) fn search_path(schema: &str, original: &str) -> String {
    let mut path = vec![quoted(schema)];
    path.extend(
        entries(original)
            .into_iter()
            .filter(|e| e != schema)
            .map(|e| quoted(&e)),
    );
    path.join(", ")
}

impl PgSession {
    /// The `search_path` the session started with.
    async fn original_path(&self) -> Result<String> {
        if let Some(p) = self.original_path.lock().await.clone() {
            return Ok(p);
        }
        let row = self
            .meta_one("SELECT current_setting('search_path')", &[])
            .await?
            .ok_or_else(|| Error::protocol("no search_path"))?;
        let path: String = self.col(&row, 0)?;
        *self.original_path.lock().await = Some(path.clone());
        Ok(path)
    }
}

#[async_trait]
impl Scoping for PgSession {
    async fn databases(&self) -> Result<Vec<String>> {
        Ok(self.current().await?.database.into_iter().collect())
    }

    async fn schemas(&self) -> Result<Vec<String>> {
        let rows = self
            .meta(
                "SELECT nspname::text FROM pg_namespace \
                 WHERE nspname !~ '^pg_(toast|temp_|toast_temp_)' \
                   AND has_schema_privilege(oid, 'USAGE') \
                 ORDER BY nspname",
                &[],
            )
            .await?;
        rows.iter().map(|r| self.col(r, 0)).collect()
    }

    async fn current(&self) -> Result<Scope> {
        let row = self
            .meta_one(
                "SELECT current_database()::text, current_schema()::text",
                &[],
            )
            .await?
            .ok_or_else(|| Error::protocol("no current schema"))?;
        Ok(Scope {
            database: self.col(&row, 0)?,
            schema: self.col(&row, 1)?,
        })
    }

    async fn enter(&self, scope: &Scope) -> Result<()> {
        if let Some(db) = &scope.database {
            let here = self.current().await?.database;
            if here.as_deref() != Some(db.as_str()) {
                return Err(Error::unsupported(
                    "PostgreSQL works in one database per connection. Add a connection for the other database.",
                ));
            }
        }
        if let Some(schema) = &scope.schema {
            let original = self.original_path().await?;
            let sql = format!("SET search_path TO {}", search_path(schema, &original));
            self.timed(self.client.batch_execute(&sql)).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_schema_comes_first_and_the_rest_stays() {
        assert_eq!(
            search_path("sales", "\"$user\", public"),
            "\"sales\", \"$user\", \"public\""
        );
        assert_eq!(
            search_path("public", "\"$user\", public"),
            "\"public\", \"$user\""
        );
        assert_eq!(search_path("a\"b", ""), "\"a\"\"b\"");
        assert_eq!(
            search_path("x", "\"My Schema\", \"q\"\"t\""),
            "\"x\", \"My Schema\", \"q\"\"t\""
        );
    }
}
