use super::*;
use std::io::Write;

fn file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::File::create(&path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
    (dir, path)
}

fn read(path: &Path, options: &Options) -> (Rows, Vec<Row>) {
    let mut rows = open(path, options).unwrap();
    let all = rows.by_ref().collect::<Result<Vec<_>>>().unwrap();
    (rows, all)
}

fn cells(row: &Row) -> Vec<&str> {
    row.cells
        .iter()
        .map(|c| c.as_deref().unwrap_or("<empty>"))
        .collect()
}

#[test]
fn the_delimiter_is_found_from_the_first_lines() {
    assert_eq!(sniff_delimiter(b"a,b,c\n1,2,3\n", b','), b',');
    assert_eq!(sniff_delimiter(b"a;b\n\"1,5\";2\n3,5;4\n", b','), b';');
    assert_eq!(sniff_delimiter(b"a\tb\tc\n1\t2\t3\n", b','), b'\t');
    assert_eq!(sniff_delimiter(b"a|b\n1|2\n", b','), b'|');
    // One column: the default.
    assert_eq!(sniff_delimiter(b"name\nann\nbob\n", b','), b',');
    assert_eq!(sniff_delimiter(b"name\nann\n", b'\t'), b'\t');
    // Ragged rows: the delimiter that splits the header most.
    assert_eq!(sniff_delimiter(b"a;b;c\n1;2\n", b','), b';');
}

#[test]
fn quoted_fields_hold_delimiters_quotes_and_line_breaks() {
    let (_d, path) = file(
        "people.csv",
        b"id,name,note\r\n1,\"Doe, Ann\",\"said \"\"hi\"\"\"\r\n2,Bob,\"two\nlines\"\r\n",
    );
    let (rows, all) = read(&path, &Options::default());
    assert_eq!(rows.kind, Kind::Delimited);
    assert_eq!(rows.delimiter, Some(b','));
    assert_eq!(rows.encoding, Some("UTF-8"));
    assert_eq!(rows.columns, ["id", "name", "note"]);
    assert_eq!(cells(&all[0]), ["1", "Doe, Ann", "said \"hi\""]);
    assert_eq!(cells(&all[1]), ["2", "Bob", "two\nlines"]);
    assert_eq!((all[0].number, all[1].number), (2, 3));
}

#[test]
fn blank_lines_are_skipped_and_short_rows_kept() {
    let (_d, path) = file("t.csv", b"\n\na,b\n1,2\n\n,\n3\n4,5,6\n");
    let (rows, all) = read(&path, &Options::default());
    assert_eq!(rows.columns, ["a", "b"]);
    let got: Vec<Vec<&str>> = all.iter().map(cells).collect();
    assert_eq!(got, vec![vec!["1", "2"], vec!["3"], vec!["4", "5", "6"]]);
}

#[test]
fn without_a_header_the_columns_are_numbered() {
    let (_d, path) = file("t.csv", b"1,ann\n2,bob\n");
    let options = Options {
        header: false,
        ..Options::default()
    };
    let (rows, all) = read(&path, &options);
    assert_eq!(rows.columns, ["column 1", "column 2"]);
    assert_eq!(all.len(), 2);
    assert_eq!(cells(&all[0]), ["1", "ann"]);
    assert_eq!(all[0].number, 1);
    // Blank header cells are numbered too.
    let (_d, path) = file("t.csv", b"id,,name\n");
    let (rows, all) = read(&path, &Options::default());
    assert_eq!(rows.columns, ["id", "column 2", "name"]);
    assert!(all.is_empty());
}

#[test]
fn the_given_delimiter_wins_and_tsv_files_default_to_tabs() {
    let (_d, path) = file("t.csv", b"a;b\n1;2\n");
    let options = Options {
        delimiter: Some(b','),
        ..Options::default()
    };
    let (rows, _) = read(&path, &options);
    assert_eq!(rows.columns, ["a;b"]);
    let (_d, path) = file("t.tsv", b"name\nann\n");
    let (rows, _) = read(&path, &Options::default());
    assert_eq!(rows.delimiter, Some(b'\t'));
}

