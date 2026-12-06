//! Editing keys for the statement editor: Ctrl+/ comments lines out and back in, Tab and
//! Shift+Tab indent and outdent them, and Enter starts the new line at the indentation of the
//! one before. Each works out one replacement of the text, so a single Ctrl+Z takes it back.
//!
//! Offsets here are bytes; the DOM counts UTF-16 units, which [`units_at`] and [`byte_at`]
//! convert between.

/// The indentation Tab adds.
pub const INDENT: &str = "    ";

/// One change to the editor's text: `from..to` (bytes) becomes `insert`, and then `select`
/// (bytes in the new text) is selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub from: usize,
    pub to: usize,
    pub insert: String,
    pub select: (usize, usize),
}

/// The UTF-16 offset of byte `byte` of `text`.
pub fn units_at(text: &str, byte: usize) -> u32 {
    let byte = byte.min(text.len());
    let byte = (0..=byte)
        .rev()
        .find(|b| text.is_char_boundary(*b))
        .unwrap_or(0);
    u32::try_from(text[..byte].encode_utf16().count()).unwrap_or(u32::MAX)
}

/// The byte offset of UTF-16 offset `units` of `text`.
pub fn byte_at(text: &str, units: u32) -> usize {
    let mut seen = 0u32;
    for (i, c) in text.char_indices() {
        if seen >= units {
            return i;
        }
        seen += u32::try_from(c.len_utf16()).unwrap_or(2);
    }
    text.len()
}

/// The lines `start..end` touches, as a byte range from the first one's start to the last
/// one's end (before its line break). A selection that ends at the very start of a line does
/// not take that line in.
fn line_span(text: &str, start: usize, end: usize) -> (usize, usize) {
    let end = if end > start && text[..end].ends_with('\n') {
        end - 1
    } else {
        end
    };
    let from = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let to = text[end..].find('\n').map_or(text.len(), |i| end + i);
    (from, to)
}

