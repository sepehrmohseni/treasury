//! Importing rows from a CSV, TSV or spreadsheet file into a table.
//!
//! The file is read twice before anything is written: once for the preview, with the columns
//! matched and every value checked against the column it goes into, and again when the import
//! starts, so a file that changed in between is checked again. Then its rows are written as
//! INSERT statements, a chunk at a time, in one transaction: the import's own, committed at the
//! end, or the user's open one, under a savepoint, so the rows wait for the user's commit. A row
//! the server refuses, or Cancel, undoes every row of the import.

use crate::edit::{display, parse};
use crate::scope::Side;
use crate::{Live, Runtime, guard_error};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use treasury_core::analyze::{Flags, StatementClass};
use treasury_core::config::{ConnectionId, Engine, Family};
use treasury_core::edit::{Changeset, RowChange, TableRef};
use treasury_core::exec::ValueKind;
use treasury_core::schema::{ColumnInfo, ObjectKind, ObjectPath};
use treasury_core::scope::Scope;
use treasury_core::tx::TxStatus;
use treasury_core::{Error, ErrorKind, Result, Value};
use treasury_ipc::{ColumnView, ImportProgress, RowImport, RowImportPreview};
use treasury_tablefile as tablefile;

/// Rows shown in the preview.
const SAMPLE: usize = 20;
/// Values that do not fit, listed by the preview.
const PROBLEMS: usize = 20;
/// Statements shown for review.
const STATEMENTS: usize = 50;
/// Rows written per changeset.
const CHUNK: usize = 500;

/// A running import, for its progress and Cancel.
#[derive(Debug, Default)]
pub(crate) struct ImportJob {
    done: AtomicU64,
    total: u64,
    cancel: AtomicBool,
}

/// The table rows go into.
struct Target {
    table: TableRef,
    /// The database to be in, for a table of another SQL Server database.
    scope: Option<Scope>,
    columns: Vec<ColumnInfo>,
    name: String,
}

/// What reading the whole file found.
#[derive(Default)]
struct Scan {
    workbook: bool,
    sheets: Vec<String>,
    sheet: Option<String>,
    delimiter: Option<char>,
    encoding: Option<String>,
    file_columns: Vec<String>,
    sample: Vec<Vec<Option<String>>>,
    rows: u64,
    /// The table column (an index into the target's columns) each file column goes into.
    mapping: Vec<Option<usize>>,
    problems: Vec<String>,
    bad_rows: u64,
    /// The first rows' values, for the statements to review.
    first: Vec<Vec<(String, Value)>>,
}

fn options(request: &RowImport) -> Result<tablefile::Options> {
    let delimiter = match request.delimiter {
        None => None,
        Some(c) if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '"' && c != '\n' => {
            Some(c as u8)
        }
        Some(c) => {
            return Err(Error::config(
                Some("delimiter"),
                format!("“{c}” cannot separate columns."),
            ));
        }
    };
    Ok(tablefile::Options {
        sheet: request.sheet.clone(),
        delimiter,
        header: request.header,
    })
}

fn file_error(e: tablefile::Error) -> Error {
    Error::config(Some("path"), e.0)
}

