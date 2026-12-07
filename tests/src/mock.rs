//! An in-memory engine for testing the conformance suite and the core runtime without a server.
//!
//! It understands a few commands: `rows N` (N integers counting from 1, produced lazily),
//! `sleep S` (cancellable), `syntax` (a syntax error at position 3), `write` (refused while
//! read-only), `denied` (a permission error), `types` (one row of assorted values), `where`
//! (the session's database), `use D` (moves the session to database `main` or `sales`) and
//! `rollback`.
//!
//! The rows of `rows N` come from a table `numbers` keyed by its column `n`, so they can be
//! edited; applied changes are kept for the test to read back, those applied in a transaction
//! once it commits. A changeset holding the text `refused` fails, and one holding `slow` takes
//! 400 ms. Rows can be imported into table `people` (`id`, `Name`, `born`, `active`).

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;
use treasury_core::analyze::{
    Analyzer, Classified, CountPlan, Destructive, EditSource, Flags, LimitPlan, Placeholder,
    Projected, StatementClass, TxControl,
};
use treasury_core::config::{ConnectionConfig, Endpoint, Engine, SecretSlot};
use treasury_core::driver::{
    Cancel, CancelMethod, Capabilities, ConnectContext, Driver, Edit, Execute, Explain,
    ExplainSupport, Health, Introspect, QueryLanguage, ReadOnlyEnforcement, ServerInfo, Session,
    SqlDialect,
};
use treasury_core::edit::{Changeset, RowChange, TableRef};
use treasury_core::error::ServerMessage;
use treasury_core::exec::{Column, ExecEvent, ExecRequest, ExecStream, ValueKind};
use treasury_core::health::{Metric, MetricSet, MetricStatus, MetricValue};
use treasury_core::plan::{ExplainMode, Plan, PlanNode};
use treasury_core::schema::{
    ChildPage, ChildQuery, ColumnInfo, ObjectDetails, ObjectKind, ObjectNode, ObjectPath,
};
use treasury_core::scope::{Scope, ScopeChange, ScopeSupport, Scoping};
use treasury_core::tx::{Transactions, TxStatus};
use treasury_core::value::{Blob, Date, Value};
use treasury_core::{Error, ErrorKind, Result};

/// The password the mock accepts.
pub const PASSWORD: &str = "right";

/// The "server": shared by every session of one driver, so a restart breaks them all.
#[derive(Default)]
pub struct MockServer {
    generation: AtomicU64,
    applied: Mutex<Vec<Changeset>>,
    /// The database each changeset was applied in.
    applied_in: Mutex<Vec<String>>,
    /// Every database a session was moved to by Treasury, in order.
    entered: Mutex<Vec<String>>,
    /// `write` statements kept: run outside a transaction, or committed in one.
    kept: AtomicU64,
}

/// The mock driver.
#[derive(Default, Clone)]
pub struct MockDriver {
    server: Arc<MockServer>,
}