#[test]
fn encodings_are_read_from_the_byte_order_mark_or_the_bytes() {
    let (_d, path) = file("t.csv", b"\xEF\xBB\xBFname\ncaf\xC3\xA9\n");
    let (rows, all) = read(&path, &Options::default());
    assert_eq!(rows.columns, ["name"]);
    assert_eq!(cells(&all[0]), ["café"]);
    assert_eq!(rows.encoding, Some("UTF-8"));

    let mut utf16 = vec![0xFF, 0xFE];
    for u in "name\ncafé\n".encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let (_d, path) = file("t.csv", &utf16);
    let (rows, all) = read(&path, &Options::default());
    assert_eq!(rows.encoding, Some("UTF-16LE"));
    assert_eq!(cells(&all[0]), ["café"]);

    // Not UTF-8: what spreadsheet programs on Windows write.
    let (_d, path) = file("t.csv", b"name\ncaf\xE9 \x80\n");
    let (rows, all) = read(&path, &Options::default());
    assert_eq!(rows.encoding, Some("windows-1252"));
    assert_eq!(cells(&all[0]), ["café €"]);
}

#[test]
fn missing_files_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("none.csv");
    let err = open(&path, &Options::default()).err().unwrap();
    assert!(err.0.starts_with("There is no file at"), "{err}");
    let err = open(&dir.path().join("none.xlsx"), &Options::default())
        .err()
        .unwrap();
    assert!(err.0.starts_with("There is no file at"), "{err}");
}

#[test]
fn numbers_read_as_spreadsheets_show_them() {
    assert_eq!(number(42.0), "42");
    assert_eq!(number(-3.0), "-3");
    assert_eq!(number(0.1 + 0.2), "0.3");
    assert_eq!(number(1.5), "1.5");
    assert_eq!(number(1e20), "100000000000000000000");
    assert_eq!(number(123_456_789.123_456_78), "123456789.123457");
    assert_eq!(number(-0.0), "0");
    assert_eq!(duration(1.5), "36:00:00");
    assert_eq!(duration(0.5 / 86_400.0), "0:00:00.500");
}

fn workbook(path: &Path) {
    use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};
    let mut book = Workbook::new();
    let date = Format::new().set_num_format("yyyy-mm-dd");
    let stamp = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
    let time = Format::new().set_num_format("hh:mm:ss");
    let first = book.add_worksheet();
    first.set_name("Notes").unwrap();
    first.write_string(0, 0, "nothing here").unwrap();
    let ws = book.add_worksheet();
    ws.set_name("People").unwrap();
    // The used range starts at B3: two empty rows and an empty column before it.
    for (c, name) in ["id", "name", "born", "seen", "at", "score", "active"]
        .iter()
        .enumerate()
    {
        ws.write_string(2, 1 + c as u16, *name).unwrap();
    }
    ws.write_number(3, 1, 1.0).unwrap();
    ws.write_string(3, 2, "Ann").unwrap();
    ws.write_datetime_with_format(3, 3, ExcelDateTime::from_ymd(1990, 5, 17).unwrap(), &date)
        .unwrap();
    ws.write_datetime_with_format(
        3,
        4,
        ExcelDateTime::from_ymd(2026, 12, 7)
            .unwrap()
            .and_hms(9, 30, 5)
            .unwrap(),
        &stamp,
    )
    .unwrap();
    ws.write_datetime_with_format(3, 5, ExcelDateTime::from_hms(14, 5, 0).unwrap(), &time)
        .unwrap();
    ws.write_number(3, 6, 0.1 + 0.2).unwrap();
    ws.write_boolean(3, 7, true).unwrap();
    // A row with empty cells, then an empty row, then one more.
    ws.write_number(4, 1, 2.0).unwrap();
    ws.write_string(4, 2, "").unwrap();
    ws.write_number(6, 1, 3.0).unwrap();
    ws.write_string(6, 2, "Cy").unwrap();
    book.save(path).unwrap();
}

