//! Statements written from a table's columns, to start from in the editor: a SELECT of every
//! column, and an INSERT, UPDATE and DELETE with a `?` where each value goes. No server takes a
//! bare `?` in a statement sent as text, so a template cannot change anything until its values
//! are filled in.

use crate::render;
use treasury_core::driver::SqlDialect;

/// The statements a table's menu can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    /// Reads every column.
    Select,
    /// Adds a row.
    Insert,
    /// Changes the row with a given key.
    Update,
    /// Deletes the row with a given key.
    Delete,
}

impl Template {
    /// Every template, in menu order.
    pub const ALL: [Template; 4] = [
        Template::Select,
        Template::Insert,
        Template::Update,
        Template::Delete,
    ];

    /// Its keyword, as the menu shows it.
    pub fn label(self) -> &'static str {
        match self {
            Template::Select => "SELECT",
            Template::Insert => "INSERT",
            Template::Update => "UPDATE",
            Template::Delete => "DELETE",
        }
    }
}

/// `kind` for `table`, a name already quoted and qualified, with `columns` in table order.
/// `key` names the columns that identify a row; UPDATE and DELETE match on them, or on every
/// column when the table has no key. `None` for a template that needs columns when there are
/// none.
pub fn template(
    dialect: SqlDialect,
    table: &str,
    columns: &[String],
    key: &[String],
    kind: Template,
) -> Option<String> {
    let q = |c: &String| render::ident(dialect, c);
    let list = |cols: &[&String], f: &dyn Fn(&String) -> String, sep: &str| {
        cols.iter().map(|c| f(c)).collect::<Vec<_>>().join(sep)
    };
    let all: Vec<&String> = columns.iter().collect();
    let keyed: Vec<&String> = columns.iter().filter(|c| key.contains(c)).collect();
    let matching = if keyed.is_empty() { &all } else { &keyed };
    let set: Vec<&String> = columns.iter().filter(|c| !key.contains(c)).collect();
    // A table whose every column is in its key changes a key column.
    let set = if set.is_empty() { &all } else { &set };
    let condition = list(matching, &|c| format!("{} = ?", q(c)), "\n    AND ");
    if columns.is_empty() && kind != Template::Select {
        return None;
    }
    Some(match kind {
        Template::Select if columns.is_empty() => format!("SELECT *\nFROM {table};"),
        Template::Select => format!(
            "SELECT\n    {}\nFROM {table};",
            list(&all, &|c| q(c), ",\n    ")
        ),
        Template::Insert => format!(
            "INSERT INTO {table}\n    ({})\nVALUES\n    ({});",
            list(&all, &|c| q(c), ", "),
            list(&all, &|_| "?".to_owned(), ", ")
        ),
        Template::Update => format!(
            "UPDATE {table}\nSET\n    {}\nWHERE {condition};",
            list(set, &|c| format!("{} = ?", q(c)), ",\n    ")
        ),
        Template::Delete => format!("DELETE FROM {table}\nWHERE {condition};"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use treasury_core::driver::SqlDialect as D;

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn templates_name_every_column() {
        let c = cols(&["id", "customer", "total"]);
        let k = cols(&["id"]);
        let t = "\"shop\".\"orders\"";
        assert_eq!(
            template(D::Postgres, t, &c, &k, Template::Select).unwrap(),
            "SELECT\n    \"id\",\n    \"customer\",\n    \"total\"\nFROM \"shop\".\"orders\";"
        );
        assert_eq!(
            template(D::Postgres, t, &c, &k, Template::Insert).unwrap(),
            "INSERT INTO \"shop\".\"orders\"\n    (\"id\", \"customer\", \"total\")\nVALUES\n    (?, ?, ?);"
        );
        assert_eq!(
            template(D::Postgres, t, &c, &k, Template::Update).unwrap(),
            "UPDATE \"shop\".\"orders\"\nSET\n    \"customer\" = ?,\n    \"total\" = ?\nWHERE \"id\" = ?;"
        );
        assert_eq!(
            template(D::Postgres, t, &c, &k, Template::Delete).unwrap(),
            "DELETE FROM \"shop\".\"orders\"\nWHERE \"id\" = ?;"
        );
    }

    #[test]
    fn without_a_key_every_column_identifies_the_row() {
        let c = cols(&["a", "b"]);
        assert_eq!(
            template(D::MySql, "`t`", &c, &[], Template::Delete).unwrap(),
            "DELETE FROM `t`\nWHERE `a` = ?\n    AND `b` = ?;"
        );
        // Every column in the key: the update still sets them.
        assert_eq!(
            template(D::MsSql, "[t]", &c, &c, Template::Update).unwrap(),
            "UPDATE [t]\nSET\n    [a] = ?,\n    [b] = ?\nWHERE [a] = ?\n    AND [b] = ?;"
        );
    }

    #[test]
    fn odd_names_are_quoted() {
        let c = cols(&["we\"ird", "x]y"]);
        assert!(
            template(D::Postgres, "t", &c, &[], Template::Select)
                .unwrap()
                .contains("\"we\"\"ird\"")
        );
        assert!(
            template(D::MsSql, "t", &c, &[], Template::Insert)
                .unwrap()
                .contains("[x]]y]")
        );
    }

    #[test]
    fn no_columns_reads_everything_and_writes_nothing() {
        assert_eq!(
            template(D::Postgres, "t", &[], &[], Template::Select).unwrap(),
            "SELECT *\nFROM t;"
        );
        for kind in [Template::Insert, Template::Update, Template::Delete] {
            assert!(template(D::Postgres, "t", &[], &[], kind).is_none());
        }
    }

    #[test]
    fn the_guardrails_never_take_a_write_template_for_a_read() {
        use treasury_core::analyze::{Analyzer, StatementClass};
        let c = cols(&["id", "name"]);
        let k = cols(&["id"]);
        for d in [D::Postgres, D::MySql, D::MariaDb, D::MsSql] {
            let analyzer = crate::SqlAnalyzer::new(d);
            let table = render::ident(d, "t");
            for kind in Template::ALL {
                let text = template(d, &table, &c, &k, kind).unwrap();
                let got = analyzer.classify(&text);
                assert_eq!(got.len(), 1, "{text}");
                if kind == Template::Select {
                    assert_eq!(got[0].class, StatementClass::Read, "{d:?} {text}");
                } else {
                    // A write, or a statement the parser cannot read for its `?` marks, which
                    // the guardrails handle as a possible write.
                    assert!(
                        matches!(
                            got[0].class,
                            StatementClass::Write | StatementClass::Unknown
                        ),
                        "{d:?} {text}: {:?}",
                        got[0].class
                    );
                }
            }
        }
    }
}
