//! What the app's commands take and return. The app (native) and the interface (WebAssembly)
//! both use these types, so a command and its caller always agree.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use treasury_core::analyze::StatementClass;
use treasury_core::config::{ConnectionConfig, ConnectionId, Engine, SecretSlot};
use treasury_core::driver::{Capabilities, ServerInfo};
pub use treasury_core::edit::Expiry;
use treasury_core::format::Cell;
use treasury_core::schema::{ObjectKind, ObjectPath};
use treasury_core::scope::Scope;
use treasury_core::tx::TxStatus;

/// A setting the interface reads and changes. A key outside this list cannot be named, so the
/// app refuses no setting the interface saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    /// The default row limit.
    RowLimit,
    /// System, light or dark.
    Theme,
    /// Tips are shown.
    Hints,
    /// The first-run walkthrough was finished or skipped.
    TutorialDone,
    /// Statements are recorded in the history.
    History,
    /// Treasury asks GitHub for a newer release at start and every few hours.
    UpdateCheck,
    /// The sidebar's width in pixels.
    SideWidth,
    /// The panel beside the grid that shows the selected row is open.
    RowPanel,
    /// How large the whole window draws, in percent: one of [`ZOOMS`].
    Zoom,
    /// How tightly rows and lists are packed: "comfortable" or "compact".
    Density,
}

/// The sizes the window can draw at, in percent.
pub const ZOOMS: [u64; 7] = [80, 90, 100, 110, 125, 150, 175];

/// The scale a zoom setting of `percent` asks for: `None` for anything but one of [`ZOOMS`].
pub fn zoom_scale(percent: Option<u64>) -> Option<f64> {
    let percent = percent.filter(|p| ZOOMS.contains(p))?;
    #[allow(clippy::cast_precision_loss)]
    Some(percent as f64 / 100.0)
}

impl Setting {
    /// Every setting.
    pub const ALL: [Setting; 10] = [
        Setting::RowLimit,
        Setting::Theme,
        Setting::Hints,
        Setting::TutorialDone,
        Setting::History,
        Setting::UpdateCheck,
        Setting::SideWidth,
        Setting::RowPanel,
        Setting::Zoom,
        Setting::Density,
    ];

    /// Its key in the local store.
    pub fn key(self) -> &'static str {
        match self {
            Setting::RowLimit => "row_limit",
            Setting::Theme => "theme",
            Setting::Hints => "hints",
            Setting::TutorialDone => "tutorial_done",
            Setting::History => "history",
            Setting::UpdateCheck => "update_check",
            Setting::SideWidth => "side_width",
            Setting::RowPanel => "row_panel",
            Setting::Zoom => "zoom",
            Setting::Density => "density",
        }
    }
}

/// A web page the About dialog opens in the browser. The interface can name only these, so it
/// cannot ask the app to open any other address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// The project page, with the downloads.
    Site,
    /// The source code.
    Source,
    /// Every release, with its notes and installers.
    Releases,
    /// Where problems are reported.
    Issues,
    /// The author's website.
    Author,
}

impl Link {
    /// Every link.
    pub const ALL: [Link; 5] = [
        Link::Site,
        Link::Source,
        Link::Releases,
        Link::Issues,
        Link::Author,
    ];

    /// Its address.
    pub fn url(self) -> &'static str {
        match self {
            Link::Site => "https://sepehrmohseni.github.io/treasury/",
            Link::Source => "https://github.com/sepehrmohseni/treasury",
            Link::Releases => "https://github.com/sepehrmohseni/treasury/releases",
            Link::Issues => "https://github.com/sepehrmohseni/treasury/issues",
            Link::Author => "https://sepehrmohseni.com",
        }
    }
}

/// Figures for the cells selected in a grid.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionStats {
    /// Cells selected.
    pub cells: u64,
    /// Cells that are not NULL.
    pub values: u64,
    /// Different values among them.
    pub distinct: u64,
    /// Values that are numbers.
    pub numbers: u64,
    /// The numbers added up.
    pub sum: Option<String>,
    /// Their average.
    pub average: Option<String>,
    /// The smallest number.
    pub min: Option<String>,
    /// The largest number.
    pub max: Option<String>,
    /// A floating-point number was among them, or the sum outgrew 38 digits, so the sum and
    /// the average are rounded.
    pub approximate: bool,
    /// The selection has more rows than were read; the figures cover the first ones.
    pub cut: bool,
}