#[test]
fn workbooks_are_read_by_sheet() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("people.xlsx");
    workbook(&path);
    assert_eq!(kind_of(&path), Kind::Workbook);
    let (rows, _) = read(&path, &Options::default());
    assert_eq!(rows.sheets, ["Notes", "People"]);
    assert_eq!(rows.sheet.as_deref(), Some("Notes"));
    assert_eq!(rows.columns, ["nothing here"]);

    let options = Options {
        sheet: Some("People".into()),
        ..Options::default()
    };
    let (rows, all) = read(&path, &options);
    assert_eq!(rows.kind, Kind::Workbook);
    assert_eq!(rows.delimiter, None);
    assert_eq!(
        rows.columns,
        ["id", "name", "born", "seen", "at", "score", "active"]
    );
    assert_eq!(all.len(), 3);
    assert_eq!(
        cells(&all[0]),
        [
            "1",
            "Ann",
            "1990-05-17",
            "2026-12-07 09:30:05",
            "14:05:00",
            "0.3",
            "true"
        ]
    );
    // Rows are numbered as the spreadsheet numbers them.
    assert_eq!(all[0].number, 4);
    assert_eq!(all[1].cells[0].as_deref(), Some("2"));
    // An empty string is written as an empty cell.
    assert_eq!(all[1].cells[2], None);
    assert_eq!(all[1].cells[3], None);
    assert_eq!(all[2].number, 7);
    assert_eq!(cells(&all[2])[..2], ["3", "Cy"]);

    let options = Options {
        sheet: Some("Missing".into()),
        ..Options::default()
    };
    let err = open(&path, &options).err().unwrap();
    assert_eq!(err.0, "The workbook has no sheet named Missing.");

    let options = Options {
        sheet: Some("People".into()),
        header: false,
        ..Options::default()
    };
    let (rows, all) = read(&path, &options);
    assert_eq!(rows.columns.len(), 7);
    assert_eq!(rows.columns[0], "column 1");
    assert_eq!(all.len(), 4);
    assert_eq!(all[0].number, 3);
}

#[test]
fn a_file_that_is_no_workbook_says_so() {
    let (_d, path) = file("t.xlsx", b"id,name\n1,ann\n");
    let err = open(&path, &Options::default()).err().unwrap();
    assert!(
        err.0.contains("could not be read as a spreadsheet"),
        "{err}"
    );
}

#[test]
fn opendocument_sheets_are_read_too() {
    use zip::write::SimpleFileOptions;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("people.ods");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/vnd.oasis.opendocument.spreadsheet")
        .unwrap();
    z.start_file("META-INF/manifest.xml", stored).unwrap();
    z.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#,
    )
    .unwrap();
    z.start_file("content.xml", stored).unwrap();
    z.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2">
<office:body><office:spreadsheet><table:table table:name="People">
<table:table-row>
<table:table-cell office:value-type="string"><text:p>id</text:p></table:table-cell>
<table:table-cell office:value-type="string"><text:p>name</text:p></table:table-cell>
</table:table-row>
<table:table-row>
<table:table-cell office:value-type="float" office:value="7"><text:p>7</text:p></table:table-cell>
<table:table-cell office:value-type="string"><text:p>Ann</text:p></table:table-cell>
</table:table-row>
</table:table></office:spreadsheet></office:body></office:document-content>"#,
    )
    .unwrap();
    z.finish().unwrap();
    let (rows, all) = read(&path, &Options::default());
    assert_eq!(rows.kind, Kind::Workbook);
    assert_eq!(rows.sheets, ["People"]);
    assert_eq!(rows.columns, ["id", "name"]);
    assert_eq!(all.len(), 1);
    assert_eq!(cells(&all[0]), ["7", "Ann"]);
}
