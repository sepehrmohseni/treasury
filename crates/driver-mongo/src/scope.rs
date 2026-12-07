//! The database commands run against when they do not name one with `"$db"`. MongoDB keeps no
//! such state on the server, so switching only changes what Treasury sends.

use crate::session::MongoSession;
use async_trait::async_trait;
use std::sync::PoisonError;
use treasury_core::Result;
use treasury_core::scope::{Scope, Scoping};

impl MongoSession {
    /// The database of commands that name none.
    pub(crate) fn default_db(&self) -> String {
        self.default_db
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl Scoping for MongoSession {
    async fn databases(&self) -> Result<Vec<String>> {
        self.database_names().await
    }

    async fn schemas(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn current(&self) -> Result<Scope> {
        Ok(Scope::database(self.default_db()))
    }

    async fn enter(&self, scope: &Scope) -> Result<()> {
        if let Some(db) = &scope.database {
            *self
                .default_db
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = db.clone();
        }
        Ok(())
    }
}