/// Facts the interface needs at start.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppFacts {
    /// The app's version.
    pub version: String,
    /// No system keychain was found; passwords last until Treasury quits.
    pub secrets_in_memory: bool,
}

/// A saved connection and which secrets it has (never their values).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConnectionView {
    /// Its settings.
    pub config: ConnectionConfig,
    /// The secrets saved for it.
    pub secrets: Vec<SecretSlot>,
}

/// A secret typed in the connection form. An empty value keeps the saved one.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SecretInput {
    /// Which secret.
    pub slot: SecretSlot,
    /// Its value.
    pub value: String,
}

/// An open connection, as the status bar shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveView {
    /// Product, version and other facts.
    pub info: ServerInfo,
    /// What the session supports.
    pub capabilities: Capabilities,
    /// Writes are refused right now.
    pub read_only: bool,
    /// Seconds until "Unlock writes" ends.
    pub unlocked_secs: Option<u64>,
    /// The database and schema the connection opens in, which a tab that chose none works in.
    #[serde(default)]
    pub scope: Option<Scope>,
    /// Manual commit mode and the open transaction.
    #[serde(default)]
    pub transaction: TxView,
}

/// A connection's transaction, for the editor's toolbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxView {
    /// Changes wait for Commit.
    pub manual: bool,
    /// Whether a transaction is open on the session.
    pub status: TxStatus,
    /// Statements and saved edits in the open transaction.
    pub statements: u32,
}

/// The databases and schemas a connection can switch to; empty where it cannot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeChoices {
    /// Databases, by name.
    pub databases: Vec<String>,
    /// Schemas of the connection's database.
    pub schemas: Vec<String>,
}

/// What must happen before a statement runs, from the guardrails.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prepared {
    /// Pass this when running the statement.
    pub token: u64,
    /// What the statement is.
    pub class: StatementClass,
    /// The leading keywords, for the dialog.
    pub summary: String,
    /// Why it cannot run, when it cannot.
    pub refused: Option<String>,
    /// The rows it changes, when they were counted.
    pub count: Option<u64>,
    /// Why the connection name must be typed, when it must.
    pub name_required: Option<String>,
    /// Why the statement needs a yes before it runs, when it throws data away and typing the
    /// name is not asked for.
    #[serde(default)]
    pub confirm: Option<String>,
    /// Where the statement moves the session (`USE shop`), so the tab follows once it ran.
    #[serde(default)]
    pub enters: Option<Scope>,
}

/// Rows of a result, formatted for display.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowView {
    /// Index of the first row.
    pub start: u64,
    /// The rows.
    pub rows: Vec<Vec<Cell>>,
}

/// The export formats offered for a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    /// CSV with a header row.
    Csv,
    /// A JSON array of objects.
    Json,
    /// One JSON object per line.
    Ndjson,
    /// Apache Parquet.
    Parquet,
    /// An Excel workbook.
    Xlsx,
}

impl ExportFormat {
    /// Every format, in menu order.
    pub const ALL: [ExportFormat; 5] = [
        Self::Csv,
        Self::Xlsx,
        Self::Json,
        Self::Ndjson,
        Self::Parquet,
    ];

    /// The file extension.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Ndjson => "ndjson",
            Self::Parquet => "parquet",
            Self::Xlsx => "xlsx",
        }
    }

    /// The menu label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Json => "JSON",
            Self::Ndjson => "NDJSON",
            Self::Parquet => "Parquet",
            Self::Xlsx => "Excel",
        }
    }
}

/// What an export wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportView {
    /// Rows written.
    pub rows: u64,
    /// File size.
    pub bytes: u64,
    /// Where it is.
    pub path: PathBuf,
}

/// One connection an import would bring over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportItem {
    /// Its position in the file, for choosing it.
    pub index: usize,
    /// The name it had.
    pub name: String,
    /// Its engine.
    pub engine: Engine,
    /// Host and port, or the endpoint as text.
    pub endpoint: String,
    /// Database.
    pub database: Option<String>,
    /// User.
    pub user: Option<String>,
    /// How many secrets come with it; their values never leave Rust's native side.
    pub secrets: usize,
    /// What the import could not carry over.
    pub notes: Vec<String>,
}

/// What an import file holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreview {
    /// The client the file came from.
    pub source: String,
    /// Connections that can be imported.
    pub items: Vec<ImportItem>,
    /// Connections that cannot, with the reason.
    pub skipped: Vec<(String, String)>,
}

