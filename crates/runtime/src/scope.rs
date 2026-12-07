//! Each editor tab works in its own database or schema, while the tabs of a connection share
//! its two sessions. Before a tab's statement, plan, row count or edit, the session is moved to
//! the tab's scope, unless it is there already; the move and the start of the work happen under
//! one lock, so another tab cannot move the session in between.

use crate::{Live, Runtime};
use treasury_core::Result;
use treasury_core::analyze::Flags;
use treasury_core::config::ConnectionId;
use treasury_core::driver::Session;
use treasury_core::scope::{Scope, ScopeChange};
use treasury_ipc::ScopeChoices;

/// One of a connection's two sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    /// The user's statements.
    Session,
    /// Plans, row counts and the tree.
    Meta,
}

/// Where a session is, as far as Treasury knows: `None` when unknown. Holding it keeps the
/// session there.
pub(crate) type Applied<'a> = tokio::sync::MutexGuard<'a, Option<Scope>>;

impl Live {
    fn side(&self, side: Side) -> (&dyn Session, &tokio::sync::Mutex<Option<Scope>>) {
        match side {
            Side::Session => (self.session.as_ref(), &self.session_scope),
            Side::Meta => (self.meta.as_ref(), &self.meta_scope),
        }
    }

    /// The part of `scope` this connection can switch.
    fn switchable(&self, mut scope: Scope) -> Option<Scope> {
        let support = self.session.capabilities().scope?;
        if !support.databases {
            scope.database = None;
        }
        if !support.schemas {
            scope.schema = None;
        }
        Some(scope)
    }

    /// Where a tab that chose `chosen` works: its choice over the connection's default.
    pub(crate) fn wanted(&self, chosen: Option<&Scope>) -> Option<Scope> {
        let base = self.default_scope.clone().unwrap_or_default();
        self.switchable(chosen.map_or(base.clone(), |c| base.overlaid(c)))
    }

    /// The scope a session starts in.
    pub(crate) fn initial(&self) -> Option<Scope> {
        self.wanted(None)
    }

    /// Moves `side` to the scope `chosen` asks for, unless it is there, and keeps it there
    /// while the returned lock is held.
    pub(crate) async fn enter(&self, side: Side, chosen: Option<&Scope>) -> Result<Applied<'_>> {
        let (session, gate) = self.side(side);
        let mut applied = gate.lock().await;
        if let (Some(want), Some(scoping)) = (self.wanted(chosen), session.scoping())
            && applied.as_ref() != Some(&want)
        {
            *applied = None;
            scoping.enter(&want).await?;
            *applied = Some(want);
        }
        Ok(applied)
    }
}

/// What a statement with `flags`, once started, did to the scope its session was in.
pub(crate) fn after(live: &Live, applied: &mut Applied<'_>, flags: &Flags) {
    if flags.transaction.is_some() {
        // A rollback undoes a SET made inside the transaction.
        **applied = None;
        return;
    }
    match &flags.scope {
        Some(ScopeChange::To(to)) => {
            let moved = applied.clone().unwrap_or_default().overlaid(to);
            **applied = live.switchable(moved);
        }
        Some(ScopeChange::Unknown) => **applied = None,
        None => {}
    }
}

impl Runtime {
    /// The databases and schemas connection `id` can switch to.
    pub async fn scopes(&self, id: &ConnectionId) -> Result<ScopeChoices> {
        let live = self.live(id).await?;
        let (Some(support), Some(scoping)) =
            (live.session.capabilities().scope, live.meta.scoping())
        else {
            return Ok(ScopeChoices::default());
        };
        Ok(ScopeChoices {
            databases: if support.databases {
                scoping.databases().await?
            } else {
                Vec::new()
            },
            schemas: if support.schemas {
                scoping.schemas().await?
            } else {
                Vec::new()
            },
        })
    }
}