impl MockDriver {
    /// Simulates a server restart: every open session loses its connection.
    pub fn restart(&self) {
        self.server.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// The database of each changeset applied so far, oldest first.
    pub fn applied_in(&self) -> Vec<String> {
        self.server
            .applied_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every database Treasury moved a session to, oldest first.
    pub fn entered(&self) -> Vec<String> {
        self.server
            .entered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// How many `write` statements were kept: run outside a transaction, or committed.
    pub fn kept(&self) -> u64 {
        self.server.kept.load(Ordering::SeqCst)
    }

    /// Every changeset applied so far, oldest first.
    pub fn applied(&self) -> Vec<Changeset> {
        self.server
            .applied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl Driver for MockDriver {
    fn engine(&self) -> Engine {
        Engine::Postgres
    }

    async fn connect(
        &self,
        config: &ConnectionConfig,
        ctx: ConnectContext,
    ) -> Result<Arc<dyn Session>> {
        if let Endpoint::Host { host, port: 1 } = &config.endpoint {
            return Err(Error::network(
                host,
                1,
                &std::io::Error::from(std::io::ErrorKind::ConnectionRefused),
            ));
        }
        let pw = ctx.secrets.secret(SecretSlot::Password)?;
        if pw
            .as_ref()
            .map(|p| secrecy::ExposeSecret::expose_secret(p).to_owned())
            .as_deref()
            != Some(PASSWORD)
        {
            return Err(Error::new(
                ErrorKind::Auth,
                "password authentication failed",
            ));
        }
        Ok(Arc::new(MockSession {
            server: self.server.clone(),
            generation: self.server.generation.load(Ordering::SeqCst),
            closed: AtomicBool::new(false),
            read_only: AtomicBool::new(ctx.read_only),
            cancel: Arc::new(Notify::new()),
            database: Arc::new(Mutex::new("main".into())),
            tx: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
            mark: Mutex::new(None),
        }))
    }
}

struct MockSession {
    server: Arc<MockServer>,
    generation: u64,
    closed: AtomicBool,
    read_only: AtomicBool,
    cancel: Arc<Notify>,
    /// The database statements run in.
    database: Arc<Mutex<String>>,
    /// The open transaction: the `write` statements in it, and whether one failed in it.
    tx: Mutex<Option<(u64, bool)>>,
    /// Changesets applied in the open transaction, kept by its commit.
    pending: Mutex<Vec<Changeset>>,
    /// The writes and pending changesets at the mark.
    mark: Mutex<Option<(u64, usize)>>,
}

/// The mock server's databases.
const DATABASES: &[&str] = &["main", "sales"];

impl MockSession {
    fn database(&self) -> String {
        self.database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn alive(&self) -> Result<()> {
        if self.closed.load(Ordering::SeqCst)
            || self.server.generation.load(Ordering::SeqCst) != self.generation
        {
            return Err(Error::network(
                "mock",
                5432,
                &std::io::Error::from(std::io::ErrorKind::ConnectionReset),
            ));
        }
        Ok(())
    }
}

struct MockAnalyzer;

impl Analyzer for MockAnalyzer {
    fn classify(&self, script: &str) -> Vec<Classified> {
        let mut flags = Flags::default();
        let class = if script.trim().starts_with("write") {
            StatementClass::Write
        } else if script.trim().starts_with("ddl") {
            StatementClass::Ddl
        } else if script.trim().starts_with("drop") {
            // Like DROP TABLE: it throws data away.
            flags.destructive = Some(Destructive::Drop);
            StatementClass::Ddl
        } else if let Some(db) = script.trim().strip_prefix("use ") {
            flags.scope = Some(ScopeChange::To(Scope::database(db.trim())));
            StatementClass::Read
        } else if script.trim() == "rollback" {
            flags.transaction = Some(TxControl::Rollback);
            StatementClass::Read
        } else if script.trim() == "begin" {
            flags.transaction = Some(TxControl::Begin { read_write: None });
            StatementClass::Read
        } else if script.trim() == "commit" {
            flags.transaction = Some(TxControl::Commit);
            StatementClass::Read
        } else if script.trim() == "boom" {
            // A change the server refuses, which spoils an open transaction.
            StatementClass::Write
        } else {
            StatementClass::Read
        };
        vec![Classified {
            range: 0..script.len(),
            class,
            flags,
            summary: script.split_whitespace().next().unwrap_or("").to_owned(),
            reason: None,
        }]
    }
    fn limit(&self, _: &str, _: u64) -> LimitPlan {
        LimitPlan::StopFetching
    }
    fn count(&self, _: &str) -> CountPlan {
        CountPlan::NotApplicable
    }
    fn placeholders(&self, _: &str) -> Vec<Placeholder> {
        Vec::new()
    }
    fn edit_source(&self, statement: &str) -> std::result::Result<EditSource, String> {
        if statement.trim().starts_with("rows") {
            Ok(EditSource {
                table: TableRef {
                    schema: None,
                    table: "numbers".into(),
                },
                items: vec![Projected::Column("n".into())],
            })
        } else {
            Err("Only `rows N` can be edited.".into())
        }
    }
}

#[async_trait]
impl Session for MockSession {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            language: QueryLanguage::Sql(SqlDialect::Postgres),
            introspect: true,
            ddl: false,
            explain: Some(ExplainSupport { analyze: true }),
            cancel: CancelMethod::Native,
            health: true,
            edit: true,
            transactions: true,
            read_only: ReadOnlyEnforcement::Server,
            multiple_results: false,
            scope: Some(ScopeSupport {
                databases: true,
                schemas: false,
            }),
        }
    }

    fn analyzer(&self) -> &dyn Analyzer {
        &MockAnalyzer
    }

    async fn ping(&self) -> Result<Duration> {
        self.alive()?;
        Ok(Duration::from_micros(50))
    }

    async fn server_info(&self) -> Result<ServerInfo> {
        self.alive()?;
        Ok(ServerInfo {
            product: "Mock".into(),
            version: "1.0".into(),
            details: Vec::new(),
        })
    }

    async fn set_read_only(&self, read_only: bool) -> Result<()> {
        self.alive()?;
        self.read_only.store(read_only, Ordering::SeqCst);
        Ok(())
    }

    async fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn execute(&self) -> Option<&dyn Execute> {
        Some(self)
    }

    fn cancel(&self) -> Option<&dyn Cancel> {
        Some(self)
    }

    fn edit(&self) -> Option<&dyn Edit> {
        Some(self)
    }

    fn introspect(&self) -> Option<&dyn Introspect> {
        Some(self)
    }

    fn explain(&self) -> Option<&dyn Explain> {
        Some(self)
    }

    fn health(&self) -> Option<&dyn Health> {
        Some(self)
    }

    fn scoping(&self) -> Option<&dyn Scoping> {
        Some(self)
    }

    fn transactions(&self) -> Option<&dyn Transactions> {
        Some(self)
    }
}

impl MockSession {
    fn tx(&self) -> std::sync::MutexGuard<'_, Option<(u64, bool)>> {
        self.tx.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Vec<Changeset>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark(&self) -> std::sync::MutexGuard<'_, Option<(u64, usize)>> {
        self.mark.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the open transaction, keeping its writes when `keep` and it did not fail.
    fn end(&self, keep: bool) {
        let pending = std::mem::take(&mut *self.pending());
        *self.mark() = None;
        if let Some((writes, failed)) = self.tx().take()
            && keep
            && !failed
        {
            self.server.kept.fetch_add(writes, Ordering::SeqCst);
            self.server
                .applied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(pending);
        }
    }
}

#[async_trait]
impl Transactions for MockSession {
    async fn status(&self) -> Result<TxStatus> {
        self.alive()?;
        Ok(match *self.tx() {
            None => TxStatus::Idle,
            Some((_, false)) => TxStatus::Open,
            Some((_, true)) => TxStatus::Failed,
        })
    }

    async fn begin(&self) -> Result<()> {
        self.alive()?;
        self.tx().get_or_insert((0, false));
        Ok(())
    }

    async fn commit(&self) -> Result<()> {
        self.alive()?;
        self.end(true);
        Ok(())
    }

    async fn rollback(&self) -> Result<()> {
        self.alive()?;
        self.end(false);
        Ok(())
    }

    async fn mark(&self) -> Result<()> {
        self.alive()?;
        let Some((writes, _)) = *self.tx() else {
            return Err(Error::new(
                ErrorKind::Server,
                "SAVEPOINT can only be used in transaction blocks",
            ));
        };
        let at = self.pending().len();
        *self.mark() = Some((writes, at));
        Ok(())
    }

    async fn undo_to_mark(&self) -> Result<()> {
        self.alive()?;
        let Some((writes, at)) = *self.mark() else {
            return Err(Error::new(ErrorKind::Server, "savepoint does not exist"));
        };
        self.pending().truncate(at);
        if let Some(tx) = &mut *self.tx() {
            *tx = (writes, false);
        }
        Ok(())
    }

    async fn release_mark(&self) -> Result<()> {
        self.alive()?;
        *self.mark() = None;
        Ok(())
    }
}

#[async_trait]
impl Scoping for MockSession {
    async fn databases(&self) -> Result<Vec<String>> {
        self.alive()?;
        Ok(DATABASES.iter().map(|d| (*d).to_owned()).collect())
    }

    async fn schemas(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn current(&self) -> Result<Scope> {
        self.alive()?;
        Ok(Scope::database(self.database()))
    }

    async fn enter(&self, scope: &Scope) -> Result<()> {
        self.alive()?;
        if let Some(db) = &scope.database {
            if !DATABASES.contains(&db.as_str()) {
                return Err(Error::new(
                    ErrorKind::Server,
                    format!("unknown database {db}"),
                ));
            }
            db.clone_into(&mut self.database.lock().unwrap_or_else(PoisonError::into_inner));
            self.server
                .entered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(db.clone());
        }
        Ok(())
    }
}

/// A plan of one scan of the statement's text, saying whether the session was read-only.
#[async_trait]
impl Explain for MockSession {
    async fn explain(&self, statement: &str, mode: ExplainMode) -> Result<Plan> {
        self.alive()?;
        let read_only = self.read_only.load(Ordering::SeqCst);
        let measured = mode == ExplainMode::Analyze;
        Ok(Plan {
            mode,
            root: PlanNode {
                operator: "Mock Scan".into(),
                target: Some(statement.trim().to_owned()),
                estimated_rows: Some(10.0),
                actual_rows: measured.then_some(7.0),
                cost: Some(1.5),
                time_ms: measured.then_some(0.25),
                properties: vec![(
                    "Session".into(),
                    if read_only { "read-only" } else { "read-write" }.into(),
                )],
                children: Vec::new(),
            },
            raw: format!("mock plan of {statement}"),
        })
    }
}

/// Two light figures, one of them out of reach, and the largest tables as the heavy one.
#[async_trait]
impl Health for MockSession {
    async fn metrics(&self, set: MetricSet) -> Result<Vec<Metric>> {
        self.alive()?;
        let metric = |id: &str, label: &str, group: &str, status| Metric {
            id: id.into(),
            label: label.into(),
            group: group.into(),
            status,
        };
        Ok(match set {
            MetricSet::Light => vec![
                metric(
                    "sessions",
                    "Sessions",
                    "Activity",
                    MetricStatus::Ok {
                        value: MetricValue::Count(3),
                    },
                ),
                metric(
                    "replication",
                    "Replication",
                    "Replication",
                    MetricStatus::NeedsGrant {
                        grant: "pg_monitor".into(),
                    },
                ),
            ],
            MetricSet::Heavy => vec![metric(
                "largest_tables",
                "Largest tables",
                "Storage",
                MetricStatus::Ok {
                    value: MetricValue::Table {
                        columns: vec!["Table".into(), "Size".into()],
                        rows: vec![vec!["numbers".into(), "8 kB".into()]],
                    },
                },
            )],
        })
    }
}

fn int_col(name: &str) -> Column {
    Column::new(name, "int8", ValueKind::Integer)
}

fn fail(e: Error) -> ExecStream {
    stream::once(async move { Err(e) }).boxed()
}

#[async_trait]
impl Execute for MockSession {
    async fn execute(&self, req: ExecRequest) -> Result<ExecStream> {
        self.alive()?;
        let mut words = req.text.split_whitespace();
        let cmd = words.next().unwrap_or("");
        let arg: u64 = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
        Ok(match cmd {
            "rows" => {
                let start = stream::iter([Ok(ExecEvent::ResultStart(vec![int_col("n")]))]);
                let batches = stream::unfold(1u64, move |next| async move {
                    if next > arg {
                        return None;
                    }
                    let end = (next + 999).min(arg);
                    let rows = (next..=end)
                        .map(|i| vec![Value::I64(i64::try_from(i).unwrap_or(i64::MAX))])
                        .collect();
                    Some((Ok(ExecEvent::Rows(rows)), end + 1))
                });
                let end = stream::iter([Ok(ExecEvent::ResultEnd {
                    affected: None,
                    truncated: false,
                })]);
                start.chain(batches).chain(end).boxed()
            }
            "sleep" => {
                let wait = Duration::from_secs(arg);
                let limit = req.timeout;
                let cancel = self.cancel.clone();
                let outcome = async move {
                    tokio::select! {
                        () = tokio::time::sleep(wait) => Ok(ExecEvent::ResultEnd { affected: None, truncated: false }),
                        () = cancel.notified() => Err(Error::cancelled()),
                        () = tokio::time::sleep(limit.unwrap_or(Duration::MAX / 4)), if limit.is_some() => {
                            Err(Error::timeout(limit.unwrap_or_default()))
                        }
                    }
                };
                stream::once(outcome).boxed()
            }
            "syntax" => fail(Error::new(ErrorKind::Syntax, "syntax error").with_server(
                ServerMessage {
                    code: Some("42601".into()),
                    message: "syntax error at or near \"x\"".into(),
                    position: Some(3),
                },
            )),
            "write" => {
                if self.read_only.load(Ordering::SeqCst) {
                    fail(Error::new(
                        ErrorKind::ReadOnly,
                        "cannot execute in a read-only transaction",
                    ))
                } else if matches!(*self.tx(), Some((_, true))) {
                    fail(Error::new(
                        ErrorKind::Server,
                        "current transaction is aborted",
                    ))
                } else {
                    match &mut *self.tx() {
                        Some((writes, _)) => *writes += 1,
                        None => {
                            self.server.kept.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    stream::iter([Ok(ExecEvent::ResultEnd {
                        affected: Some(1),
                        truncated: false,
                    })])
                    .boxed()
                }
            }
            "boom" => {
                if let Some((_, failed)) = &mut *self.tx() {
                    *failed = true;
                }
                fail(Error::new(ErrorKind::Server, "division by zero"))
            }
            "begin" => {
                self.tx().get_or_insert((0, false));
                stream::iter([Ok(ExecEvent::ResultEnd {
                    affected: None,
                    truncated: false,
                })])
                .boxed()
            }
            "commit" => {
                self.end(true);
                stream::iter([Ok(ExecEvent::ResultEnd {
                    affected: None,
                    truncated: false,
                })])
                .boxed()
            }
            // Like a server reporting a DDL statement: done, with a count of 0.
            "ddl" | "drop" => stream::iter([Ok(ExecEvent::ResultEnd {
                affected: Some(0),
                truncated: false,
            })])
            .boxed(),
            "denied" => fail(Error::new(
                ErrorKind::Permission {
                    grant: Some("SELECT".into()),
                },
                "permission denied",
            )),
            "types" => stream::iter([
                Ok(ExecEvent::ResultStart(vec![
                    Column::new("b", "bool", ValueKind::Bool),
                    int_col("i"),
                    Column::new("t", "text", ValueKind::Text),
                    Column::new("d", "date", ValueKind::Date),
                ])),
                Ok(ExecEvent::Rows(vec![vec![
                    Value::Bool(true),
                    Value::I64(-42),
                    Value::Text("héllo".into()),
                    Value::Date(Date { days: 19_782 }),
                ]])),
                Ok(ExecEvent::ResultEnd {
                    affected: None,
                    truncated: false,
                }),
            ])
            .boxed(),
            // Values the viewer lays out: XML, and binary data that is an image.
            "inspect" => stream::iter([
                Ok(ExecEvent::ResultStart(vec![
                    Column::new("x", "xml", ValueKind::Text),
                    Column::new("png", "bytea", ValueKind::Binary),
                    Column::new("raw", "bytea", ValueKind::Binary),
                ])),
                Ok(ExecEvent::Rows(vec![vec![
                    Value::Text("<a><b>1</b></a>".into()),
                    Value::Bytes(Blob::full(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec())),
                    Value::Bytes(Blob::full(vec![0, 1, 2])),
                ]])),
                Ok(ExecEvent::ResultEnd {
                    affected: None,
                    truncated: false,
                }),
            ])
            .boxed(),
            "setup" => stream::iter([Ok(ExecEvent::ResultEnd {
                affected: None,
                truncated: false,
            })])
            .boxed(),
            "rollback" => {
                self.end(false);
                stream::iter([Ok(ExecEvent::ResultEnd {
                    affected: None,
                    truncated: false,
                })])
                .boxed()
            }
            "where" => stream::iter([
                Ok(ExecEvent::ResultStart(vec![Column::new(
                    "database",
                    "text",
                    ValueKind::Text,
                )])),
                Ok(ExecEvent::Rows(vec![vec![Value::Text(self.database())]])),
                Ok(ExecEvent::ResultEnd {
                    affected: None,
                    truncated: false,
                }),
            ])
            .boxed(),
            "use" => {
                let db = req.text.split_whitespace().nth(1).unwrap_or("").to_owned();
                if DATABASES.contains(&db.as_str()) {
                    *self.database.lock().unwrap_or_else(PoisonError::into_inner) = db;
                    stream::iter([Ok(ExecEvent::ResultEnd {
                        affected: None,
                        truncated: false,
                    })])
                    .boxed()
                } else {
                    fail(Error::new(
                        ErrorKind::Server,
                        format!("unknown database {db}"),
                    ))
                }
            }
            _ => fail(Error::new(
                ErrorKind::Syntax,
                format!("unknown command {cmd}"),
            )),
        })
    }
}

#[async_trait]
impl Cancel for MockSession {
    async fn cancel(&self) -> Result<()> {
        self.cancel.notify_waiters();
        Ok(())
    }
}

#[async_trait]
impl Introspect for MockSession {
    async fn children(&self, parent: &ObjectPath, _: &ChildQuery) -> Result<ChildPage> {
        self.alive()?;
        let (kind, name) = match parent.0.len() {
            0 => (ObjectKind::Database, "db"),
            1 => (ObjectKind::Schema, "main"),
            2 => (ObjectKind::Table, "types"),
            _ => return Ok(ChildPage::default()),
        };
        Ok(ChildPage {
            nodes: vec![ObjectNode {
                path: parent.child(kind, name),
                kind,
                name: name.into(),
                expandable: kind != ObjectKind::Table,
                detail: None,
            }],
            next_cursor: None,
        })
    }

    async fn details(&self, path: &ObjectPath) -> Result<ObjectDetails> {
        self.alive()?;
        if path.leaf().map(|p| p.kind) != Some(ObjectKind::Table) {
            return Err(Error::unsupported("details of non-tables"));
        }
        let column = |name: &str, type_name: &str, kind: ValueKind, key: bool| ColumnInfo {
            name: name.into(),
            type_name: type_name.into(),
            kind,
            nullable: !key,
            default: None,
            comment: None,
            primary_key: key,
        };
        // `people` is a table rows are imported into; it is not listed in the tree.
        let columns = if path.leaf().is_some_and(|p| p.name == "people") {
            vec![
                column("id", "int8", ValueKind::Integer, true),
                column("Name", "text", ValueKind::Text, false),
                column("born", "date", ValueKind::Date, false),
                column("active", "bool", ValueKind::Bool, false),
            ]
        } else {
            vec![column("i", "int8", ValueKind::Integer, true)]
        };
        Ok(ObjectDetails {
            columns,
            ..ObjectDetails::default()
        })
    }

    async fn ddl(&self, _: &ObjectPath) -> Result<Option<String>> {
        Ok(None)
    }
}

#[async_trait]
impl Edit for MockSession {
    fn render(&self, changes: &Changeset) -> Result<Vec<String>> {
        changes.validate()?;
        Ok(changes.changes.iter().map(|c| format!("{c:?}")).collect())
    }

    async fn apply(&self, changes: &Changeset) -> Result<u64> {
        self.alive()?;
        changes.validate()?;
        if self.read_only.load(Ordering::SeqCst) {
            return Err(Error::new(
                ErrorKind::ReadOnly,
                "cannot execute in a read-only transaction",
            ));
        }
        // A value the "server" refuses, like text in a number column, and one it takes a while
        // to write.
        let holds = |text: &str| {
            changes.changes.iter().any(|c| match c {
                RowChange::Insert { values } | RowChange::Update { set: values, .. } => {
                    values.iter().any(|(_, v)| *v == Value::Text(text.into()))
                }
                RowChange::Delete { .. } => false,
            })
        };
        if holds("slow") {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        if holds("refused") {
            return Err(Error::new(
                ErrorKind::Server,
                "invalid input syntax for type integer: \"refused\"",
            ));
        }
        // In a transaction, the changes wait for its commit.
        if self.tx().is_some() {
            self.pending().push(changes.clone());
        } else {
            self.server
                .applied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(changes.clone());
        }
        self.server
            .applied_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(self.database());
        Ok(changes.changes.len() as u64)
    }

    async fn row_key(&self, table: &TableRef) -> Result<Vec<String>> {
        self.alive()?;
        Ok(if table.table == "numbers" {
            vec!["n".into()]
        } else {
            Vec::new()
        })
    }
}
