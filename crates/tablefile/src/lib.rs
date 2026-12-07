//! Reading CSV, TSV and spreadsheet files as rows of text, for importing them into a table.
//!
//! Every cell comes out as text (or `None` for an empty spreadsheet cell); the caller checks
//! the text against the column it goes into. Spreadsheet numbers are written the way the
//! spreadsheet shows them by default (at most 15 significant digits), dates as ISO 8601.
//!
//! A CSV file is read as UTF-8 or UTF-16 when it starts with a byte order mark, as UTF-8 when it
//! is valid UTF-8, and as Windows-1252 otherwise, which is what spreadsheet programs on Windows
//! write when told to save "CSV" without a Unicode option.

#![forbid(unsafe_code)]

use calamine::{Data, Range, Reader};
use std::fmt;
use std::path::Path;

/// Why a file could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// A result of this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// What kind of file it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Delimited text: CSV, TSV and the like.
    Delimited,
    /// A workbook: Excel (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`) or OpenDocument (`.ods`).
    Workbook,
}

/// The file extensions read as workbooks.
pub const WORKBOOK_EXTENSIONS: &[&str] = &["xlsx", "xlsm", "xlsb", "xls", "ods"];

/// The delimiters tried when none is given, in order of preference.
pub const DELIMITERS: &[u8] = b",;\t|";

/// How to read a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The workbook sheet to read; the first one when `None`.
    pub sheet: Option<String>,
    /// The delimiter of a text file; found from its first lines when `None`.
    pub delimiter: Option<u8>,
    /// The first row holds the column names.
    pub header: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sheet: None,
            delimiter: None,
            header: true,
        }
    }
}

/// One row of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Where it is in the file, counted from 1 with the header row: the row number a
    /// spreadsheet shows, or the record number of a text file.
    pub number: u64,
    /// Its cells; `None` is an empty spreadsheet cell.
    pub cells: Vec<Option<String>>,
}

/// An open file: what was found about it, and its rows, read as they are asked for.
pub struct Rows {
    /// What kind of file it is.
    pub kind: Kind,
    /// The sheets of a workbook, in order; empty for a text file.
    pub sheets: Vec<String>,
    /// The sheet being read.
    pub sheet: Option<String>,
    /// The delimiter of a text file.
    pub delimiter: Option<u8>,
    /// The character encoding of a text file.
    pub encoding: Option<&'static str>,
    /// The column names: the header row, or `column 1`, `column 2` and so on. Rows can hold
    /// more cells than there are names.
    pub columns: Vec<String>,
    source: Source,
}

enum Source {
    Text {
        records: csv::StringRecordsIntoIter<std::io::Cursor<Vec<u8>>>,
        number: u64,
        /// The first row, when it was read to count the columns and holds data.
        first: Option<Vec<Option<String>>>,
    },
    Sheet {
        range: Range<Data>,
        /// The next row of the range to read.
        next: usize,
        /// The row number of the range's first row.
        top: u64,
    },
}

impl Iterator for Rows {
    type Item = Result<Row>;

    fn next(&mut self) -> Option<Result<Row>> {
        loop {
            let row = match &mut self.source {
                Source::Text {
                    records,
                    number,
                    first,
                } => {
                    if let Some(cells) = first.take() {
                        *number += 1;
                        Row {
                            number: *number,
                            cells,
                        }
                    } else {
                        let record = match records.next()? {
                            Ok(r) => r,
                            Err(e) => return Some(Err(text_error(&e))),
                        };
                        *number += 1;
                        Row {
                            number: *number,
                            cells: record.iter().map(|c| Some(c.to_owned())).collect(),
                        }
                    }
                }
                Source::Sheet { range, next, top } => {
                    let i = *next;
                    if i >= range.height() {
                        return None;
                    }
                    *next += 1;
                    let cells = (0..range.width())
                        .map(|c| range.get((i, c)).and_then(cell_text))
                        .collect();
                    Row {
                        number: *top + i as u64,
                        cells,
                    }
                }
            };
            // Blank lines and empty rows inside a sheet's used range hold nothing to import.
            if row
                .cells
                .iter()
                .all(|c| c.as_deref().is_none_or(str::is_empty))
            {
                continue;
            }
            return Some(Ok(row));
        }
    }
}

