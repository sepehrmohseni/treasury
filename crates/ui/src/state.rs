//! The interface's state, shared by every component.

use leptos::prelude::*;
use std::collections::{HashMap, HashSet};
use treasury_core::analyze::StatementClass;
use treasury_core::config::{ConnectionConfig, ConnectionId};
use treasury_core::exec::ExecutionStatus;
use treasury_core::schema::{ObjectNode, ObjectPath};
use treasury_core::scope::Scope;
use treasury_ipc::{
    AppFacts, CatalogView, ColumnView, ConnectionView, HostKeyQuestion, ImportPreview, LiveView,
    Prepared, RowEdits, SavedQueryView, UpdateView,
};

/// A dialog over the window; one at a time.
#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    /// None open.
    None,
    /// Adding or editing a connection.
    Connection(Box<ConnectionConfig>),
    /// Choosing connections from an import file.
    Import {
        path: String,
        preview: ImportPreview,
    },
    /// What the guardrails need before a statement runs in tab `tab`; `step` is its place in
    /// a script run with "Run all".
    Confirm {
        tab: String,
        connection: ConnectionId,
        statement: String,
        prepared: Prepared,
        step: Option<(usize, usize)>,
    },
    /// An SSH host key seen for the first time.
    HostKey(HostKeyQuestion),
    /// Theme, size, rows, row limit, history, system objects and the version check.
    Settings,
    /// The version, the license, the author and the project's pages.
    About,
    /// Every keyboard shortcut.
    Shortcuts,
    /// One value of a result, in full.
    Value {
        result: u64,
        set: usize,
        row: u64,
        column: usize,
        name: String,
        type_name: String,
    },
    /// What the server of an open connection reports about itself.
    Overview(ConnectionId),
    /// Statements written from a table's columns.
    Generate {
        connection: ConnectionId,
        node: ObjectNode,
    },
    /// Every row of a table, view or collection, to a file.
    Export {
        connection: ConnectionId,
        node: ObjectNode,
    },
    /// Import rows from a file into a table.
    ImportRows {
        connection: ConnectionId,
        node: ObjectNode,
    },
    /// The statements pending grid edits become, before they are saved.
    ReviewEdits {
        result: u64,
        set: usize,
        statements: Vec<String>,
        edits: RowEdits,
    },
    /// Saving tab `tab` as a new query, or renaming and moving `query`.
    SaveQuery {
        tab: Option<String>,
        query: Option<SavedQueryView>,
    },
    /// Deleting a saved query.
    DeleteQuery(SavedQueryView),
    /// Deleting the history of a connection.
    ClearHistory(ConnectionId),
    /// The command palette.
    Palette,
    /// What becomes of the open transactions of `connections`, with the statements in each,
    /// before disconnecting the one of them, or quitting.
    EndTransactions {
        connections: Vec<(ConnectionId, u32)>,
        quit: bool,
    },
    /// Closing a tab that holds work not saved anywhere else.
    CloseTab {
        tab: String,
        /// Its text is not saved as a query.
        unsaved_text: bool,
        /// Grid edits not saved yet.
        pending: usize,
    },
}

/// A list opened from the SQL editor's toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    /// The connection the tab runs on.
    Connection,
    /// The database or schema its statements run in.
    Scope,
    /// Every open tab, to show one: the list beside the tab strip (Ctrl+E).
    Tabs,
}

/// An editor tab as the strip shows it. Its text is in [`Ui::tab_text`], its result in
/// [`Ui::outputs`].
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: String,
    pub connection: ConnectionId,
    pub title: String,
    pub saved_query: Option<String>,
    /// Its place in the strip, kept by the app.
    pub position: u32,
    /// The table, view or other object an object editor tab shows; `None` for a SQL editor.
    /// Object editors hold no work of their own, so the app does not keep them.
    pub object: Option<ObjectNode>,
    /// The database and schema its statements run in; `None` for the connection's own.
    pub scope: Option<Scope>,
}

/// What an object editor shows: its properties, one section at a time, or its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectPage {
    Columns,
    Indexes,
    ForeignKeys,
    Ddl,
    Info,
    Data,
}

/// A right-click menu, at a point of the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub x: f64,
    pub y: f64,
    pub target: MenuTarget,
}

