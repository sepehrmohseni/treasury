//! Narrowing what a table's data page reads: the condition typed in its filter box becomes the
//! WHERE clause of the page's SELECT, and the columns clicked in the grid its ORDER BY.
//!
//! The condition is parsed on its own as one expression, so it cannot end the statement or add
//! clauses of its own. The clauses are then added to the text, and the result is parsed again:
//! it is used only if its AST is the page's SELECT with exactly that WHERE and ORDER BY. The
//! condition is kept as typed, so a server error points at the text the user wrote.
//!
//! The result of a query typed in the editor is narrowed the same way, around the query: see
//! [`refine`].

use crate::dialect::parser_dialect;
use crate::render;
use sqlparser::ast::{
    Expr, OrderByKind, OrderBySort, Query, SetExpr, Statement, TableFactor, visit_statements,
};
use sqlparser::parser::Parser;
use sqlparser::tokenizer::Token;
use std::ops::ControlFlow;
use treasury_core::driver::SqlDialect;

pub use treasury_core::analyze::Sort;

/// The order after a click on `column`'s header. A click sorts by that column alone, smallest
/// first, then largest first, then not at all. With `add` (a shift-click) the other columns
/// stay, and the column is added after them or turned around where it is.
pub fn cycled(order: &[Sort], column: &str, add: bool) -> Vec<Sort> {
    let now = order
        .iter()
        .find(|s| s.column == column)
        .map(|s| s.descending);
    let mut out: Vec<Sort> = if add {
        order.to_vec()
    } else {
        order
            .iter()
            .filter(|s| s.column == column)
            .cloned()
            .collect()
    };
    match now {
        None => out.push(Sort {
            column: column.to_owned(),
            descending: false,
        }),
        Some(false) => {
            for s in out.iter_mut().filter(|s| s.column == column) {
                s.descending = true;
            }
        }
        Some(true) => out.retain(|s| s.column != column),
    }
    out
}

/// `base`, a plain `SELECT ... FROM table`, reading only the rows that match `filter` (a
/// condition such as `id > 10`; empty for every row), in `order`.
pub fn narrow(
    dialect: SqlDialect,
    base: &str,
    filter: &str,
    order: &[Sort],
) -> Result<String, String> {
    let parser = parser_dialect(dialect);
    let unreadable = || "Treasury could not add the filter or the sort to this table's query.";
    let parsed = Parser::parse_sql(&*parser, base).map_err(|_| unreadable())?;
    let [Statement::Query(original)] = parsed.as_slice() else {
        return Err(unreadable().into());
    };
    match original.body.as_ref() {
        SetExpr::Select(s) if s.selection.is_none() && original.order_by.is_none() => {}
        _ => return Err(unreadable().into()),
    }
    let filter = without_where(filter.trim());
    let condition = if filter.is_empty() {
        None
    } else {
        Some(condition(dialect, filter)?)
    };
    let mut text = base.trim_end().to_owned();
    if condition.is_some() {
        // On a line of its own, so a comment at the end of the condition ends there.
        text.push_str("\nWHERE ");
        text.push_str(filter);
    }
    if !order.is_empty() {
        text.push_str("\nORDER BY ");
        text.push_str(&order_list(dialect, order));
    }
    let again = Parser::parse_sql(&*parser, &text).map_err(|_| unreadable())?;
    let [Statement::Query(narrowed)] = again.as_slice() else {
        return Err(unreadable().into());
    };
    let mut rest = narrowed.as_ref().clone();
    let SetExpr::Select(select) = rest.body.as_mut() else {
        return Err(unreadable().into());
    };
    if select.selection.take() != condition || !ordered_by(rest.order_by.take(), order) {
        return Err(unreadable().into());
    }
    if rest != **original {
        return Err(unreadable().into());
    }
    Ok(text)
}

/// The name the outer SELECT of [`refine`] gives the query it reads from.
const RESULT: &str = "result";