/// The kind of file at `path`, from its extension.
pub fn kind_of(path: &Path) -> Kind {
    let ext = extension(path);
    if WORKBOOK_EXTENSIONS.contains(&ext.as_str()) {
        Kind::Workbook
    } else {
        Kind::Delimited
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Opens the file at `path` and reads its header.
pub fn open(path: &Path, options: &Options) -> Result<Rows> {
    match kind_of(path) {
        Kind::Workbook => open_workbook(path, options),
        Kind::Delimited => {
            let bytes = std::fs::read(path).map_err(|e| io_error(path, &e))?;
            let default = if extension(path) == "tsv" || extension(path) == "tab" {
                b'\t'
            } else {
                b','
            };
            text_rows(bytes, options, default)
        }
    }
}

fn io_error(path: &Path, e: &std::io::Error) -> Error {
    Error(match e.kind() {
        std::io::ErrorKind::NotFound => format!("There is no file at {}.", path.display()),
        std::io::ErrorKind::PermissionDenied => {
            format!("Treasury may not read {}.", path.display())
        }
        _ => format!("{} could not be read: {e}", path.display()),
    })
}

fn text_error(e: &csv::Error) -> Error {
    Error(match e.position() {
        Some(p) => format!("The file could not be read at line {}: {e}", p.line()),
        None => format!("The file could not be read: {e}"),
    })
}

/// The text of `bytes` and the name of its encoding.
fn decode(bytes: Vec<u8>) -> (Vec<u8>, &'static str) {
    if let Some((encoding, bom)) = encoding_rs::Encoding::for_bom(&bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[bom..]);
        return (text.into_owned().into_bytes(), encoding.name());
    }
    match String::from_utf8(bytes) {
        Ok(text) => (text.into_bytes(), "UTF-8"),
        Err(e) => {
            let bytes = e.into_bytes();
            let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(&bytes);
            (text.into_owned().into_bytes(), "windows-1252")
        }
    }
}

fn reader(text: Vec<u8>, delimiter: u8) -> csv::Reader<std::io::Cursor<Vec<u8>>> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(std::io::Cursor::new(text))
}

/// The delimiter that splits the first lines of `text` into the same number of fields, the
/// most of them; `default` when none splits them.
pub fn sniff_delimiter(text: &[u8], default: u8) -> u8 {
    const SAMPLE: usize = 50;
    // Ends at a line break, so a long file is not read whole.
    let end = text
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == b'\n')
        .nth(SAMPLE)
        .map_or(text.len(), |(i, _)| i);
    let sample = &text[..end];
    // The delimiter that splits every sampled row the same way, into the most fields; else the
    // one that splits the first row into the most.
    let mut best: Option<(u8, usize)> = None;
    let mut loose: Option<(u8, usize)> = None;
    let candidates =
        std::iter::once(default).chain(DELIMITERS.iter().copied().filter(|d| *d != default));
    for d in candidates {
        let mut counts = Vec::new();
        let mut r = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(d)
            .from_reader(sample);
        for record in r.records().take(SAMPLE) {
            match record {
                Ok(rec) => counts.push(rec.len()),
                Err(_) => break,
            }
        }
        let Some(&first) = counts.first() else {
            continue;
        };
        if first < 2 {
            continue;
        }
        if loose.is_none_or(|(_, n)| first > n) {
            loose = Some((d, first));
        }
        if counts.iter().all(|c| *c == first) && best.is_none_or(|(_, n)| first > n) {
            best = Some((d, first));
        }
    }
    best.or(loose).map_or(default, |(d, _)| d)
}

fn text_rows(bytes: Vec<u8>, options: &Options, default: u8) -> Result<Rows> {
    let (text, encoding) = decode(bytes);
    let delimiter = options
        .delimiter
        .unwrap_or_else(|| sniff_delimiter(&text, default));
    let mut records = reader(text, delimiter).into_records();
    let mut number = 0;
    // The first row with anything in it names the columns or, without a header, counts them.
    let mut first = None;
    for record in records.by_ref() {
        let record = record.map_err(|e| text_error(&e))?;
        number += 1;
        if record.iter().any(|c| !c.is_empty()) {
            first = Some(record);
            break;
        }
    }
    let (columns, first) = match first {
        None => (Vec::new(), None),
        Some(r) if options.header => (names(r.iter().map(Some)), None),
        Some(r) => {
            number -= 1;
            (
                numbered(r.len()),
                Some(r.iter().map(|c| Some(c.to_owned())).collect()),
            )
        }
    };
    Ok(Rows {
        kind: Kind::Delimited,
        sheets: Vec::new(),
        sheet: None,
        delimiter: Some(delimiter),
        encoding: Some(encoding),
        columns,
        source: Source::Text {
            records,
            number,
            first,
        },
    })
}