/// What a right-click menu acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuTarget {
    Connection(ConnectionId),
    Object(ConnectionId, ObjectNode),
}

/// Where a tab's statements put their results.
#[derive(Clone, Copy)]
pub struct Output {
    /// The results shown: one per statement run, several after "Run all".
    pub results: RwSignal<Vec<u64>>,
    /// How each of them stands, as last read.
    pub statuses: RwSignal<HashMap<u64, ExecutionStatus>>,
    /// The statement behind each result, to run it again after its rows were edited.
    pub statements: RwSignal<HashMap<u64, String>>,
    /// Grid edits not saved yet.
    pub pending: RwSignal<usize>,
    /// The plan asked for last, shown in a tab of its own beside the results.
    pub plan: RwSignal<Option<crate::plan::PlanRequest>>,
    /// The plan's tab is the one shown.
    pub plan_shown: RwSignal<bool>,
    /// The results show a chart in place of the grid.
    pub chart_shown: RwSignal<bool>,
    /// The results whose rows can be filtered and sorted on the server, and how they are.
    pub narrowed: RwSignal<HashMap<u64, Narrowed>>,
    /// A filter or order asked for a result, until the statement it became starts.
    pub proposed: RwSignal<HashMap<u64, Narrowed>>,
}

/// How a query's result is narrowed on the server: the query, and the filter and order laid
/// over it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Narrowed {
    /// The query as it was first run.
    pub base: String,
    /// A SQL condition, or a MongoDB query document; empty for every row.
    pub filter: String,
    /// The columns the rows are sorted by.
    pub order: Vec<treasury_core::analyze::Sort>,
    /// Why the last filter or order could not be used.
    pub error: Option<String>,
}

impl Output {
    pub fn new() -> Self {
        Self {
            results: RwSignal::new(Vec::new()),
            statuses: RwSignal::new(HashMap::new()),
            statements: RwSignal::new(HashMap::new()),
            pending: RwSignal::new(0),
            plan: RwSignal::new(None),
            plan_shown: RwSignal::new(false),
            chart_shown: RwSignal::new(false),
            narrowed: RwSignal::new(HashMap::new()),
            proposed: RwSignal::new(HashMap::new()),
        }
    }

    /// The result of the statement run last.
    pub fn last(&self) -> Option<u64> {
        self.results.with_untracked(|r| r.last().copied())
    }
}

/// A script started with "Run all": its statements, and which one runs next.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    pub statements: Vec<String>,
    pub next: usize,
    pub limit: bool,
}

/// Something for the editor to do, asked for from outside it: the menu bar or the command
/// palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorCommand {
    /// Run the statement under the cursor.
    Run,
    RunAll,
    Format,
    Explain,
    /// Cancel what the tab runs.
    Cancel,
    /// Comment the selected lines out, or back in.
    ToggleComment,
}

/// What the sidebar lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideView {
    Connections,
    Queries,
    History,
}

/// The sidebar's width until it is dragged.
pub const DEFAULT_SIDE_WIDTH: u32 = 300;