/// An SSH host key seen for the first time, for the user to accept or refuse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostKeyQuestion {
    /// Pass this back with the answer.
    pub id: u64,
    /// The SSH host.
    pub host: String,
    /// Its port.
    pub port: u16,
    /// The key algorithm.
    pub algorithm: String,
    /// The SHA-256 fingerprint as OpenSSH prints it.
    pub fingerprint: String,
}

/// A new value for one cell of a result, as the grid collects it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellEdit {
    /// The row's index in the result.
    pub row: u64,
    /// The column's index in the result.
    pub column: usize,
    /// The text typed, or `None` for NULL.
    pub value: Option<String>,
}

/// The edits pending on one result set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowEdits {
    /// Changed cells, oldest first.
    pub cells: Vec<CellEdit>,
    /// Rows to delete, by index.
    pub deletes: Vec<u64>,
    /// Rows to add: for each, the value typed per column (by index; `None` for NULL). Columns
    /// left out get the table's default.
    #[serde(default)]
    pub inserts: Vec<Vec<(usize, Option<String>)>>,
    /// A new expiry for the key the rows come from, when [`EditInfo::expiry`] says it has one.
    #[serde(default)]
    pub expire: Option<Expiry>,
}

/// Whether a result set's rows can be edited.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditInfo {
    /// The table the rows belong to, when they can be edited.
    pub table: Option<String>,
    /// Which result columns can be edited, in order.
    pub columns: Vec<bool>,
    /// Why the rows cannot be edited, when they cannot.
    pub reason: Option<String>,
    /// When the key the rows come from expires, as it was when asked; `None` when the rows'
    /// source has no expiry (only Redis and Valkey keys have one).
    #[serde(default)]
    pub expiry: Option<Expiry>,
}

/// How to read a file of rows to import into a table, and which table column each of its
/// columns goes into.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowImport {
    /// The file.
    pub path: String,
    /// The workbook sheet to read; the first one when `None`.
    #[serde(default)]
    pub sheet: Option<String>,
    /// The delimiter of a text file; found from its first lines when `None`.
    #[serde(default)]
    pub delimiter: Option<char>,
    /// The first row names the columns.
    pub header: bool,
    /// An empty cell is NULL. Otherwise it is empty text in a text column (and NULL in others,
    /// which cannot hold empty text).
    pub empty_is_null: bool,
    /// The table column each file column goes into, in file column order; `None` leaves the
    /// file column out. When absent, columns are matched by name, or by position when the file
    /// has no header.
    #[serde(default)]
    pub mapping: Option<Vec<Option<String>>>,
}

impl RowImport {
    /// Reading the file at `path` with the usual choices: a header row, empty cells as NULL.
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            sheet: None,
            delimiter: None,
            header: true,
            empty_is_null: true,
            mapping: None,
        }
    }
}

/// What importing a file into a table would do, shown before anything is written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowImportPreview {
    /// The table, as messages name it.
    pub table: String,
    /// The file is a workbook (Excel or OpenDocument) rather than delimited text.
    pub workbook: bool,
    /// The workbook's sheets.
    pub sheets: Vec<String>,
    /// The sheet read.
    pub sheet: Option<String>,
    /// The delimiter of a text file.
    pub delimiter: Option<char>,
    /// The character encoding of a text file.
    pub encoding: Option<String>,
    /// The file's columns: its header, or numbered.
    pub file_columns: Vec<String>,
    /// The first rows, as text.
    pub sample: Vec<Vec<Option<String>>>,
    /// The rows to import.
    pub rows: u64,
    /// The table's columns.
    pub columns: Vec<ColumnView>,
    /// The table column each file column goes into, in file column order.
    pub mapping: Vec<Option<String>>,
    /// Values that do not fit their column, the first of them, each naming its row.
    pub problems: Vec<String>,
    /// How many rows hold a value that does not fit.
    pub bad_rows: u64,
    /// The statements the first rows become.
    pub statements: Vec<String>,
    /// The rows join the open transaction and wait for its commit.
    pub waits: bool,
}

/// How far a running import is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProgress {
    /// Rows written so far.
    pub done: u64,
    /// Rows to write.
    pub total: u64,
}

/// A newer release than the one running.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateView {
    /// Its version.
    pub version: String,
    /// What changed, as the release notes say.
    pub notes: Option<String>,
}