/// `statement`, a query typed in the editor, reading only the rows of its result that match
/// `filter`, in `order`. The query becomes a derived table of an outer SELECT, so it runs as
/// typed; with neither a filter nor an order it comes back as it is. The outer SELECT is parsed
/// again and used only if it holds exactly that query, condition and order.
pub fn refine(
    dialect: SqlDialect,
    statement: &str,
    filter: &str,
    order: &[Sort],
) -> Result<String, String> {
    let parser = parser_dialect(dialect);
    let unreadable = || "Treasury could not add the filter or the sort to this statement.";
    let text = statement.trim().trim_end_matches(';').trim_end();
    let parsed = Parser::parse_sql(&*parser, text).map_err(|_| unreadable())?;
    let [Statement::Query(query)] = parsed.as_slice() else {
        return Err("Only the rows of a query can be filtered or sorted.".into());
    };
    if !plain_read(query) {
        return Err(
            "Only the rows of a query that only reads, without INTO, FOR UPDATE or FOR XML, \
             can be filtered or sorted."
                .into(),
        );
    }
    let filter = without_where(filter.trim());
    let condition = if filter.is_empty() {
        None
    } else {
        Some(condition(dialect, filter)?)
    };
    if condition.is_none() && order.is_empty() {
        return Ok(text.to_owned());
    }
    let mut inner = text.to_owned();
    if dialect == SqlDialect::MsSql && query.order_by.is_some() && !limited(query) {
        // T-SQL accepts the ORDER BY of a derived table only with TOP or OFFSET.
        inner.push_str("\nOFFSET 0 ROWS");
    }
    let inner_parsed = Parser::parse_sql(&*parser, &inner).map_err(|_| unreadable())?;
    let [Statement::Query(inner_query)] = inner_parsed.as_slice() else {
        return Err(unreadable().into());
    };
    // On lines of their own, so a comment at the end of the query or the condition ends there.
    let from = format!(
        "SELECT * FROM (\n{{}}\n) AS {}",
        render::ident(dialect, RESULT)
    );
    let mut out = from.replace("{}", &inner);
    if condition.is_some() {
        out.push_str("\nWHERE ");
        out.push_str(filter);
    }
    if !order.is_empty() {
        out.push_str("\nORDER BY ");
        out.push_str(&order_list(dialect, order));
    }
    let again = Parser::parse_sql(&*parser, &out).map_err(|_| unreadable())?;
    let [Statement::Query(got)] = again.as_slice() else {
        return Err(unreadable().into());
    };
    let mut got = got.as_ref().clone();
    let SetExpr::Select(select) = got.body.as_mut() else {
        return Err(unreadable().into());
    };
    if select.selection.take() != condition || !ordered_by(got.order_by.take(), order) {
        return Err(unreadable().into());
    }
    // What is left must be the outer SELECT around the query, and nothing else.
    let shape =
        Parser::parse_sql(&*parser, &from.replace("{}", "SELECT 1")).map_err(|_| unreadable())?;
    let [Statement::Query(shape)] = shape.as_slice() else {
        return Err(unreadable().into());
    };
    let mut expected = shape.as_ref().clone();
    if let SetExpr::Select(select) = expected.body.as_mut()
        && let Some(TableFactor::Derived { subquery, .. }) =
            select.from.first_mut().map(|f| &mut f.relation)
    {
        *subquery = inner_query.clone();
    }
    if got != expected {
        return Err(unreadable().into());
    }
    Ok(out)
}