/// Everything the components share.
#[derive(Clone, Copy)]
pub struct Ui {
    pub facts: RwSignal<Option<AppFacts>>,
    pub connections: RwSignal<Vec<ConnectionView>>,
    pub active: RwSignal<Option<ConnectionId>>,
    pub live: RwSignal<HashMap<ConnectionId, LiveView>>,
    /// Connections being opened.
    pub connecting: RwSignal<HashSet<ConnectionId>>,
    /// Why each connection that could not be opened failed, until it is tried again.
    pub failed: RwSignal<HashMap<ConnectionId, String>>,
    pub dialog: RwSignal<Dialog>,
    /// A message for the user that is not tied to a result.
    pub notice: RwSignal<Option<String>>,
    /// Plain SELECTs get the row limit.
    pub limit: RwSignal<bool>,
    /// The navigator lists system schemas and databases, such as `pg_catalog`.
    pub show_system: RwSignal<bool>,
    /// The menu bar's menu open now, by its position.
    pub menubar: RwSignal<Option<usize>>,
    /// Editor tabs of every connection, in strip order.
    pub tabs: RwSignal<Vec<Tab>>,
    /// The tabs kept by the app have been read.
    pub tabs_loaded: RwSignal<bool>,
    /// Each tab's editor text.
    pub tab_text: RwSignal<HashMap<String, String>>,
    /// Each tab's cursor, in characters.
    pub cursors: RwSignal<HashMap<String, u32>>,
    /// The tab shown for each connection.
    pub current_tab: RwSignal<HashMap<ConnectionId, String>>,
    /// Each tab's result.
    pub outputs: RwSignal<HashMap<String, Output>>,
    /// Saved queries, without their text.
    pub queries: RwSignal<Vec<SavedQueryView>>,
    /// The text of each saved query open in a tab, as last saved, to tell a changed tab.
    pub saved_text: RwSignal<HashMap<String, String>>,
    pub side_view: RwSignal<SideView>,
    /// Changes whenever the history may have gained or lost entries.
    pub history_rev: RwSignal<u64>,
    /// Scripts running, by tab.
    pub scripts: RwSignal<HashMap<String, Script>>,
    /// Asks the editor to do something.
    pub command: RwSignal<Option<EditorCommand>>,
    /// Each connection's tables, views and collections, once read.
    pub catalogs: RwSignal<HashMap<ConnectionId, CatalogView>>,
    /// Columns of tables, by connection and table, once read.
    pub table_columns: RwSignal<HashMap<(ConnectionId, ObjectPath), Vec<ColumnView>>>,
    /// Asks the workspace to run a statement the confirm dialog approved.
    pub approved: RwSignal<Option<Approved>>,
    /// The result whose edits the review dialog just saved, so it reads its rows again.
    pub saved: RwSignal<Option<u64>>,
    /// A newer release, found by the check at start.
    pub update: RwSignal<Option<UpdateView>>,
    /// A tab title and statement for the workspace to open and run, such as the value of a
    /// Redis key double-clicked in the tree.
    pub open_rows: RwSignal<Option<(String, String)>>,
    /// Connections expanded in the navigator.
    pub expanded: RwSignal<HashSet<ConnectionId>>,
    /// Objects and folders expanded in the navigator, kept while the tree is read again.
    pub open_nodes: RwSignal<HashSet<(ConnectionId, ObjectPath)>>,
    /// The node selected in the navigator: a connection (its root path) or an object.
    pub selected: RwSignal<Option<(ConnectionId, ObjectPath)>>,
    /// The right-click menu shown.
    pub menu: RwSignal<Option<Menu>>,
    /// Bumped to read a connection's tree again from the server.
    pub tree_rev: RwSignal<HashMap<ConnectionId, u64>>,
    /// What the navigator's filter box holds.
    pub nav_filter: RwSignal<String>,
    /// The page each object editor tab shows.
    pub pages: RwSignal<HashMap<String, ObjectPage>>,
    /// The sidebar's width in pixels.
    pub side_width: RwSignal<u32>,
    /// The toolbar list open now.
    pub picker: RwSignal<Option<Picker>>,
    /// The panel beside the grid that shows the selected row is open.
    pub row_panel: RwSignal<bool>,
    /// Rows and lists are packed tightly.
    pub compact: RwSignal<bool>,
}

/// A statement the user confirmed in the guardrail dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct Approved {
    pub tab: String,
    pub connection: ConnectionId,
    pub statement: String,
    pub token: u64,
    pub typed_name: Option<String>,
    /// The user said yes to the question [`treasury_ipc::Prepared::confirm`] asked.
    pub confirmed: bool,
    /// What the statement is, as the guardrails read it.
    pub class: StatementClass,
    /// Where the statement moves the session, which the tab follows once it ran.
    pub enters: Option<Scope>,
}

