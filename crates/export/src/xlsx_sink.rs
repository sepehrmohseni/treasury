//! Excel (.xlsx) export. Rows stream to the workbook one at a time in its constant-memory mode,
//! so a large result never sits in memory whole; its scratch files go in the destination
//! folder, next to the export's own temporary file.
//!
//! Each value gets the cell type that keeps it exact: booleans, numbers that a spreadsheet can
//! hold without rounding (integers up to 2^53, decimals of up to 15 digits), dates and times as
//! Excel dates. Anything else is text, so no digit is ever rounded. The header row is bold and
//! stays in view, and a result longer than a sheet goes on into the next one.

use crate::{Sink, io_error};
use rust_xlsxwriter::{Format, Workbook, XlsxError};
use treasury_core::cursor::RowSink;
use treasury_core::exec::{Column, Row};
use treasury_core::format::full_text;
use treasury_core::json::to_json;
use treasury_core::value::Value;
use treasury_core::{Error, ErrorKind, Result};

/// Rows in a sheet, the header among them.
const SHEET_ROWS: u32 = 1_048_576;
/// Columns in a sheet.
const SHEET_COLUMNS: usize = 16_384;
/// Characters in a cell.
const CELL_CHARS: usize = 32_767;
/// The largest integer a spreadsheet holds exactly.
const EXACT_INT: i128 = (1 << 53) - 1;
/// Days from Excel's day zero (1899-12-30) to the Unix epoch.
const EPOCH_SERIAL: f64 = 25_569.0;
/// Excel's first correct date, 1900-03-01, and its last, 9999-12-31.
const FIRST_SERIAL: f64 = 61.0;
const LAST_SERIAL: f64 = 2_958_466.0;

/// One cell as the workbook stores it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cell {
    Empty,
    Bool(bool),
    Number(f64),
    Date(f64),
    DateTime(f64),
    Time(f64),
    Text(String),
}

/// The decimal string `s` as a number, when it has at most 15 significant digits.
fn exact_decimal(s: &str) -> Option<f64> {
    let t = s.trim();
    let body = t.strip_prefix(['-', '+']).unwrap_or(t);
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    if int.is_empty() && frac.is_empty()
        || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{int}{frac}");
    let significant = digits.trim_start_matches('0').trim_end_matches('0').len();
    if significant > 15 {
        return None;
    }
    t.parse::<f64>().ok().filter(|f| f.is_finite())
}

fn serial(days: f64) -> Option<f64> {
    let s = days + EPOCH_SERIAL;
    (FIRST_SERIAL..LAST_SERIAL).contains(&s).then_some(s)
}

/// How `v` is written.
pub(crate) fn cell(v: &Value) -> Cell {
    let int = |i: i128| {
        if (-EXACT_INT..=EXACT_INT).contains(&i) {
            Cell::Number(i as f64)
        } else {
            Cell::Text(i.to_string())
        }
    };
    match v {
        Value::Null => Cell::Empty,
        Value::Bool(b) => Cell::Bool(*b),
        Value::I64(i) => int(i128::from(*i)),
        Value::U64(u) => int(i128::from(*u)),
        Value::I128(i) => int(*i),
        Value::U128(u) => i128::try_from(*u).map_or_else(|_| Cell::Text(u.to_string()), int),
        Value::F32(f) if f.is_finite() => Cell::Number(f64::from(*f)),
        Value::F64(f) if f.is_finite() => Cell::Number(*f),
        Value::Decimal(d) => exact_decimal(d).map_or_else(|| Cell::Text(d.clone()), Cell::Number),
        Value::Date(d) => {
            serial(f64::from(d.days)).map_or_else(|| Cell::Text(full_text(v)), Cell::Date)
        }
        Value::Timestamp(ts) => {
            let days = (ts.secs as f64 + f64::from(ts.nanos) / 1e9) / 86_400.0;
            serial(days).map_or_else(|| Cell::Text(full_text(v)), Cell::DateTime)
        }
        Value::Time(t) if t.nanos < 86_400_000_000_000 => {
            Cell::Time(t.nanos as f64 / 86_400_000_000_000.0)
        }
        Value::List(_) | Value::Composite(_) | Value::Map(_) | Value::Document(_) => {
            Cell::Text(to_json(v).to_string())
        }
        _ => Cell::Text(full_text(v)),
    }
}

fn xlsx_error(e: XlsxError) -> Error {
    match e {
        XlsxError::IoError(io) => io_error(&io),
        other => Error::internal(format!("The Excel file could not be written: {other}.")),
    }
}