/// An editor tab. Its text is kept as it is typed, so it survives restarts and crashes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabView {
    /// Identifier.
    pub id: String,
    /// The connection whose statements it holds.
    pub connection: ConnectionId,
    /// What the tab strip shows.
    pub title: String,
    /// The editor text, saved as a query or not.
    pub text: String,
    /// Where the cursor was, in characters.
    pub cursor: u32,
    /// The saved query the tab shows, if any.
    pub saved_query: Option<String>,
    /// The database and schema the tab works in; `None` for the connection's own.
    #[serde(default)]
    pub scope: Option<Scope>,
}

/// A saved query, without its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedQueryView {
    /// Identifier.
    pub id: String,
    /// Folder, as `/`-separated names; empty for none.
    pub folder: String,
    /// Name.
    pub name: String,
    /// The connection it was saved from; `None` for queries shown on every connection.
    pub connection: Option<ConnectionId>,
}

/// How a statement in the history ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    /// It finished.
    Ok,
    /// It failed with an error.
    Failed,
    /// It was cancelled.
    Cancelled,
    /// It had not ended when the entry was read: still running, or Treasury quit first.
    Unfinished,
}

/// A statement in the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryView {
    /// Identifier.
    pub id: i64,
    /// The statement as it ran.
    pub text: String,
    /// When it started, Unix milliseconds.
    pub executed_at: i64,
    /// How long it ran.
    pub duration_ms: i64,
    /// Rows returned or changed, when known.
    pub rows: Option<i64>,
    /// How it ended.
    pub outcome: RunOutcome,
}

/// The longest name or folder a saved query may have, in characters.
pub const NAME_LIMIT: usize = 200;

/// A folder as the user typed it, made canonical: names trimmed, empty names dropped, joined
/// with `/`. `" reports / / monthly "` becomes `"reports/monthly"`.
pub fn folder_path(typed: &str) -> String {
    typed
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// The title of a new tab: "Query" and the lowest number no tab in `titles` has yet.
pub fn new_tab_title<'a>(titles: impl IntoIterator<Item = &'a str>) -> String {
    let used: Vec<u32> = titles
        .into_iter()
        .filter_map(|t| t.strip_prefix("Query ")?.parse().ok())
        .collect();
    let n = (1..).find(|n| !used.contains(n)).unwrap_or(1);
    format!("Query {n}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_travels_as_its_store_key() {
        for s in Setting::ALL {
            assert_eq!(
                serde_json::to_value(s).unwrap(),
                serde_json::Value::from(s.key())
            );
            assert_eq!(
                serde_json::from_value::<Setting>(serde_json::Value::from(s.key())).unwrap(),
                s
            );
        }
        assert!(serde_json::from_value::<Setting>(serde_json::Value::from("password")).is_err());
    }

    #[test]
    fn only_the_listed_zooms_apply() {
        assert_eq!(zoom_scale(Some(125)), Some(1.25));
        assert_eq!(zoom_scale(Some(100)), Some(1.0));
        for v in [Some(0), Some(1000), Some(99), None] {
            assert_eq!(zoom_scale(v), None, "{v:?}");
        }
    }

    #[test]
    fn only_the_known_links_open() {
        for l in Link::ALL {
            let name = serde_json::to_value(l).unwrap();
            assert_eq!(serde_json::from_value::<Link>(name).unwrap(), l);
            assert!(l.url().starts_with("https://"), "{l:?}");
        }
        assert_eq!(
            serde_json::to_value(Link::Author).unwrap(),
            serde_json::Value::from("author")
        );
        assert!(
            serde_json::from_value::<Link>(serde_json::Value::from("https://example.com")).is_err()
        );
    }

    #[test]
    fn folders_are_canonical() {
        assert_eq!(folder_path(" reports / / monthly "), "reports/monthly");
        assert_eq!(folder_path("  "), "");
        assert_eq!(folder_path("/a/"), "a");
    }

    #[test]
    fn new_tabs_take_the_lowest_free_number() {
        assert_eq!(new_tab_title([]), "Query 1");
        assert_eq!(new_tab_title(["Query 1", "orders", "Query 3"]), "Query 2");
        assert_eq!(new_tab_title(["Query 2", "Query x"]), "Query 1");
    }
}