/// Column names from a header row: blank ones are numbered.
fn names<'a>(header: impl Iterator<Item = Option<&'a str>>) -> Vec<String> {
    header
        .enumerate()
        .map(|(i, name)| match name.map(str::trim) {
            Some(n) if !n.is_empty() => n.to_owned(),
            _ => format!("column {}", i + 1),
        })
        .collect()
}

fn numbered(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("column {i}")).collect()
}

fn open_workbook(path: &Path, options: &Options) -> Result<Rows> {
    // The spreadsheet readers hide why a file could not be opened.
    std::fs::metadata(path).map_err(|e| io_error(path, &e))?;
    let mut book = calamine::open_workbook_auto(path).map_err(|e| match e {
        calamine::Error::Io(io) => io_error(path, &io),
        e => Error(format!(
            "{} could not be read as a spreadsheet: {e}",
            path.display()
        )),
    })?;
    let sheets = book.sheet_names();
    let sheet = match &options.sheet {
        Some(s) if sheets.contains(s) => s.clone(),
        Some(s) => return Err(Error(format!("The workbook has no sheet named {s}."))),
        None => sheets
            .first()
            .cloned()
            .ok_or_else(|| Error("The workbook has no sheets.".into()))?,
    };
    let range = book
        .worksheet_range(&sheet)
        .map_err(|e| Error(format!("The sheet {sheet} could not be read: {e}")))?;
    let top = range.start().map_or(1, |(row, _)| u64::from(row) + 1);
    let mut next = 0;
    // The first row with anything in it names the columns.
    while next < range.height()
        && (0..range.width()).all(|c| {
            range
                .get((next, c))
                .and_then(cell_text)
                .is_none_or(|t| t.is_empty())
        })
    {
        next += 1;
    }
    let columns = if next >= range.height() {
        Vec::new()
    } else if options.header {
        let header: Vec<Option<String>> = (0..range.width())
            .map(|c| range.get((next, c)).and_then(cell_text))
            .collect();
        next += 1;
        names(header.iter().map(Option::as_deref))
    } else {
        numbered(range.width())
    };
    Ok(Rows {
        kind: Kind::Workbook,
        sheets,
        sheet: Some(sheet),
        delimiter: None,
        encoding: None,
        columns,
        source: Source::Sheet { range, next, top },
    })
}

/// A spreadsheet cell as text; `None` when it is empty.
fn cell_text(cell: &Data) -> Option<String> {
    Some(match cell {
        Data::Empty => return None,
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => number(*f),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(d) if d.is_duration() => duration(d.as_f64()),
        Data::DateTime(d) => {
            let (y, mo, day, h, mi, s, ms) = d.to_ymd_hms_milli();
            let time = if ms == 0 {
                format!("{h:02}:{mi:02}:{s:02}")
            } else {
                format!("{h:02}:{mi:02}:{s:02}.{ms:03}")
            };
            let v = d.as_f64();
            if (0.0..1.0).contains(&v) {
                // A time of day without a date.
                time
            } else if (h, mi, s, ms) == (0, 0, 0, 0) {
                format!("{y:04}-{mo:02}-{day:02}")
            } else {
                format!("{y:04}-{mo:02}-{day:02} {time}")
            }
        }
        Data::Error(e) => e.to_string(),
    })
}

/// A spreadsheet number as the spreadsheet shows it by default: 15 significant digits, without
/// an exponent, and a whole number without a decimal point.
pub fn number(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    // Spreadsheets keep 15 significant digits; the binary value can hold noise past them
    // (0.1 + 0.2 is stored as 0.30000000000000004).
    let rounded: f64 = format!("{f:.14e}").parse().unwrap_or(f);
    if rounded.fract() == 0.0 && rounded.abs() < 1e15 {
        #[allow(clippy::cast_possible_truncation)]
        return (rounded as i64).to_string();
    }
    rounded.to_string()
}

/// A length of time in days as `hours:minutes:seconds`, the hours past 24 when it is longer
/// than a day.
fn duration(days: f64) -> String {
    #[allow(clippy::cast_possible_truncation)]
    let ms = (days * 86_400_000.0).round() as i64;
    let sign = if ms < 0 { "-" } else { "" };
    let ms = ms.unsigned_abs();
    let (h, m, s, rest) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if rest == 0 {
        format!("{sign}{h}:{m:02}:{s:02}")
    } else {
        format!("{sign}{h}:{m:02}:{s:02}.{rest:03}")
    }
}

#[cfg(test)]
mod tests;