/// A column name with case, spaces, underscores and other punctuation left out, so `First
/// name` finds `first_name`.
fn loose(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The table column each file column goes into, matched by name: the same name, else the same
/// but for case, else the same but for case and punctuation. Each table column takes one file
/// column. Without a header, the columns are matched by position.
fn matched(file_columns: &[String], columns: &[ColumnInfo], header: bool) -> Vec<Option<usize>> {
    if !header {
        return (0..file_columns.len())
            .map(|i| (i < columns.len()).then_some(i))
            .collect();
    }
    let mut mapping = vec![None; file_columns.len()];
    let mut taken = vec![false; columns.len()];
    // Exactly, then without case, then without case and punctuation.
    let same = |strictness: u8, a: &str, b: &str| match strictness {
        0 => a == b,
        1 => a.to_lowercase() == b.to_lowercase(),
        _ => !loose(a).is_empty() && loose(a) == loose(b),
    };
    for strictness in 0..3 {
        for (f, name) in file_columns.iter().enumerate() {
            if mapping[f].is_some() {
                continue;
            }
            if let Some(c) = columns
                .iter()
                .enumerate()
                .position(|(c, col)| !taken[c] && same(strictness, name.trim(), &col.name))
            {
                mapping[f] = Some(c);
                taken[c] = true;
            }
        }
    }
    mapping
}

/// The mapping the user chose, checked against the table.
fn chosen(choice: &[Option<String>], columns: &[ColumnInfo]) -> Result<Vec<Option<usize>>> {
    let mut mapping = Vec::with_capacity(choice.len());
    for name in choice {
        let Some(name) = name else {
            mapping.push(None);
            continue;
        };
        let Some(c) = columns.iter().position(|col| &col.name == name) else {
            return Err(guard_error(format!("The table has no column {name}.")));
        };
        if mapping.contains(&Some(c)) {
            return Err(guard_error(format!(
                "Two file columns go into {name}. Choose one of them."
            )));
        }
        mapping.push(Some(c));
    }
    Ok(mapping)
}

/// The values of one row for the mapped columns, or why one does not fit its column.
fn values(
    cells: &[Option<String>],
    mapping: &[Option<usize>],
    columns: &[ColumnInfo],
    empty_is_null: bool,
) -> std::result::Result<Vec<(String, Value)>, String> {
    let mut out = Vec::new();
    for (i, target) in mapping.iter().enumerate() {
        let Some(c) = *target else { continue };
        let column = &columns[c];
        let text = cells.get(i).and_then(Option::as_deref);
        // Only a text column can hold empty text.
        let text = match text {
            Some("") if empty_is_null || column.kind != ValueKind::Text => None,
            t => t,
        };
        match parse(text, column.kind, &column.name, false) {
            Ok(v) => out.push((column.name.clone(), v)),
            Err(e) => return Err(format!("{}: {}", column.name, e.message)),
        }
    }
    Ok(out)
}

/// Reads the whole file: its columns, the first rows and every value checked.
fn scan(path: &Path, request: &RowImport, columns: &[ColumnInfo]) -> Result<Scan> {
    let mut rows = tablefile::open(path, &options(request)?).map_err(file_error)?;
    let mut s = Scan {
        workbook: rows.kind == tablefile::Kind::Workbook,
        sheets: rows.sheets.clone(),
        sheet: rows.sheet.clone(),
        delimiter: rows.delimiter.map(char::from),
        encoding: rows.encoding.map(str::to_owned),
        file_columns: rows.columns.clone(),
        ..Scan::default()
    };
    s.mapping = match &request.mapping {
        Some(choice) => chosen(choice, columns)?,
        None => matched(&s.file_columns, columns, request.header),
    };
    for row in rows.by_ref() {
        let row = row.map_err(file_error)?;
        s.rows += 1;
        // A row longer than the header has more columns, named by number.
        while s.file_columns.len() < row.cells.len() {
            let n = s.file_columns.len() + 1;
            s.file_columns.push(format!("column {n}"));
        }
        if s.sample.len() < SAMPLE {
            s.sample.push(row.cells.clone());
        }
        match values(&row.cells, &s.mapping, columns, request.empty_is_null) {
            Ok(v) if s.first.len() < STATEMENTS => s.first.push(v),
            Ok(_) => {}
            Err(why) => {
                s.bad_rows += 1;
                if s.problems.len() < PROBLEMS {
                    s.problems.push(format!("Row {}, {why}", row.number));
                }
            }
        }
    }
    s.mapping.resize(s.file_columns.len(), None);
    if s.mapping.iter().all(Option::is_none) && s.rows > 0 {
        s.problems
            .insert(0, "No file column goes into a column of the table.".into());
    }
    Ok(s)
}

/// The table at `path` and the schema or database that names it.
fn table_of(engine: Engine, path: &ObjectPath) -> Result<(TableRef, Option<Scope>)> {
    let leaf = path.leaf().filter(|p| p.kind == ObjectKind::Table);
    let Some(leaf) = leaf else {
        return Err(guard_error("Rows can only be imported into a table."));
    };
    let table = leaf.name.clone();
    Ok(match engine {
        Engine::MySql | Engine::MariaDb => (
            TableRef {
                schema: path.find(ObjectKind::Database).map(str::to_owned),
                table,
            },
            None,
        ),
        Engine::SqlServer => (
            TableRef {
                schema: path.find(ObjectKind::Schema).map(str::to_owned),
                table,
            },
            path.find(ObjectKind::Database).map(Scope::database),
        ),
        _ => (
            TableRef {
                schema: path.find(ObjectKind::Schema).map(str::to_owned),
                table,
            },
            None,
        ),
    })
}

fn inserts(table: &TableRef, rows: Vec<Vec<(String, Value)>>) -> Changeset {
    Changeset {
        table: table.clone(),
        key_columns: Vec::new(),
        changes: rows
            .into_iter()
            .map(|values| RowChange::Insert { values })
            .collect(),
        expire: None,
    }
}

/// Runs `f` on a thread that may block, for reading files.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Error::internal("the file reader stopped"))?
}