/// A table, view or collection of a connection, for completion and the command palette.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    /// Where it is in the object tree.
    pub path: ObjectPath,
    /// What it is.
    pub kind: ObjectKind,
    /// Its name.
    pub name: String,
    /// Its schema (or keyspace), if the engine has them.
    pub schema: Option<String>,
    /// Its database (or catalog), if the engine has them.
    pub database: Option<String>,
}

/// The tables, views and collections of a connection, as far as they were read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogView {
    /// What was found.
    pub entries: Vec<CatalogEntry>,
    /// False when there were more than could be read, or part of the tree could not be read.
    pub complete: bool,
}

/// A table's column, for completion and imports.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnView {
    /// Its name.
    pub name: String,
    /// Its type, as in DDL.
    pub type_name: String,
}

/// The formats a range of the grid can be copied in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyFormat {
    /// Values separated by tabs, without a header, as spreadsheets paste them.
    Tsv,
    /// CSV with a header.
    Csv,
    /// A JSON array of objects.
    Json,
    /// A Markdown table.
    Markdown,
    /// INSERT statements for the table the rows came from.
    Insert,
}

impl CopyFormat {
    /// Every format, in the order the grid offers them.
    pub const ALL: [CopyFormat; 5] = [
        CopyFormat::Tsv,
        CopyFormat::Csv,
        CopyFormat::Json,
        CopyFormat::Markdown,
        CopyFormat::Insert,
    ];

    /// What the grid calls it.
    pub fn label(self) -> &'static str {
        match self {
            CopyFormat::Tsv => "Values (TSV)",
            CopyFormat::Csv => "CSV",
            CopyFormat::Json => "JSON",
            CopyFormat::Markdown => "Markdown",
            CopyFormat::Insert => "INSERT",
        }
    }
}

/// One value of a result, in full, for the value viewer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellView {
    /// Its text: binary data as hex.
    pub text: String,
    /// The value is NULL.
    pub null: bool,
    /// The value is JSON or a document, so it can be shown indented.
    pub json: bool,
    /// The text was cut short at the viewer's limit.
    pub cut: bool,
    /// The text laid out on indented lines, when it is one XML document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xml: Option<String>,
    /// Binary data as lines of offsets, hex and ASCII, up to the viewer's limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dump: Option<String>,
    /// The size of binary data in bytes, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// Binary data that is a whole PNG, JPEG, GIF or WebP image, as a `data:` URL to show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// How a chart draws a result's rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    /// Bars side by side, one group to a row.
    #[default]
    Bar,
    /// Lines through the rows in order.
    Line,
}

/// The most columns of numbers one chart draws. Three colours stay apart for every reader,
/// colour-blind readers among them, in both themes.
pub const CHART_SERIES: usize = 3;

impl ChartKind {
    /// Both kinds, in menu order.
    pub const ALL: [ChartKind; 2] = [Self::Bar, Self::Line];

    /// The most rows a chart of this kind draws: beyond these, bars are too thin to read.
    pub fn rows(self) -> usize {
        match self {
            Self::Bar => 200,
            Self::Line => 2_000,
        }
    }

    /// The button label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Bar => "Bar",
            Self::Line => "Line",
        }
    }
}

/// What to chart: the column that names each row (none: the row number) and the columns of
/// numbers, at most [`CHART_SERIES`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartRequest {
    /// Bars or lines.
    pub kind: ChartKind,
    /// The column read for each row's label.
    pub label: Option<usize>,
    /// The columns plotted, in legend order.
    pub values: Vec<usize>,
}

/// One column of numbers in a chart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChartSeries {
    /// The column's name.
    pub name: String,
    /// Each row's value as a number to plot; `None` for NULL or a value that is not a number.
    pub values: Vec<Option<f64>>,
    /// Each row's value as the server sent it, for the tooltip.
    pub texts: Vec<String>,
}

/// The rows a chart draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChartData {
    /// The label column's name; `None` when rows are labelled by number.
    pub label_name: Option<String>,
    /// Each row's label.
    pub labels: Vec<String>,
    /// The columns plotted.
    pub series: Vec<ChartSeries>,
    /// The result has more rows than the chart draws.
    pub cut: bool,
    /// Values left out because they are not numbers (NULLs are not counted).
    pub skipped: u64,
}

/// Text copied from the grid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyView {
    /// The text for the clipboard.
    pub text: String,
    /// How many rows it holds.
    pub rows: u64,
    /// Fewer rows than were selected, because of the copy limit.
    pub cut: bool,
}