/// Leading spaces and tabs of `line`, in bytes.
fn indentation(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Rewrites each line of `start..end` with `change`, which gets the line and returns the new
/// line and how many bytes it gained (negative when it lost some) at which offset in the line.
/// The selection follows the text: a caret stays where it was in its line, a selection covers
/// the lines.
fn per_line(
    text: &str,
    start: usize,
    end: usize,
    change: impl Fn(&str) -> (String, isize, usize),
) -> Option<TextEdit> {
    let (from, to) = line_span(text, start, end);
    let mut out = Vec::new();
    let mut changed = false;
    let mut caret_shift = 0isize;
    let mut at = from;
    for line in text[from..to].split('\n') {
        let (new, delta, col) = change(line);
        changed |= new != line;
        if start == end && (at..=at + line.len()).contains(&start) && start >= at + col {
            // The caret moves with the text after the change, but never before it.
            caret_shift = delta.max(-((start - at - col) as isize));
        }
        at += line.len() + 1;
        out.push(new);
    }
    if !changed {
        return None;
    }
    let insert = out.join("\n");
    let select = if start == end {
        let c = start.saturating_add_signed(caret_shift);
        (c, c)
    } else {
        (from, from + insert.len())
    };
    Some(TextEdit {
        from,
        to,
        insert,
        select,
    })
}

/// Comments the lines of `start..end` out with `marker` (`--` for SQL, `#` for Redis), or
/// back in when every line holding text already is.
pub fn toggle_comment(text: &str, start: usize, end: usize, marker: &str) -> Option<TextEdit> {
    let (from, to) = line_span(text, start, end);
    let lines: Vec<&str> = text[from..to].split('\n').collect();
    let filled: Vec<&&str> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let commented = !filled.is_empty() && filled.iter().all(|l| l.trim_start().starts_with(marker));
    if commented {
        return per_line(text, start, end, |line| {
            let col = indentation(line);
            let rest = &line[col..];
            match rest.strip_prefix(marker) {
                Some(after) => {
                    let after = after.strip_prefix(' ').unwrap_or(after);
                    let removed = rest.len() - after.len();
                    (format!("{}{after}", &line[..col]), -(removed as isize), col)
                }
                None => (line.to_owned(), 0, col),
            }
        });
    }
    // The marker goes at the indentation of the least indented line, so the block keeps its
    // shape; lines without text stay as they are, unless all of them are without text.
    let col = filled.iter().map(|l| indentation(l)).min().unwrap_or(0);
    let all_blank = filled.is_empty();
    per_line(text, start, end, |line| {
        if line.trim().is_empty() && !all_blank {
            return (line.to_owned(), 0, 0);
        }
        let col = col.min(line.len());
        let added = marker.len() + 1;
        (
            format!("{}{marker} {}", &line[..col], &line[col..]),
            added as isize,
            col,
        )
    })
}

/// Tab: with no selection, or one inside a line, the caret's line moves right; a selection
/// over several lines moves them all. Lines without text stay as they are.
pub fn indent(text: &str, start: usize, end: usize) -> TextEdit {
    if start == end {
        return TextEdit {
            from: start,
            to: start,
            insert: INDENT.to_owned(),
            select: (start + INDENT.len(), start + INDENT.len()),
        };
    }
    let (from, to) = line_span(text, start, end);
    let one_line = !text[from..to].contains('\n');
    per_line(text, start, end, |line| {
        if line.trim().is_empty() && !one_line {
            (line.to_owned(), 0, 0)
        } else {
            (format!("{INDENT}{line}"), INDENT.len() as isize, 0)
        }
    })
    .unwrap_or(TextEdit {
        from: start,
        to: start,
        insert: String::new(),
        select: (start, end),
    })
}

/// Shift+Tab: the lines of `start..end` move left by one indentation step, or one tab;
/// `None` when none of them is indented.
pub fn outdent(text: &str, start: usize, end: usize) -> Option<TextEdit> {
    per_line(text, start, end, |line| {
        let removed = if line.starts_with('\t') {
            1
        } else {
            line.bytes()
                .take(INDENT.len())
                .take_while(|b| *b == b' ')
                .count()
        };
        (line[removed..].to_owned(), -(removed as isize), 0)
    })
}

/// Enter: a line break, and the indentation of the line the caret was on (as far as the
/// caret), in place of the selection.
pub fn newline(text: &str, start: usize, end: usize) -> TextEdit {
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[line_start..start];
    let indent = &before[..indentation(before)];
    let insert = format!("\n{indent}");
    let caret = start + insert.len();
    TextEdit {
        from: start,
        to: end,
        insert,
        select: (caret, caret),
    }
}

/// `text` with `edit` made.
#[cfg(test)]
fn apply(text: &str, edit: &TextEdit) -> String {
    format!("{}{}{}", &text[..edit.from], edit.insert, &text[edit.to..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_comment_out_and_back_in() {
        let text = "SELECT 1;\n  SELECT 2;\n\n    SELECT 3;\nSELECT 4;";
        let start = text.find("  SELECT 2").unwrap();
        let end = text.find("SELECT 4").unwrap();
        let e = toggle_comment(text, start, end, "--").unwrap();
        let out = apply(text, &e);
        assert_eq!(
            out,
            "SELECT 1;\n  -- SELECT 2;\n\n  --   SELECT 3;\nSELECT 4;"
        );
        // The selection covers the lines changed, so the same key takes them back.
        assert_eq!(
            &out[e.select.0..e.select.1],
            "  -- SELECT 2;\n\n  --   SELECT 3;"
        );
        let back = toggle_comment(&out, e.select.0, e.select.1, "--").unwrap();
        assert_eq!(apply(&out, &back), text);
    }

    #[test]
    fn a_caret_comments_its_own_line_and_stays_with_its_text() {
        let text = "a\n  select x\nb";
        let caret = text.find("x").unwrap();
        let e = toggle_comment(text, caret, caret, "--").unwrap();
        let out = apply(text, &e);
        assert_eq!(out, "a\n  -- select x\nb");
        assert_eq!(&out[e.select.0..], "x\nb");
        let back = toggle_comment(&out, e.select.0, e.select.0, "--").unwrap();
        assert_eq!(apply(&out, &back), text);
        assert_eq!(&text[back.select.0..], "x\nb");
        // Redis comments start with #; a marker without a space after it comes off too.
        let redis = "#GET a";
        let e = toggle_comment(redis, 0, 0, "#").unwrap();
        assert_eq!(apply(redis, &e), "GET a");
    }

    #[test]
    fn tab_indents_and_shift_tab_outdents() {
        let text = "SELECT\na,\n\nb";
        let e = indent(text, 0, text.len());
        let out = apply(text, &e);
        assert_eq!(out, "    SELECT\n    a,\n\n    b");
        let back = outdent(&out, e.select.0, e.select.1).unwrap();
        assert_eq!(apply(&out, &back), text);
        assert!(outdent(text, 0, text.len()).is_none());
        // No selection: spaces at the caret.
        let e = indent("ab", 1, 1);
        assert_eq!(apply("ab", &e), "a    b");
        assert_eq!(e.select, (5, 5));
        // A tab, or fewer spaces than a step, come off as they are.
        let mixed = "\tx\n  y";
        let e = outdent(mixed, 0, mixed.len()).unwrap();
        assert_eq!(apply(mixed, &e), "x\ny");
        // Shift+Tab with a caret keeps it on its text.
        let text = "        z";
        let e = outdent(text, 8, 8).unwrap();
        assert_eq!(apply(text, &e), "    z");
        assert_eq!(e.select, (4, 4));
    }

    #[test]
    fn a_selection_ending_at_a_line_start_leaves_that_line_alone() {
        let text = "a\nb\nc";
        let e = indent(text, 0, 4);
        assert_eq!(apply(text, &e), "    a\n    b\nc");
    }

    #[test]
    fn enter_keeps_the_indentation() {
        let text = "SELECT\n    a,";
        let e = newline(text, text.len(), text.len());
        assert_eq!(apply(text, &e), "SELECT\n    a,\n    ");
        assert_eq!(e.select.0, text.len() + 5);
        // The caret inside the indentation takes only what is before it.
        let e = newline(text, 9, 9);
        assert_eq!(e.insert, "\n  ");
        // A selection is replaced.
        let e = newline("ab", 0, 2);
        assert_eq!(apply("ab", &e), "\n");
    }

    #[test]
    fn offsets_convert_between_bytes_and_utf16() {
        let text = "é😀x";
        assert_eq!(units_at(text, 0), 0);
        assert_eq!(units_at(text, 2), 1);
        assert_eq!(units_at(text, 6), 3);
        assert_eq!(units_at(text, text.len()), 4);
        assert_eq!(byte_at(text, 1), 2);
        assert_eq!(byte_at(text, 3), 6);
        assert_eq!(byte_at(text, 4), 7);
        assert_eq!(byte_at(text, 99), text.len());
        // Inside a character: the start of it.
        assert_eq!(units_at(text, 1), 0);
    }
}