/// Clears the connection's running import when the import ends, however it ends.
struct ClearJob<'a>(&'a Live);

impl Drop for ClearJob<'_> {
    fn drop(&mut self) {
        *self.0.import.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl Runtime {
    async fn import_target(&self, live: &Live, path: &ObjectPath) -> Result<Target> {
        let engine = live.config.engine;
        if engine.family() != Family::Relational || live.session.edit().is_none() {
            return Err(Error::unsupported(
                "Rows can be imported into the tables of SQL databases.",
            ));
        }
        let (table, scope) = table_of(engine, path)?;
        let tree = live
            .meta
            .introspect()
            .ok_or_else(|| Error::unsupported("This connection has no object tree."))?;
        let columns = tree.details(path).await?.columns;
        let name = display(&table, engine.family());
        if columns.is_empty() {
            return Err(guard_error(format!(
                "Treasury could not read the columns of {name}."
            )));
        }
        Ok(Target {
            table,
            scope,
            columns,
            name,
        })
    }

    /// What importing the file `request` names into the table at `path` would do: the file's
    /// columns and first rows, the table column each goes into, the values that do not fit and
    /// the statements the first rows become. Nothing is written.
    pub async fn import_preview(
        &self,
        id: &ConnectionId,
        path: &ObjectPath,
        request: &RowImport,
    ) -> Result<RowImportPreview> {
        let live = self.live(id).await?;
        let target = self.import_target(&live, path).await?;
        let file = PathBuf::from(&request.path);
        let (req, columns) = (request.clone(), target.columns.clone());
        let s = blocking(move || scan(&file, &req, &columns)).await?;
        let editor = live
            .session
            .edit()
            .ok_or_else(|| Error::unsupported("This connection cannot write rows."))?;
        // No statements when no column is mapped.
        let statements = if s.first.is_empty() || (!s.problems.is_empty() && s.bad_rows == 0) {
            Vec::new()
        } else {
            editor.render(&inserts(&target.table, s.first))?
        };
        let waits = {
            let t = live.tx();
            t.manual || t.open
        };
        Ok(RowImportPreview {
            table: target.name,
            workbook: s.workbook,
            sheets: s.sheets,
            sheet: s.sheet,
            delimiter: s.delimiter,
            encoding: s.encoding,
            file_columns: s.file_columns,
            sample: s.sample,
            rows: s.rows,
            columns: target
                .columns
                .iter()
                .map(|c| ColumnView {
                    name: c.name.clone(),
                    type_name: c.type_name.clone(),
                })
                .collect(),
            mapping: s
                .mapping
                .iter()
                .map(|m| m.map(|c| target.columns[c].name.clone()))
                .collect(),
            problems: s.problems,
            bad_rows: s.bad_rows,
            statements,
            waits,
        })
    }

    /// Imports the file `request` names into the table at `path`, in one transaction, and
    /// returns the rows written. Nothing is written when a value does not fit its column, when
    /// the server refuses a row, or when the import is cancelled.
    pub async fn import_rows(
        &self,
        id: &ConnectionId,
        path: &ObjectPath,
        request: &RowImport,
    ) -> Result<u64> {
        let live = self.live(id).await?;
        self.relock_if_expired(&live).await?;
        if live.read_only() {
            return Err(guard_error(
                "This connection is read-only. Unlock writes to import rows.",
            ));
        }
        let target = self.import_target(&live, path).await?;
        let editor = live
            .session
            .edit()
            .ok_or_else(|| Error::unsupported("This connection cannot write rows."))?;
        let tx = live.session.transactions().ok_or_else(|| {
            Error::unsupported("This connection cannot import rows in one transaction.")
        })?;
        // Every value is checked before the first row is written.
        let file = PathBuf::from(&request.path);
        let s = {
            let (file, req, columns) = (file.clone(), request.clone(), target.columns.clone());
            blocking(move || scan(&file, &req, &columns)).await?
        };
        if let Some(first) = s.problems.first() {
            return Err(guard_error(if s.bad_rows == 0 {
                format!("Nothing was imported. {first}")
            } else {
                format!(
                    "Nothing was imported: {} {} values that do not fit their column. {first}",
                    s.bad_rows,
                    if s.bad_rows == 1 {
                        "row holds"
                    } else {
                        "rows hold"
                    }
                )
            }));
        }
        if s.rows == 0 {
            return Err(guard_error("The file holds no rows to import."));
        }
        let job = Arc::new(ImportJob {
            total: s.rows,
            ..ImportJob::default()
        });
        {
            let mut slot = live.import.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.is_some() {
                return Err(guard_error(
                    "Rows are being imported on this connection already.",
                ));
            }
            *slot = Some(job.clone());
        }
        let _clear = ClearJob(&live);
        // The session stays in the table's database, and other tabs' statements wait, until
        // the import ends: they would otherwise run inside its transaction.
        let _there = live.enter(Side::Session, target.scope.as_ref()).await?;
        let counts = live.before(StatementClass::Write).await?;
        let own = match tx.status().await? {
            TxStatus::Idle => {
                tx.begin().await?;
                true
            }
            TxStatus::Open => {
                tx.mark().await?;
                false
            }
            TxStatus::Failed => {
                return Err(guard_error(
                    "A statement in the open transaction failed. Roll it back before importing.",
                ));
            }
        };
        let written = self
            .write_rows(editor, &target, request, s.mapping, &job)
            .await;
        let ended = match (&written, own) {
            (Ok(_), true) => tx.commit().await,
            (Ok(_), false) => tx.release_mark().await,
            (Err(_), true) => tx.rollback().await,
            (Err(_), false) => match tx.undo_to_mark().await {
                Ok(()) => tx.release_mark().await,
                Err(e) => Err(e),
            },
        };
        match (written, ended) {
            // A failed COMMIT (a deferred constraint, say) means nothing was saved.
            (Ok(_), Err(e)) => Err(nothing(&e)),
            (Ok(n), Ok(())) => {
                if !own {
                    live.after(
                        &Flags::default(),
                        counts,
                        u32::try_from(n).unwrap_or(u32::MAX),
                    );
                }
                Ok(n)
            }
            (Err(e), _) => Err(e),
        }
    }

    /// Writes the file's rows a chunk at a time, read on another thread as they are written.
    async fn write_rows(
        &self,
        editor: &dyn treasury_core::driver::Edit,
        target: &Target,
        request: &RowImport,
        mapping: Vec<Option<usize>>,
        job: &ImportJob,
    ) -> Result<u64> {
        type Chunk = Result<(u64, u64, Vec<Vec<(String, Value)>>)>;
        let (send, mut chunks) = tokio::sync::mpsc::channel::<Chunk>(2);
        let file = PathBuf::from(&request.path);
        let (req, columns) = (request.clone(), target.columns.clone());
        let reader = tokio::task::spawn_blocking(move || {
            let mut rows = match tablefile::open(&file, &options(&req)?) {
                Ok(r) => r,
                Err(e) => {
                    let _ = send.blocking_send(Err(file_error(e)));
                    return Ok(());
                }
            };
            let mut chunk = Vec::with_capacity(CHUNK);
            let (mut first, mut last) = (0, 0);
            for row in rows.by_ref() {
                let row = match row {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = send.blocking_send(Err(file_error(e)));
                        return Ok(());
                    }
                };
                match values(&row.cells, &mapping, &columns, req.empty_is_null) {
                    Ok(v) => chunk.push(v),
                    Err(why) => {
                        let _ = send.blocking_send(Err(guard_error(format!(
                            "Nothing was imported: the file changed. Row {}, {why}",
                            row.number
                        ))));
                        return Ok(());
                    }
                }
                if chunk.len() == 1 {
                    first = row.number;
                }
                last = row.number;
                if chunk.len() == CHUNK {
                    let full = std::mem::replace(&mut chunk, Vec::with_capacity(CHUNK));
                    if send.blocking_send(Ok((first, last, full))).is_err() {
                        // The import stopped.
                        return Ok(());
                    }
                }
            }
            if !chunk.is_empty() {
                let _ = send.blocking_send(Ok((first, last, chunk)));
            }
            Ok::<(), Error>(())
        });
        let mut written = 0;
        while let Some(chunk) = chunks.recv().await {
            let (first, last, rows) = chunk?;
            if job.cancel.load(Ordering::SeqCst) {
                return Err(Error::new(
                    ErrorKind::Cancelled,
                    "The import was cancelled. Nothing was imported.",
                ));
            }
            let n = rows.len() as u64;
            editor
                .apply(&inserts(&target.table, rows))
                .await
                .map_err(|e| refused(&e, first, last))?;
            written += n;
            job.done.store(written, Ordering::SeqCst);
        }
        reader
            .await
            .map_err(|_| Error::internal("the file reader stopped"))??;
        Ok(written)
    }

    /// How far the import running on connection `id` is; `None` when none is.
    pub async fn import_progress(&self, id: &ConnectionId) -> Result<Option<ImportProgress>> {
        let live = self.live(id).await?;
        let job = live
            .import
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Ok(job.map(|j| ImportProgress {
            done: j.done.load(Ordering::SeqCst),
            total: j.total,
        }))
    }

    /// Stops the import running on connection `id` before its next chunk of rows; what it
    /// wrote is undone.
    pub async fn import_cancel(&self, id: &ConnectionId) -> Result<()> {
        let live = self.live(id).await?;
        if let Some(job) = live
            .import
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            job.cancel.store(true, Ordering::SeqCst);
        }
        Ok(())
    }
}