impl Ui {
    pub fn new() -> Self {
        Self {
            facts: RwSignal::new(None),
            connections: RwSignal::new(Vec::new()),
            active: RwSignal::new(None),
            live: RwSignal::new(HashMap::new()),
            connecting: RwSignal::new(HashSet::new()),
            failed: RwSignal::new(HashMap::new()),
            dialog: RwSignal::new(Dialog::None),
            notice: RwSignal::new(None),
            limit: RwSignal::new(true),
            show_system: RwSignal::new(false),
            menubar: RwSignal::new(None),
            tabs: RwSignal::new(Vec::new()),
            tabs_loaded: RwSignal::new(false),
            tab_text: RwSignal::new(HashMap::new()),
            cursors: RwSignal::new(HashMap::new()),
            current_tab: RwSignal::new(HashMap::new()),
            outputs: RwSignal::new(HashMap::new()),
            queries: RwSignal::new(Vec::new()),
            saved_text: RwSignal::new(HashMap::new()),
            side_view: RwSignal::new(SideView::Connections),
            history_rev: RwSignal::new(0),
            scripts: RwSignal::new(HashMap::new()),
            command: RwSignal::new(None),
            catalogs: RwSignal::new(HashMap::new()),
            table_columns: RwSignal::new(HashMap::new()),
            approved: RwSignal::new(None),
            saved: RwSignal::new(None),
            update: RwSignal::new(None),
            open_rows: RwSignal::new(None),
            expanded: RwSignal::new(HashSet::new()),
            selected: RwSignal::new(None),
            menu: RwSignal::new(None),
            tree_rev: RwSignal::new(HashMap::new()),
            open_nodes: RwSignal::new(HashSet::new()),
            nav_filter: RwSignal::new(String::new()),
            pages: RwSignal::new(HashMap::new()),
            side_width: RwSignal::new(DEFAULT_SIDE_WIDTH),
            picker: RwSignal::new(None),
            row_panel: RwSignal::new(false),
            compact: RwSignal::new(false),
        }
    }

    /// The active connection's saved settings.
    pub fn active_config(&self) -> Option<ConnectionConfig> {
        let id = self.active.get()?;
        self.connections.with(|list| {
            list.iter()
                .find(|c| c.config.id == id)
                .map(|c| c.config.clone())
        })
    }

    /// [`Ui::active_config`], without subscribing to changes.
    pub fn active_config_untracked(&self) -> Option<ConnectionConfig> {
        let id = self.active.get_untracked()?;
        self.connections.with_untracked(|list| {
            list.iter()
                .find(|c| c.config.id == id)
                .map(|c| c.config.clone())
        })
    }

    /// The tab shown for the active connection.
    pub fn current(&self) -> Option<String> {
        let id = self.active.get()?;
        self.current_tab.with(|m| m.get(&id).cloned())
    }

    /// [`Ui::current`], without subscribing to changes.
    pub fn current_untracked(&self) -> Option<String> {
        let id = self.active.get_untracked()?;
        self.current_tab.with_untracked(|m| m.get(&id).cloned())
    }

    /// The tab with identifier `id`.
    pub fn tab(&self, id: &str) -> Option<Tab> {
        self.tabs.with(|t| t.iter().find(|t| t.id == id).cloned())
    }

    /// The object the shown tab is an editor of, if it is an object editor.
    pub fn current_object(&self) -> Option<ObjectNode> {
        let id = self.current()?;
        self.tabs
            .with(|t| t.iter().find(|t| t.id == id).and_then(|t| t.object.clone()))
    }

    /// Says that the history may have changed, so the history list reads it again.
    pub fn history_changed(&self) {
        self.history_rev.update(|n| *n += 1);
    }

    /// Reloads the saved query list from the app.
    pub fn reload_queries(self) {
        leptos::task::spawn_local(async move {
            match crate::ipc::call0::<Vec<SavedQueryView>>("saved_queries").await {
                Ok(list) => self.queries.set(list),
                Err(e) => self.notice.set(Some(e.to_string())),
            }
        });
    }

    /// Reloads the connection list from the app.
    pub fn reload_connections(self) {
        leptos::task::spawn_local(async move {
            match crate::ipc::call0::<Vec<ConnectionView>>("connections").await {
                Ok(list) => self.connections.set(list),
                Err(e) => self.notice.set(Some(e.to_string())),
            }
        });
    }
}

thread_local! {
    static UI: std::cell::OnceCell<Ui> = const { std::cell::OnceCell::new() };
}

/// The shared state, created on first use and kept for the life of the page. It lives outside
/// Leptos's context so event handlers and async tasks, which run without a reactive owner, reach
/// it too.
pub fn ui() -> Ui {
    UI.with(|cell| *cell.get_or_init(Ui::new))
}
