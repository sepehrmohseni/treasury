//! Looking into one value for the value viewer: binary data as a hex dump, the kind of image it
//! holds, and XML laid out on indented lines.

/// Bytes on one line of a hex dump.
const PER_LINE: usize = 16;

/// `bytes` as lines of an offset, sixteen bytes in hex and the same bytes as ASCII, at most
/// `limit` bytes of them.
pub fn hex_dump(bytes: &[u8], limit: usize) -> String {
    let shown = &bytes[..bytes.len().min(limit)];
    let mut out = String::with_capacity(shown.len() / PER_LINE * 78 + 78);
    for (n, line) in shown.chunks(PER_LINE).enumerate() {
        out.push_str(&format!("{:08x} ", n * PER_LINE));
        for i in 0..PER_LINE {
            if i == PER_LINE / 2 {
                out.push(' ');
            }
            match line.get(i) {
                Some(b) => out.push_str(&format!(" {b:02x}")),
                None => out.push_str("   "),
            }
        }
        out.push_str("  |");
        out.extend(line.iter().map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                char::from(b)
            } else {
                '.'
            }
        }));
        out.push_str("|\n");
    }
    out
}

/// The MIME type of the image `bytes` hold, by their first bytes: PNG, JPEG, GIF or WebP.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// `bytes` as a `data:` URL of type `mime`, in standard base64, for an image the viewer shows.
pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(mime.len() + 13 + bytes.len().div_ceil(3) * 4);
    out.push_str("data:");
    out.push_str(mime);
    out.push_str(";base64,");
    for group in bytes.chunks(3) {
        let n = group
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= group.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// One piece of an XML text: markup between `<` and `>`, or the text between markup.
enum Piece<'a> {
    Open(&'a str, &'a str),
    Close(&'a str, &'a str),
    /// Self-closing elements, comments, CDATA, declarations and processing instructions.
    Alone(&'a str),
    Text(&'a str),
}

/// The name of the element a tag such as `<a href="x">` or `</a>` names.
fn tag_name(tag: &str) -> &str {
    let inner = tag.trim_start_matches('<').trim_start_matches('/');
    let end = inner
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(inner.len());
    &inner[..end]
}

/// `text` cut into markup and text, or `None` when a `<` is never closed.
fn pieces(text: &str) -> Option<Vec<Piece<'_>>> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            out.push(Piece::Text(&rest[..end]));
            rest = &rest[end..];
            continue;
        }
        let end = if rest.starts_with("<!--") {
            rest.find("-->")? + 3
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>")? + 3
        } else if rest.starts_with("<?") {
            rest.find("?>")? + 2
        } else {
            markup_end(rest)?
        };
        let tag = &rest[..end];
        out.push(if tag.starts_with("</") {
            Piece::Close(tag, tag_name(tag))
        } else if tag.starts_with("<!") || tag.starts_with("<?") || tag.ends_with("/>") {
            Piece::Alone(tag)
        } else {
            Piece::Open(tag, tag_name(tag))
        });
        rest = &rest[end..];
    }
    Some(out)
}