/// `e`, said of an import that wrote nothing.
fn nothing(e: &Error) -> Error {
    let mut out = Error::new(
        e.kind.clone(),
        format!("Nothing was imported: {}", e.message),
    );
    if let Some(server) = e.server.clone() {
        out = out.with_server(server);
    }
    out
}

/// The server refused a row between file rows `first` and `last`.
fn refused(e: &Error, first: u64, last: u64) -> Error {
    let rows = if first == last {
        format!("row {first}")
    } else {
        format!("a row from {first} to {last}")
    };
    let mut out = Error::new(
        e.kind.clone(),
        format!(
            "Nothing was imported: the server refused {rows} of the file. {}",
            e.message
        ),
    );
    if let Some(server) = e.server.clone() {
        out = out.with_server(server);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, kind: ValueKind) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            type_name: String::new(),
            kind,
            nullable: true,
            default: None,
            comment: None,
            primary_key: false,
        }
    }

    #[test]
    fn file_columns_find_table_columns_by_name() {
        let columns = vec![
            col("id", ValueKind::Integer),
            col("first_name", ValueKind::Text),
            col("Email", ValueKind::Text),
            col("email", ValueKind::Text),
        ];
        let file: Vec<String> = ["email", "First Name", "ID", "note", "EMAIL"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        // Exact names first, then without case, then without punctuation; each table column
        // takes one file column.
        assert_eq!(
            matched(&file, &columns, true),
            [Some(3), Some(1), Some(0), None, Some(2)]
        );
        // Without a header, by position.
        assert_eq!(
            matched(&file, &columns, false),
            [Some(0), Some(1), Some(2), Some(3), None]
        );
    }

    #[test]
    fn a_chosen_mapping_is_checked() {
        let columns = vec![col("id", ValueKind::Integer), col("name", ValueKind::Text)];
        assert_eq!(
            chosen(&[None, Some("id".into())], &columns).unwrap(),
            [None, Some(0)]
        );
        let err = chosen(&[Some("nope".into())], &columns).unwrap_err();
        assert_eq!(err.message, "The table has no column nope.");
        let err = chosen(&[Some("id".into()), Some("id".into())], &columns).unwrap_err();
        assert_eq!(
            err.message,
            "Two file columns go into id. Choose one of them."
        );
    }

    #[test]
    fn empty_cells_are_null_unless_kept_as_text() {
        let columns = vec![col("n", ValueKind::Integer), col("t", ValueKind::Text)];
        let mapping = [Some(0), Some(1)];
        let cells = vec![Some(String::new()), Some(String::new())];
        assert_eq!(
            values(&cells, &mapping, &columns, true).unwrap(),
            [("n".into(), Value::Null), ("t".into(), Value::Null)]
        );
        // A number column cannot hold empty text.
        assert_eq!(
            values(&cells, &mapping, &columns, false).unwrap(),
            [
                ("n".into(), Value::Null),
                ("t".into(), Value::Text(String::new()))
            ]
        );
        // Missing cells of a short row are NULL.
        assert_eq!(
            values(&[Some("7".into())], &mapping, &columns, true).unwrap(),
            [("n".into(), Value::I64(7)), ("t".into(), Value::Null)]
        );
        assert_eq!(
            values(&[Some("x".into())], &mapping, &columns, true).unwrap_err(),
            "n: “x” is not a whole number."
        );
    }

    #[test]
    fn tables_are_named_as_each_engine_names_them() {
        let path = ObjectPath::root()
            .child(ObjectKind::Database, "shop")
            .child(ObjectKind::Schema, "sales")
            .child(ObjectKind::Table, "orders");
        let (t, scope) = table_of(Engine::SqlServer, &path).unwrap();
        assert_eq!(
            (t.schema.as_deref(), t.table.as_str()),
            (Some("sales"), "orders")
        );
        assert_eq!(scope, Some(Scope::database("shop")));
        let (t, scope) = table_of(Engine::MySql, &path).unwrap();
        assert_eq!(t.schema.as_deref(), Some("shop"));
        assert_eq!(scope, None);
        let (t, _) = table_of(Engine::Postgres, &path).unwrap();
        assert_eq!(t.schema.as_deref(), Some("sales"));
        let view = ObjectPath::root().child(ObjectKind::View, "v");
        assert!(table_of(Engine::Postgres, &view).is_err());
    }
}
