//! Copying a range of a result as text, in the forms people paste: values for a spreadsheet,
//! CSV, JSON, a Markdown table, or INSERT statements for the table the rows came from.

use crate::Runtime;
use std::ops::Range;
use treasury_core::driver::QueryLanguage;
use treasury_core::exec::{Column, Row};
use treasury_core::value::Value;
use treasury_core::{Error, Result};
use treasury_export::Format;
use treasury_ipc::{CellView, CopyFormat, CopyView};

/// The most rows one copy holds.
pub const COPY_LIMIT: u64 = 10_000;
/// The most characters the value viewer shows of one value.
pub const VIEW_CHARS: usize = 4_000_000;
/// The most bytes of binary data the value viewer dumps as hex.
pub const DUMP_BYTES: usize = 64 * 1024;
/// The largest image the value viewer shows.
pub const IMAGE_BYTES: usize = 8 * 1024 * 1024;

impl Runtime {
    /// Row `row`, column `column` of result set `set`, in full up to [`VIEW_CHARS`].
    pub async fn cell_view(
        &self,
        rid: u64,
        set: usize,
        row: u64,
        column: usize,
    ) -> Result<CellView> {
        let r = self.running(rid)?;
        let window = r.execution.window(set, row, 1).await?;
        let value = window
            .rows
            .first()
            .and_then(|r| r.get(column))
            .ok_or_else(|| Error::internal("that cell does not exist"))?;
        let cell = treasury_core::format::display(
            value,
            &treasury_core::format::FormatOptions {
                max_chars: VIEW_CHARS,
                max_bytes: VIEW_CHARS / 2,
            },
        );
        let xml = match value {
            Value::Text(t) if !cell.truncated => treasury_core::inspect::indent_xml(t),
            _ => None,
        };
        let (dump, bytes, image) = match value {
            Value::Bytes(b) => (
                Some(treasury_core::inspect::hex_dump(&b.bytes, DUMP_BYTES)),
                b.total_len.or_else(|| u64::try_from(b.bytes.len()).ok()),
                treasury_core::inspect::image_type(&b.bytes)
                    .filter(|_| b.complete && b.bytes.len() <= IMAGE_BYTES)
                    .map(|mime| treasury_core::inspect::data_url(mime, &b.bytes)),
            ),
            _ => (None, None, None),
        };
        Ok(CellView {
            json: matches!(value, Value::Json(_) | Value::Document(_)),
            text: cell.text,
            null: cell.null,
            cut: cell.truncated,
            xml,
            dump,
            bytes,
            image,
        })
    }

    /// Rows `rows` and columns `columns` (by index) of result set `set`, as text in `format`.
    pub async fn copy(
        &self,
        rid: u64,
        set: usize,
        rows: Range<u64>,
        columns: &[usize],
        format: CopyFormat,
    ) -> Result<CopyView> {
        let r = self.running(rid)?;
        let status = r.execution.status();
        let all = status
            .sets
            .get(set)
            .map(|s| s.columns.clone())
            .ok_or_else(|| Error::internal("that result set does not exist"))?;
        let picked: Vec<Column> = columns
            .iter()
            .map(|&i| {
                all.get(i)
                    .cloned()
                    .ok_or_else(|| Error::internal("that column does not exist"))
            })
            .collect::<Result<_>>()?;
        let wanted = rows.end.saturating_sub(rows.start);
        let count = usize::try_from(wanted.min(COPY_LIMIT)).unwrap_or(usize::MAX);
        let window = r.execution.window(set, rows.start, count).await?;
        let data: Vec<Row> = window
            .rows
            .iter()
            .map(|row| {
                columns
                    .iter()
                    .map(|&i| row.get(i).cloned().unwrap_or(Value::Null))
                    .collect()
            })
            .collect();
        let format = match format {
            CopyFormat::Tsv => Format::tsv(),
            CopyFormat::Csv => Format::csv(),
            CopyFormat::Json => Format::Json,
            CopyFormat::Markdown => Format::Markdown,
            CopyFormat::Insert => {
                let live = self.live(&r.connection).await?;
                let QueryLanguage::Sql(dialect) = live.session.capabilities().language else {
                    return Err(Error::unsupported(
                        "INSERT statements are for SQL databases.",
                    ));
                };
                let source = live
                    .session
                    .analyzer()
                    .edit_source(&r.text)
                    .map_err(|why| {
                        Error::unsupported(format!(
                            "Copying as INSERT needs rows that come from one table. {why}"
                        ))
                    })?;
                Format::SqlInsert {
                    dialect,
                    schema: source.table.schema,
                    table: source.table.table,
                }
            }
        };
        Ok(CopyView {
            text: treasury_export::render_rows(&picked, &data, &format)?,
            rows: u64::try_from(data.len()).unwrap_or(u64::MAX),
            cut: wanted > COPY_LIMIT,
        })
    }
}
