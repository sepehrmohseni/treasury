# Treasury

**[Download](https://github.com/sepehrmohseni/treasury/releases/latest)** ·
[Website](https://sepehrmohseni.github.io/treasury/) ·
[Source on GitHub](https://github.com/sepehrmohseni/treasury) ·
[Report a problem](https://github.com/sepehrmohseni/treasury/issues) ·
By [Sepehr Mohseni](https://sepehrmohseni.com)

Treasury is an open-source database client for PostgreSQL, MySQL, MariaDB, SQL Server, MongoDB,
Redis and Valkey, with a desktop app and a command line tool. It reads each statement before the
server does: it knows which ones write, shows how many rows an UPDATE or DELETE would change,
asks before anything that throws data away, and keeps production connections read-only until
you unlock them.

It has no account, no paid tier and no telemetry. Downloads for Linux, macOS and Windows are on
the [project page](https://sepehrmohseni.github.io/treasury/) and with each
[release](https://github.com/sepehrmohseni/treasury/releases). What comes next is in the
[roadmap](docs/roadmap.md).

## Desktop app

- Find every action in the menu bar (File, Edit, Navigate, SQL Editor, Database, Window, Help)
  with its shortcut beside it, or as an icon in the toolbar under it: connect, disconnect, a new
  SQL editor, Commit and Roll back, the commit mode, and the editor's connection and database.
- Add connections by hand, from a connection string, or by importing the export files of other
  clients. Passwords go to the system keychain, never to a settings file. SSH tunnels (with a
  jump host), client certificates and a custom CA are set in the connection form.
- Browse every connection in one navigator tree: expand a connection to open it and see its
  databases, schemas, tables, views, functions and indexes, or its Redis keys grouped by `:`.
  The server's own schemas and databases, such as `pg_catalog`, stay hidden until Window >
  Show system objects lists them. Several connections can be open at once; right-click any
  node for what it can do: generate a table's SELECT, INSERT, UPDATE or DELETE from its
  columns, export all its rows, or import rows into it.
- Double-click a table, view or collection to open its editor: its columns, indexes, foreign
  keys, DDL and size, and its rows in an editable grid. Filter the rows with a SQL condition (a
  query document for MongoDB) and click column headers to sort them; both run on the server.
  The tree reads itself again after a statement creates, changes or drops an object.
- Work in tabs, kept with their text across restarts, and save tabs as queries in folders. Each
  SQL tab has its own connection and its own database or schema: pick them in the editor's
  toolbar, or with Ctrl+9 and Ctrl+0. Tabs of every connection share one strip, and a `USE`,
  `SET search_path` or Redis `SELECT` typed in a tab moves its picker too. Ctrl+E lists the
  open tabs, to show one by typing part of its name. Search the history of what ran on each
  connection.
- Write statements in an editor that highlights them and suggests names; run the one under the
  cursor with Ctrl+Enter, or all of them in turn with Shift+Ctrl+Enter. Plain SELECTs get a
  1,000-row limit unless you turn it off. Ctrl+/ comments lines out and back in, Tab and
  Shift+Tab indent them, and Enter keeps the indentation. Ctrl+K finds connections, tables,
  saved queries and actions; F1 lists the keyboard shortcuts.
- Commit manually on PostgreSQL, MySQL, MariaDB and SQL Server: switch the toolbar from
  Auto-commit to Manual commit, or set it in the connection, and what changes rows or the schema
  waits in a transaction, saved grid edits included, while the toolbar counts it, until Commit
  or Roll back. A transaction opened with a typed BEGIN is followed the same way. Disconnecting
  or quitting with changes waiting asks whether to commit or roll them back.
- See how the server runs a statement: Explain (Shift+Ctrl+E) shows its plan as a tree with the
  cost of each step. Measure runs it and times each step; only a statement that reads is ever
  run for this, and on a read-only session.
- Open a server overview from a connection's menu: its version, uptime, connections, size and
  cache hit rate, and on request the largest tables, unused indexes, sessions that run long or
  wait on locks, and replicas. A figure your account cannot read says which grant it needs.
- Read results in a grid that only fetches the rows in view, so large results stay fast; copy a
  selection as TSV, CSV, JSON, Markdown or INSERT statements. Filter the result of any query
  with a condition and sort it by clicking column headers: the query is read again on the
  server with them laid over it, its text stays as you wrote it, and its rows stay editable.
  Select cells to see their count, sum, average, smallest and largest under the grid, added
  exactly. The row panel (F7) shows the selected row beside the grid, one field per line, where
  a double-click changes a field.
  Shift+Enter opens a value in full: JSON and XML indented, binary data as a hex dump, and an
  image as the picture.
- Draw a result as a bar or line chart, with up to three columns of numbers, and save it as an
  SVG image. The grid stays a click away.
- Edit, add and delete the rows of a result that comes from one table, edit the documents a
  MongoDB find returned, and edit what a Redis key holds (hash fields, set and sorted set
  members, list entries, a string's value) and when it expires. Changes collect in the grid, and
  nothing is saved until you have read the statements they become; they are saved together.
- Export a result, or every row of a table from the navigator, to CSV, Excel, JSON, NDJSON or
  Parquet. Export streams to the file. In Excel, numbers, dates and true or false stay typed,
  and a value a spreadsheet would round is written as text.
- Import rows into a table of PostgreSQL, MySQL, MariaDB or SQL Server from a CSV or TSV file,
  or a sheet of an Excel or OpenDocument workbook. The file's columns are matched to the
  table's by name, and each can go into another column or be left out. Every value is checked
  against its column, and you read the statements the rows become before anything is written.
  The rows go in one transaction: all of them, or none.
- In Settings, pick a light or dark theme, the size the whole window draws at (80% to 175%),
  comfortable or compact rows, and the row limit.

The app is a [Tauri](https://tauri.app) window around the Rust core; its interface is written in
Rust too ([ADR 0011](docs/decisions/0011-ui-in-rust-with-leptos.md)).

## Building and checking

Every check CI runs is a step of `cargo xtask ci`. Without a local Rust toolchain, run them in
Docker:

```sh
scripts/docker-check.sh            # every check, as CI runs them
scripts/docker-check.sh ci --list  # the steps
scripts/docker-check.sh ci clippy  # one step
scripts/docker-check.sh fmt        # format the checkout
```

The script mounts the checkout read-only, keeps build outputs and caches in Docker volumes, and
uses half of the CPU cores unless `TREASURY_CI_CPUS` says otherwise.

The `desktop` step builds the app and drives its window through `tauri-driver` against
PostgreSQL in a container, the way a person would use it. To work on the interface itself, run
`cargo tauri dev` in `crates/app` with Rust, [trunk](https://trunkrs.dev) and the
`wasm32-unknown-unknown` target installed.

## Command line

`treasury` runs statements through the same guardrails as the app. It supports PostgreSQL, MySQL,
MariaDB and SQL Server so far. Keep the password out of the connection string; it is read from
`TREASURY_PASSWORD` (or the variable named by `--password-env`).

```sh
treasury ping  postgres://app@db.internal:5432/shop
treasury query postgres://app@db.internal:5432/shop "SELECT * FROM orders WHERE status = 'open'"
treasury query --write --production mysql://app@db.internal/shop "DELETE FROM carts WHERE expired"
treasury export --format parquet --out orders.parquet postgres://app@db.internal/shop "SELECT * FROM orders"
```

Sessions are read-only unless `--write` is given. On shared databases a write first shows how
many rows it changes. Statements that throw data away (DROP, TRUNCATE, or UPDATE and DELETE
without `WHERE`) ask for a yes on every connection; with `--production`, they and changes above
1,000 rows ask for the connection name instead. Either answer can only be typed at a terminal.

## Project page

The page at [sepehrmohseni.github.io/treasury](https://sepehrmohseni.github.io/treasury/) is
plain HTML and CSS in `site/`. Its statement table comes from the analyzer and guardrails, and a
test fails when the page and the code disagree. After changing either, print the new rows with
`scripts/docker-check.sh -- cargo run -q -p treasury-tests --example site-statements` and put
them between the `statements` markers in `site/index.html`. The downloads are filled in from the latest
release when the page is built (`scripts/site-downloads.py`), and `site/download.js` picks the
system the visitor's browser reports; `scripts/test_site_downloads.py` and
`scripts/test_download_os.js` test both.

## License

Copyright (c) 2026 [Sepehr Mohseni](https://sepehrmohseni.com).

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.
