//! Where a session looks up names a statement does not qualify: its current database and
//! schema. Each editor tab picks its own; the runtime moves the shared session there before the
//! tab's statements run.

use crate::error::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// A session's current database and schema. A field that is `None` is not chosen: the
/// connection's default stays.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Scope {
    /// The database: a MySQL schema, a SQL Server or MongoDB database, a Redis database number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// The schema within the database, on engines with a default schema to choose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
}

impl Scope {
    /// A scope that chooses only a database.
    pub fn database(name: impl Into<String>) -> Self {
        Self {
            database: Some(name.into()),
            schema: None,
        }
    }

    /// A scope that chooses only a schema.
    pub fn schema(name: impl Into<String>) -> Self {
        Self {
            database: None,
            schema: Some(name.into()),
        }
    }

    /// `self`, with the fields `over` chooses replaced by its choice.
    #[must_use]
    pub fn overlaid(&self, over: &Scope) -> Scope {
        Scope {
            database: over.database.clone().or_else(|| self.database.clone()),
            schema: over.schema.clone().or_else(|| self.schema.clone()),
        }
    }
}

/// What a session's scope can be moved to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeSupport {
    /// The database can be switched on the open connection.
    pub databases: bool,
    /// The default schema can be switched.
    pub schemas: bool,
}

/// How a statement moves the session it runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "to", rename_all = "snake_case")]
pub enum ScopeChange {
    /// To this database or schema: `USE shop`, `SET search_path TO sales`, Redis `SELECT 2`.
    To(Scope),
    /// Somewhere Treasury does not follow: `RESET ALL`, `USE DEFAULT`, a computed path.
    Unknown,
}

/// Moving a session between databases and schemas; [`crate::driver::Capabilities::scope`] says
/// which of the two it can switch.
#[async_trait]
pub trait Scoping: Send + Sync {
    /// The databases the session can switch to, by name.
    async fn databases(&self) -> Result<Vec<String>>;

    /// The schemas of the session's database that can be made the default.
    async fn schemas(&self) -> Result<Vec<String>>;

    /// Where names resolve now.
    async fn current(&self) -> Result<Scope>;

    /// Moves the session to `scope`. A field that is `None` stays as it is.
    async fn enter(&self, scope: &Scope) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_replaces_only_what_it_names() {
        let default = Scope {
            database: Some("shop".into()),
            schema: Some("public".into()),
        };
        assert_eq!(
            default.overlaid(&Scope::schema("sales")),
            Scope {
                database: Some("shop".into()),
                schema: Some("sales".into()),
            }
        );
        assert_eq!(default.overlaid(&Scope::default()), default);
    }

    #[test]
    fn scopes_travel_as_plain_objects() {
        let json = serde_json::to_value(Scope::database("shop")).unwrap();
        assert_eq!(json, serde_json::json!({"database": "shop"}));
        let change: ScopeChange =
            serde_json::from_value(serde_json::json!({"kind": "to", "to": {"schema": "s"}}))
                .unwrap();
        assert_eq!(change, ScopeChange::To(Scope::schema("s")));
    }
}