pub(crate) struct XlsxSink {
    tmp: Option<tempfile::NamedTempFile>,
    workbook: Workbook,
    header: Format,
    date: Format,
    datetime: Format,
    time: Format,
    columns: Vec<Column>,
    /// The sheet being written, from 0, and its next row (0 before the first sheet).
    sheet: usize,
    row: u32,
    /// Rows in a sheet: [`SHEET_ROWS`], fewer in tests.
    sheet_rows: u32,
}

impl XlsxSink {
    pub(crate) fn new(tmp: tempfile::NamedTempFile) -> Result<Self> {
        let mut workbook = Workbook::new();
        if let Some(dir) = tmp.path().parent() {
            workbook.set_tempdir(dir).map_err(xlsx_error)?;
        }
        Ok(Self {
            tmp: Some(tmp),
            workbook,
            header: Format::new().set_bold(),
            date: Format::new().set_num_format("yyyy-mm-dd"),
            datetime: Format::new().set_num_format("yyyy-mm-dd hh:mm:ss"),
            time: Format::new().set_num_format("hh:mm:ss"),
            columns: Vec::new(),
            sheet: 0,
            row: 0,
            sheet_rows: SHEET_ROWS,
        })
    }

    /// Starts sheet `self.sheet` with the header row.
    fn start_sheet(&mut self) -> Result<()> {
        let name = if self.sheet == 0 {
            "Result".to_owned()
        } else {
            format!("Result {}", self.sheet + 1)
        };
        let ws = self
            .workbook
            .add_worksheet_with_constant_memory()
            .map_err(xlsx_error)?;
        ws.set_name(&name).map_err(xlsx_error)?;
        for (i, c) in self.columns.iter().enumerate() {
            let col = u16::try_from(i).map_err(|_| too_wide(self.columns.len()))?;
            let name: String = c.name.chars().take(CELL_CHARS).collect();
            ws.write_string_with_format(0, col, &name, &self.header)
                .map_err(xlsx_error)?;
            let width = (c.name.chars().count() + 2).clamp(10, 40);
            ws.set_column_width(col, width as f64).map_err(xlsx_error)?;
        }
        ws.set_freeze_panes(1, 0).map_err(xlsx_error)?;
        self.row = 1;
        Ok(())
    }
}

fn too_wide(n: usize) -> Error {
    Error::new(
        ErrorKind::Unsupported,
        format!(
            "The result has {n} columns and an Excel sheet holds {SHEET_COLUMNS}. Export to CSV \
             or Parquet instead."
        ),
    )
}

impl RowSink for XlsxSink {
    fn begin(&mut self, columns: &[Column]) -> Result<()> {
        if columns.len() > SHEET_COLUMNS {
            return Err(too_wide(columns.len()));
        }
        self.columns = columns.to_vec();
        self.start_sheet()
    }

    fn rows(&mut self, rows: &[Row]) -> Result<()> {
        for row in rows {
            if self.row >= self.sheet_rows {
                self.sheet += 1;
                self.start_sheet()?;
            }
            let r = self.row;
            let ws = self
                .workbook
                .worksheet_from_index(self.sheet)
                .map_err(xlsx_error)?;
            for (i, v) in row.iter().enumerate() {
                let c = u16::try_from(i).map_err(|_| too_wide(i + 1))?;
                let written = match cell(v) {
                    Cell::Empty => continue,
                    Cell::Bool(b) => ws.write_boolean(r, c, b),
                    Cell::Number(n) => ws.write_number(r, c, n),
                    Cell::Date(n) => ws.write_number_with_format(r, c, n, &self.date),
                    Cell::DateTime(n) => ws.write_number_with_format(r, c, n, &self.datetime),
                    Cell::Time(n) => ws.write_number_with_format(r, c, n, &self.time),
                    Cell::Text(t) => {
                        if t.chars().count() > CELL_CHARS {
                            let column = self.columns.get(i).map_or("?", |c| c.name.as_str());
                            return Err(Error::new(
                                ErrorKind::Unsupported,
                                format!(
                                    "A value in column {column} is longer than the \
                                     {CELL_CHARS} characters an Excel cell holds. Export to \
                                     CSV, JSON or Parquet instead."
                                ),
                            ));
                        }
                        ws.write_string(r, c, t)
                    }
                };
                written.map_err(xlsx_error)?;
            }
            self.row += 1;
        }
        Ok(())
    }
}

