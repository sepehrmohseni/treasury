# Roadmap

Treasury 0.5.0 is a database client for everyday work on PostgreSQL, MySQL, MariaDB, SQL Server,
MongoDB, Redis and Valkey: connect, browse, query in tabs that each pick their connection and
database, filter, sort, read and chart results, edit rows, import and export them, commit by
hand when you choose, and see how the server runs a statement, with the guardrails around every
statement, and every action in a menu, a toolbar and a shortcut. The [README](../README.md) lists what it does. Everything below comes after it,
roughly in this order. Nothing here is promised for a date; each item ships when it is finished
and tested, and the list changes as people ask for things.

Ideas and requests are welcome as [issues](https://github.com/sepehrmohseni/treasury/issues).

## In the workspace

- A diagram of a schema's tables and the foreign keys between them.
- Comparing the schema, or the rows of a table, on two connections, with the statements that
  make one like the other to read and run.
- Charts grouped by a column, and stacked bars and areas.
- Fetching the next page of rows, or all of them, from the result bar.
- Following a foreign key value to the row it points at.
- Parameters such as `:name` in a statement, asked for before it runs.

## More engines

- Cassandra and ScyllaDB.
- Snowflake and Databricks SQL. Nothing that needs a running warehouse runs without asking.
- Oracle, through Oracle Instant Client, and IBM Db2, through the IBM CLI driver.

Statement analysis for every SQL dialect above is already written and tested; the drivers come
one engine at a time.

## Mobile

Apps for Android and iOS built on the same core, with a layout made for touch. Every connection
opens read-only, writes unlock per session, and biometric unlock can be required before
connecting to production.

## Sync between your devices

Connections, saved queries and settings, synced as one end-to-end encrypted file to storage you
control: a folder (which works with any folder-syncing service), a WebDAV share, an
S3-compatible bucket, or a Git repository. Sync is off until you choose a destination; there is
no Treasury server.

## Understanding a database

- Schema review: tables without a primary key, foreign keys without an index, duplicate
  indexes, each with the fix as SQL you can open in the editor.

## Optional, later

- Model integration with your own key (OpenAI-compatible endpoints, Anthropic, Gemini, Ollama):
  write a query from a description, explain a plan. It shows exactly what will be sent before
  every request, sends schema metadata only unless you choose otherwise, and its output is only
  ever editor text that goes through the same guardrails as typed SQL.
- Watchers: a saved read query or metric on a schedule, with a desktop notification or a webhook
  when its condition changes.