/// Where the tag at the start of `text` ends, past its `>`; a `>` inside a quoted attribute
/// value does not end it.
fn markup_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// `text` laid out with each element on its own line, indented by two spaces for each element
/// it is in; an element that holds only text stays on one line. `None` when `text` does not
/// look like one well-formed XML document, so it is shown as it came.
pub fn indent_xml(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if !trimmed.starts_with('<') || !trimmed.ends_with('>') {
        return None;
    }
    let pieces = pieces(trimmed)?;
    let mut out = String::with_capacity(trimmed.len() + trimmed.len() / 4);
    let mut open: Vec<&str> = Vec::new();
    let mut i = 0;
    let mut roots = 0;
    let line = |out: &mut String, depth: usize, s: &str| {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(s);
    };
    while i < pieces.len() {
        match &pieces[i] {
            Piece::Open(tag, name) => {
                if open.is_empty() {
                    roots += 1;
                }
                // `<a>text</a>` stays on one line.
                if let (Some(Piece::Text(t)), Some(Piece::Close(close, n))) =
                    (pieces.get(i + 1), pieces.get(i + 2))
                    && n == name
                {
                    line(&mut out, open.len(), &format!("{tag}{}{close}", t.trim()));
                    i += 3;
                    continue;
                }
                if let Some(Piece::Close(close, n)) = pieces.get(i + 1)
                    && n == name
                {
                    line(&mut out, open.len(), &format!("{tag}{close}"));
                    i += 2;
                    continue;
                }
                line(&mut out, open.len(), tag);
                open.push(name);
            }
            Piece::Close(tag, name) => {
                if open.pop() != Some(name) {
                    return None;
                }
                line(&mut out, open.len(), tag);
            }
            Piece::Alone(tag) => line(&mut out, open.len(), tag),
            Piece::Text(t) => {
                let t = t.trim();
                if !t.is_empty() {
                    if open.is_empty() {
                        return None;
                    }
                    line(&mut out, open.len(), t);
                }
            }
        }
        i += 1;
    }
    (open.is_empty() && roots == 1).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_dump_as_offset_hex_and_ascii() {
        let dump = hex_dump(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR and more", 64);
        let lines: Vec<&str> = dump.lines().collect();
        assert_eq!(
            lines[0],
            "00000000  89 50 4e 47 0d 0a 1a 0a  00 00 00 0d 49 48 44 52  |.PNG........IHDR|"
        );
        assert_eq!(
            lines[1],
            "00000010  20 61 6e 64 20 6d 6f 72  65                       | and more|"
        );
        assert_eq!(hex_dump(&[0u8; 100], 20).lines().count(), 2);
        assert_eq!(hex_dump(&[], 10), "");
    }

    #[test]
    fn images_are_known_by_their_first_bytes() {
        assert_eq!(image_type(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(image_type(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(image_type(b"GIF89a..."), Some("image/gif"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(image_type(b"hello"), None);
    }

    #[test]
    fn data_urls_are_standard_base64() {
        assert_eq!(data_url("image/png", b""), "data:image/png;base64,");
        assert_eq!(data_url("a/b", b"f"), "data:a/b;base64,Zg==");
        assert_eq!(data_url("a/b", b"fo"), "data:a/b;base64,Zm8=");
        assert_eq!(data_url("a/b", b"foo"), "data:a/b;base64,Zm9v");
        assert_eq!(data_url("a/b", b"foobar"), "data:a/b;base64,Zm9vYmFy");
        assert_eq!(data_url("a/b", &[0xff, 0xfe, 0xfd]), "data:a/b;base64,//79");
    }

    #[test]
    fn xml_is_laid_out_by_depth() {
        assert_eq!(
            indent_xml(
                "<?xml version=\"1.0\"?><order id=\"7\"><!-- one --><item qty=\"2\">pen</item>\
                 <note/><empty></empty><tags><tag>a &gt; b</tag></tags></order>"
            )
            .unwrap(),
            "<?xml version=\"1.0\"?>\n<order id=\"7\">\n  <!-- one -->\n  <item qty=\"2\">pen</item>\n  \
             <note/>\n  <empty></empty>\n  <tags>\n    <tag>a &gt; b</tag>\n  </tags>\n</order>"
        );
        assert_eq!(
            indent_xml("<a t=\"x > y\"><![CDATA[<b>]]></a>").unwrap(),
            "<a t=\"x > y\">\n  <![CDATA[<b>]]>\n</a>"
        );
    }

    #[test]
    fn what_is_not_one_xml_document_stays_as_it_came() {
        for text in [
            "plain",
            "<a><b></a></b>",
            "<a>",
            "<a></a><b></b>",
            "text <a></a>",
            "<a><!-- open</a>",
            "{\"json\": true}",
        ] {
            assert_eq!(indent_xml(text), None, "{text}");
        }
    }
}