impl Sink for XlsxSink {
    fn finish(mut self: Box<Self>) -> Result<tempfile::NamedTempFile> {
        // A workbook needs a sheet, even for a result without columns.
        if self.row == 0 {
            self.start_sheet()?;
        }
        let mut tmp = self
            .tmp
            .take()
            .ok_or_else(|| Error::internal("export already finished"))?;
        self.workbook
            .save_to_writer(tmp.as_file_mut())
            .map_err(xlsx_error)?;
        Ok(tmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use treasury_core::value::{Date, Time, Timestamp};

    #[test]
    fn numbers_stay_exact_or_become_text() {
        assert_eq!(cell(&Value::I64(42)), Cell::Number(42.0));
        assert_eq!(
            cell(&Value::I64(i64::MAX)),
            Cell::Text("9223372036854775807".into())
        );
        assert_eq!(
            cell(&Value::Decimal("1234.50".into())),
            Cell::Number(1234.5)
        );
        assert_eq!(
            cell(&Value::Decimal("12345678901234567.1".into())),
            Cell::Text("12345678901234567.1".into())
        );
        assert_eq!(
            cell(&Value::Decimal("NaN".into())),
            Cell::Text("NaN".into())
        );
        assert_eq!(cell(&Value::F64(f64::NAN)), Cell::Text("NaN".into()));
        assert_eq!(cell(&Value::Null), Cell::Empty);
        assert_eq!(cell(&Value::Bool(true)), Cell::Bool(true));
    }

    #[test]
    fn dates_become_excel_dates_where_excel_has_them() {
        // 2024-02-29 is day 19 782 of the Unix epoch and day 45 351 of Excel's.
        assert_eq!(
            cell(&Value::Date(Date { days: 19_782 })),
            Cell::Date(45_351.0)
        );
        // Before 1900-03-01 Excel's calendar is wrong, so the date stays text.
        assert!(matches!(
            cell(&Value::Date(Date { days: -25_569 })),
            Cell::Text(_)
        ));
        assert_eq!(
            cell(&Value::Timestamp(Timestamp {
                secs: 43_200,
                nanos: 0
            })),
            Cell::DateTime(25_569.5)
        );
        assert_eq!(
            cell(&Value::Time(Time {
                nanos: 21_600_000_000_000
            })),
            Cell::Time(0.25)
        );
    }

    #[test]
    fn a_full_sheet_goes_on_in_the_next_one_with_the_header_again() {
        use crate::tests::{xml_cell, zip_entry};
        use treasury_core::exec::ValueKind;
        let dir = tempfile::tempdir().unwrap();
        let tmp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let mut sink = Box::new(XlsxSink::new(tmp).unwrap());
        // The header and two rows to a sheet.
        sink.sheet_rows = 3;
        sink.begin(&[Column::new("n", "int8", ValueKind::Integer)])
            .unwrap();
        let rows: Vec<Row> = (1..=5).map(|i| vec![Value::I64(i)]).collect();
        sink.rows(&rows[..3]).unwrap();
        sink.rows(&rows[3..]).unwrap();
        let path = dir.path().join("out.xlsx");
        sink.finish().unwrap().persist(&path).unwrap();
        let book = zip_entry(&path, "xl/workbook.xml").unwrap();
        for name in ["\"Result\"", "\"Result 2\"", "\"Result 3\""] {
            assert!(book.contains(name), "{book}");
        }
        for (sheet, first, last) in [(1, "1", Some("2")), (2, "3", Some("4")), (3, "5", None)] {
            let xml = zip_entry(&path, &format!("xl/worksheets/sheet{sheet}.xml")).unwrap();
            assert!(xml_cell(&xml, "A1").contains(">n<"), "{xml}");
            assert!(
                xml_cell(&xml, "A2").contains(&format!("<v>{first}</v>")),
                "{xml}"
            );
            match last {
                Some(v) => assert!(
                    xml_cell(&xml, "A3").contains(&format!("<v>{v}</v>")),
                    "{xml}"
                ),
                None => assert_eq!(xml_cell(&xml, "A3"), "", "{xml}"),
            }
        }
        assert!(zip_entry(&path, "xl/worksheets/sheet4.xml").is_none());
    }

    #[test]
    fn decimals_count_significant_digits() {
        assert_eq!(exact_decimal("0.000000000000001"), Some(1e-15));
        assert_eq!(exact_decimal("-000123.4500"), Some(-123.45));
        assert_eq!(
            exact_decimal("1234567890.12345"),
            Some(1_234_567_890.123_45)
        );
        assert_eq!(exact_decimal("1234567890.123456"), None);
        assert_eq!(exact_decimal("1e5"), None);
        assert_eq!(exact_decimal(""), None);
    }
}