/// Whether `query` only reads and can be read from as a derived table.
fn plain_read(query: &Query) -> bool {
    let mut writes = false;
    let _ = visit_statements(query, |s| {
        if !matches!(s, Statement::Query(_)) {
            writes = true;
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    let into = matches!(query.body.as_ref(), SetExpr::Select(s) if s.into.is_some());
    !writes && !into && query.locks.is_empty() && query.for_clause.is_none()
}

/// Whether `query` reads only some of its rows, with LIMIT, FETCH, TOP or OFFSET.
fn limited(query: &Query) -> bool {
    query.limit_clause.is_some()
        || query.fetch.is_some()
        || matches!(query.body.as_ref(), SetExpr::Select(s) if s.top.is_some())
}

/// `order` as the list of an ORDER BY clause.
fn order_list(dialect: SqlDialect, order: &[Sort]) -> String {
    order
        .iter()
        .map(|s| {
            let name = render::ident(dialect, &s.column);
            if s.descending {
                format!("{name} DESC")
            } else {
                name
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `filter` without a `WHERE` typed before it.
fn without_where(filter: &str) -> &str {
    match filter.get(..5) {
        Some(w)
            if w.eq_ignore_ascii_case("where")
                && filter[5..].starts_with(|c: char| c.is_whitespace()) =>
        {
            filter[5..].trim_start()
        }
        _ => filter,
    }
}

/// `filter` read as one condition that only reads.
fn condition(dialect: SqlDialect, filter: &str) -> Result<Expr, String> {
    let parser = parser_dialect(dialect);
    let mut p = Parser::new(&*parser)
        .try_with_sql(filter)
        .map_err(|e| format!("The filter cannot be read: {}.", plain(&e.to_string())))?;
    let expr = p
        .parse_expr()
        .map_err(|e| format!("The filter cannot be read: {}.", plain(&e.to_string())))?;
    if p.peek_token().token != Token::EOF {
        return Err(
            "The filter must be one condition, such as id > 10, with nothing after it.".into(),
        );
    }
    let mut writes = false;
    let _ = visit_statements(&expr, |s| {
        if !matches!(s, Statement::Query(_)) {
            writes = true;
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    if writes {
        return Err("The filter may only read: it changes data.".into());
    }
    Ok(expr)
}

/// A parser error without the parser's own prefix.
fn plain(error: &str) -> String {
    error
        .strip_prefix("sql parser error: ")
        .unwrap_or(error)
        .trim_end_matches('.')
        .to_owned()
}

/// Whether `got` sorts by exactly the columns of `order`, each its way.
fn ordered_by(got: Option<sqlparser::ast::OrderBy>, order: &[Sort]) -> bool {
    let Some(got) = got else {
        return order.is_empty();
    };
    if got.interpolate.is_some() {
        return false;
    }
    let OrderByKind::Expressions(exprs) = got.kind else {
        return false;
    };
    exprs.len() == order.len()
        && exprs.iter().zip(order).all(|(e, s)| {
            matches!(&e.expr, Expr::Identifier(i) if i.value == s.column && i.quote_style.is_some())
                && e.options.sort == s.descending.then_some(OrderBySort::Desc)
                && e.options.nulls_first.is_none()
                && e.with_fill.is_none()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use treasury_core::driver::SqlDialect as D;

    fn asc(c: &str) -> Sort {
        Sort {
            column: c.into(),
            descending: false,
        }
    }

    fn desc(c: &str) -> Sort {
        Sort {
            column: c.into(),
            descending: true,
        }
    }

    #[test]
    fn a_filter_and_a_sort_become_where_and_order_by() {
        assert_eq!(
            narrow(
                D::Postgres,
                "SELECT * FROM \"shop\".\"orders\"",
                "total > 100 and status = 'paid'",
                &[desc("placed_at"), asc("id")]
            )
            .unwrap(),
            "SELECT * FROM \"shop\".\"orders\"\nWHERE total > 100 and status = 'paid'\n\
             ORDER BY \"placed_at\" DESC, \"id\""
        );
        assert_eq!(
            narrow(D::MySql, "SELECT * FROM `db`.`t`", "", &[asc("Name")]).unwrap(),
            "SELECT * FROM `db`.`t`\nORDER BY `Name`"
        );
        assert_eq!(
            narrow(
                D::MsSql,
                "SELECT * FROM [dbo].[t]",
                "WHERE a in (1, 2)",
                &[]
            )
            .unwrap(),
            "SELECT * FROM [dbo].[t]\nWHERE a in (1, 2)"
        );
        assert_eq!(
            narrow(D::Postgres, "SELECT * FROM t", "  ", &[]).unwrap(),
            "SELECT * FROM t"
        );
    }

    #[test]
    fn odd_column_names_are_quoted() {
        assert_eq!(
            narrow(D::Postgres, "SELECT * FROM t", "", &[asc("we\"ird name")]).unwrap(),
            "SELECT * FROM t\nORDER BY \"we\"\"ird name\""
        );
        assert_eq!(
            narrow(D::MsSql, "SELECT * FROM t", "", &[desc("a]b")]).unwrap(),
            "SELECT * FROM t\nORDER BY [a]]b] DESC"
        );
    }

    #[test]
    fn a_comment_ends_with_the_condition() {
        assert_eq!(
            narrow(
                D::Postgres,
                "SELECT * FROM t",
                "a = 1 -- the first",
                &[asc("b")]
            )
            .unwrap(),
            "SELECT * FROM t\nWHERE a = 1 -- the first\nORDER BY \"b\""
        );
    }

    #[test]
    fn a_filter_is_one_condition_and_nothing_else() {
        for (d, f) in [
            (D::Postgres, "1 = 1; drop table t"),
            (D::Postgres, "a = 1 order by b"),
            (D::Postgres, "a = 1 limit 5"),
            (D::Postgres, "a = 1) union (select * from other"),
            (D::MySql, "1 = 1; delete from t"),
            (D::MsSql, "1 = 1 drop table t"),
            (D::Postgres, "a ="),
            (D::Postgres, "'unclosed"),
            (D::Postgres, "a = 1 /* unclosed"),
        ] {
            assert!(narrow(d, "SELECT * FROM t", f, &[]).is_err(), "{d:?} {f}");
        }
    }

    #[test]
    fn subqueries_may_read_but_not_write() {
        assert!(
            narrow(
                D::Postgres,
                "SELECT * FROM t",
                "id in (select order_id from items where qty > 2)",
                &[]
            )
            .is_ok()
        );
        assert!(
            narrow(
                D::Postgres,
                "SELECT * FROM t",
                "id in (with d as (delete from items returning order_id) select order_id from d)",
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn only_a_plain_select_is_narrowed() {
        for base in [
            "SELECT * FROM t WHERE a = 1",
            "SELECT * FROM t ORDER BY a",
            "SELECT 1 UNION SELECT 2",
            "DELETE FROM t",
            "not sql",
        ] {
            assert!(narrow(D::Postgres, base, "a = 2", &[]).is_err(), "{base}");
        }
    }

    #[test]
    fn the_row_limit_still_applies_after_narrowing() {
        let rules = crate::dialect::rules(D::Postgres);
        let text = narrow(D::Postgres, "SELECT * FROM t", "a > 1", &[desc("a")]).unwrap();
        assert!(matches!(
            crate::limit::plan(&rules, &text, 1000),
            treasury_core::analyze::LimitPlan::Rewritten { text, .. }
                if text.ends_with("ORDER BY \"a\" DESC LIMIT 1000")
        ));
        let rules = crate::dialect::rules(D::MsSql);
        let text = narrow(D::MsSql, "SELECT * FROM [t]", "a > 1", &[asc("a")]).unwrap();
        assert!(matches!(
            crate::limit::plan(&rules, &text, 1000),
            treasury_core::analyze::LimitPlan::Rewritten { text, .. }
                if text.starts_with("SELECT TOP 1000 * FROM [t]")
        ));
    }

    #[test]
    fn a_query_is_read_from_with_the_filter_and_the_order() {
        assert_eq!(
            refine(
                D::Postgres,
                "SELECT id, total FROM orders WHERE paid;",
                "total > 100",
                &[desc("total")]
            )
            .unwrap(),
            "SELECT * FROM (\nSELECT id, total FROM orders WHERE paid\n) AS \"result\"\n\
             WHERE total > 100\nORDER BY \"total\" DESC"
        );
        assert_eq!(
            refine(D::MySql, "select a from t -- why", "", &[asc("a")]).unwrap(),
            "SELECT * FROM (\nselect a from t -- why\n) AS `result`\nORDER BY `a`"
        );
        assert_eq!(
            refine(
                D::Postgres,
                "WITH x AS (SELECT 1 AS n) SELECT n FROM x UNION ALL SELECT 2",
                "",
                &[asc("n")]
            )
            .unwrap(),
            "SELECT * FROM (\nWITH x AS (SELECT 1 AS n) SELECT n FROM x UNION ALL SELECT 2\n) \
             AS \"result\"\nORDER BY \"n\""
        );
        // Neither: the query as typed.
        assert_eq!(
            refine(D::Postgres, " SELECT 1; ", "", &[]).unwrap(),
            "SELECT 1"
        );
    }

    #[test]
    fn t_sql_keeps_the_order_of_a_query_it_reads_from() {
        assert_eq!(
            refine(D::MsSql, "SELECT a FROM t ORDER BY a", "a > 1", &[]).unwrap(),
            "SELECT * FROM (\nSELECT a FROM t ORDER BY a\nOFFSET 0 ROWS\n) AS [result]\nWHERE a > 1"
        );
        assert_eq!(
            refine(
                D::MsSql,
                "SELECT TOP 5 a FROM t ORDER BY a",
                "",
                &[desc("a")]
            )
            .unwrap(),
            "SELECT * FROM (\nSELECT TOP 5 a FROM t ORDER BY a\n) AS [result]\nORDER BY [a] DESC"
        );
    }

    #[test]
    fn only_a_query_that_only_reads_is_refined() {
        for statement in [
            "DELETE FROM t",
            "UPDATE t SET a = 1",
            "SELECT 1; SELECT 2",
            "SELECT * INTO copy FROM t",
            "SELECT * FROM t FOR UPDATE",
            "WITH d AS (DELETE FROM t RETURNING id) SELECT id FROM d",
            "not sql",
        ] {
            assert!(
                refine(D::Postgres, statement, "a = 1", &[]).is_err(),
                "{statement}"
            );
        }
        assert!(refine(D::MsSql, "SELECT a FROM t FOR XML AUTO", "", &[asc("a")]).is_err());
    }

    #[test]
    fn a_refined_filter_is_one_condition_and_nothing_else() {
        for f in [
            "1 = 1; drop table t",
            "a = 1) AS x; drop table t; select * from (select 1",
            "a = 1 order by b",
            "a = 1 /* unclosed",
        ] {
            assert!(
                refine(D::Postgres, "SELECT a FROM t", f, &[]).is_err(),
                "{f}"
            );
        }
    }

    #[test]
    fn the_row_limit_applies_to_a_refined_query() {
        let rules = crate::dialect::rules(D::Postgres);
        let text = refine(D::Postgres, "SELECT a FROM t", "", &[desc("a")]).unwrap();
        assert!(matches!(
            crate::limit::plan(&rules, &text, 1000),
            treasury_core::analyze::LimitPlan::Rewritten { text, .. }
                if text.ends_with("ORDER BY \"a\" DESC LIMIT 1000")
        ));
    }

    #[test]
    fn a_click_sorts_up_then_down_then_not_at_all() {
        let one = cycled(&[], "a", false);
        assert_eq!(one, vec![asc("a")]);
        let two = cycled(&one, "a", false);
        assert_eq!(two, vec![desc("a")]);
        assert_eq!(cycled(&two, "a", false), vec![]);
        // Another column replaces it, unless shift is held.
        assert_eq!(cycled(&two, "b", false), vec![asc("b")]);
        assert_eq!(cycled(&two, "b", true), vec![desc("a"), asc("b")]);
        assert_eq!(
            cycled(&[desc("a"), asc("b")], "b", true),
            vec![desc("a"), desc("b")]
        );
        assert_eq!(cycled(&[desc("a"), desc("b")], "a", true), vec![desc("b")]);
    }
}
