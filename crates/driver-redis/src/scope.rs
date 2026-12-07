//! The numbered database commands run in. A cluster has only database 0, so it has nothing to
//! switch.

use crate::session::RedisSession;
use async_trait::async_trait;
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use treasury_core::scope::{Scope, Scoping};
use treasury_core::{Error, Result};

/// The databases a server has when it does not say: Redis starts with 16.
const DEFAULT_DATABASES: i64 = 16;

/// `name` as a database number.
pub(crate) fn number(name: &str) -> Result<i64> {
    name.trim()
        .strip_prefix("db")
        .unwrap_or(name.trim())
        .parse::<i64>()
        .ok()
        .filter(|n| *n >= 0)
        .ok_or_else(|| {
            Error::config(
                Some("database"),
                format!("Redis databases are numbered from 0; \"{name}\" is not a number."),
            )
        })
}

#[async_trait]
impl Scoping for RedisSession {
    async fn databases(&self) -> Result<Vec<String>> {
        if self.cluster() {
            return Ok(vec!["0".into()]);
        }
        let mut conn = self.conn().await;
        // CONFIG is often closed to application users; the keyspace then shows the ones in use.
        let count = self
            .meta::<Vec<String>>(&mut conn, redis::cmd("CONFIG").arg("GET").arg("databases"))
            .await
            .ok()
            .and_then(|reply| reply.get(1).and_then(|n| n.parse::<i64>().ok()));
        let mut dbs: BTreeSet<i64> = (0..count.unwrap_or(DEFAULT_DATABASES)).collect();
        if count.is_none()
            && let Ok(info) = self
                .meta::<String>(&mut conn, redis::cmd("INFO").arg("keyspace"))
                .await
        {
            dbs.extend(
                info.lines()
                    .filter_map(|l| l.split_once(':'))
                    .filter_map(|(name, _)| name.strip_prefix("db")?.parse::<i64>().ok()),
            );
        }
        dbs.insert(self.db);
        dbs.insert(self.selected.load(Ordering::SeqCst));
        Ok(dbs.into_iter().map(|n| n.to_string()).collect())
    }

    async fn schemas(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn current(&self) -> Result<Scope> {
        Ok(Scope::database(self.selected_db().unwrap_or(0).to_string()))
    }

    async fn enter(&self, scope: &Scope) -> Result<()> {
        let Some(name) = &scope.database else {
            return Ok(());
        };
        let n = number(name)?;
        if self.cluster() && n != 0 {
            return Err(Error::unsupported("A Redis cluster has only database 0."));
        }
        self.selected.store(n, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn databases_are_numbers() {
        assert_eq!(number("3").unwrap(), 3);
        assert_eq!(number("db2").unwrap(), 2);
        assert!(number("-1").is_err());
        assert!(number("shop").is_err());
    }
}
