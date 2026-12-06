//! Figures for the cells selected in a grid: how many there are, how many hold a value, how
//! many differ, and for the numbers among them the sum, the average, the smallest and the
//! largest.
//!
//! Integers and decimals are added exactly, as the server sent them, so a sum of money is never
//! off by a rounding. Only when a floating-point number is among them, or a sum outgrows 38
//! digits, are the figures worked out in floating point, and they say so.

use crate::Runtime;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;
use treasury_core::value::Value;
use treasury_core::{Error, Result};
use treasury_ipc::SelectionStats;

/// The most rows one selection's figures read.
pub const STATS_ROWS: u64 = 100_000;
/// Rows read at a time.
const CHUNK: usize = 2_000;
/// Decimal places beyond the values' own that an average keeps, before trailing zeros go.
const AVERAGE_PLACES: u32 = 6;
/// The most decimal places a number may have to be added exactly.
const MAX_SCALE: u32 = 30;

/// A decimal number: `m / 10^scale`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Exact {
    m: i128,
    scale: u32,
}

impl Exact {
    fn int(m: i128) -> Self {
        Self { m, scale: 0 }
    }

    /// A plain decimal string, as servers write them: `-12.3400`, `7`, `.5`.
    fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        let (neg, body) = match t.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, t.strip_prefix('+').unwrap_or(t)),
        };
        let (int, frac) = body.split_once('.').unwrap_or((body, ""));
        if int.is_empty() && frac.is_empty()
            || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let scale = u32::try_from(frac.len()).ok().filter(|s| *s <= MAX_SCALE)?;
        let digits = format!("{int}{frac}");
        let m: i128 = if digits.is_empty() {
            0
        } else {
            digits.parse().ok()?
        };
        Some(Self {
            m: if neg { -m } else { m },
            scale,
        })
    }

    /// `m` at `scale`, which is at least its own.
    fn at(self, scale: u32) -> Option<i128> {
        self.m
            .checked_mul(10i128.checked_pow(scale.checked_sub(self.scale)?)?)
    }

    fn add(self, other: Self) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        Some(Self {
            m: self.at(scale)?.checked_add(other.at(scale)?)?,
            scale,
        })
    }

    fn compare(self, other: Self) -> Option<Ordering> {
        let scale = self.scale.max(other.scale);
        Some(self.at(scale)?.cmp(&other.at(scale)?))
    }

    /// `self / n`, rounded half away from zero, without the zeros it ends in.
    fn divide(self, n: u64) -> Option<Self> {
        let places = (self.scale + AVERAGE_PLACES).min(MAX_SCALE).max(self.scale);
        let up = self.at(places)?;
        let n = i128::from(n);
        if n == 0 {
            return None;
        }
        let (q, r) = (up / n, up % n);
        let q = if r.unsigned_abs() * 2 >= n.unsigned_abs() {
            q + up.signum()
        } else {
            q
        };
        Some(
            Self {
                m: q,
                scale: places,
            }
            .trimmed(),
        )
    }

    fn trimmed(mut self) -> Self {
        while self.scale > 0 && self.m % 10 == 0 {
            self.m /= 10;
            self.scale -= 1;
        }
        self
    }

    fn approx(self) -> f64 {
        self.m as f64 / 10f64.powi(i32::try_from(self.scale).unwrap_or(i32::MAX))
    }

    fn text(self) -> String {
        let digits = self.m.unsigned_abs().to_string();
        let scale = self.scale as usize;
        let padded = if digits.len() <= scale {
            format!("{}{digits}", "0".repeat(scale + 1 - digits.len()))
        } else {
            digits
        };
        let (int, frac) = padded.split_at(padded.len() - scale);
        let sign = if self.m < 0 { "-" } else { "" };
        if frac.is_empty() {
            format!("{sign}{}", grouped(int))
        } else {
            format!("{sign}{}.{frac}", grouped(int))
        }
    }
}

/// Digits with a comma between every three, from the right.
fn grouped(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A float as it reads: at most six decimals, without the zeros it ends in.
fn float_text(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    let text = format!("{f:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let (sign, rest) = match text.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", text),
    };
    let (int, frac) = rest.split_once('.').unwrap_or((rest, ""));
    let int = grouped(int);
    match (sign, frac.is_empty(), int.as_str()) {
        (_, true, "0") => "0".to_owned(),
        (_, true, _) => format!("{sign}{int}"),
        _ => format!("{sign}{int}.{frac}"),
    }
}

/// One number: exact when it can be, and always as a float for comparing with floats.
#[derive(Clone, Copy, Debug)]
struct Number {
    exact: Option<Exact>,
    float: f64,
}

fn number(v: &Value) -> Option<Number> {
    let exact = |e: Exact| {
        Some(Number {
            exact: Some(e),
            float: e.approx(),
        })
    };
    let float = |f: f64| {
        f.is_finite().then_some(Number {
            exact: None,
            float: f,
        })
    };
    match v {
        Value::I64(i) => exact(Exact::int(i128::from(*i))),
        Value::U64(u) => exact(Exact::int(i128::from(*u))),
        Value::I128(i) => exact(Exact::int(*i)),
        Value::U128(u) => match i128::try_from(*u) {
            Ok(i) => exact(Exact::int(i)),
            Err(_) => float(*u as f64),
        },
        Value::F32(f) => float(f64::from(*f)),
        Value::F64(f) => float(*f),
        Value::Decimal(s) => {
            Exact::parse(s).map_or_else(|| s.trim().parse::<f64>().ok().and_then(float), exact)
        }
        Value::Decimal128(d) => Exact::parse(&d.text)
            .map_or_else(|| d.text.trim().parse::<f64>().ok().and_then(float), exact),
        _ => None,
    }
}

/// `v` as a number to plot, when it is one. NaN and infinities have no place on an axis, and
/// JSON cannot carry them either, so they count as values that are not numbers.
pub(crate) fn plot_value(v: &Value) -> Option<f64> {
    number(v).map(|n| n.float).filter(|f| f.is_finite())
}

fn number_text(n: Number) -> String {
    n.exact.map_or_else(|| float_text(n.float), Exact::text)
}

fn less(a: Number, b: Number) -> bool {
    match (a.exact, b.exact) {
        (Some(x), Some(y)) => x.compare(y) == Some(Ordering::Less),
        _ => a.float < b.float,
    }
}

/// Figures for `values`; `cut` when they are only the first of the selection's rows.
pub fn summarize<'a>(values: impl IntoIterator<Item = &'a Value>, cut: bool) -> SelectionStats {
    let mut cells = 0u64;
    let mut present = 0u64;
    let mut seen = HashSet::new();
    let mut numbers = 0u64;
    let mut exact_sum = Some(Exact::int(0));
    let mut float_sum = 0f64;
    let mut floats = false;
    let mut min: Option<Number> = None;
    let mut max: Option<Number> = None;
    for v in values {
        cells += 1;
        if matches!(v, Value::Null) {
            continue;
        }
        present += 1;
        seen.insert(format!("{v:?}"));
        let Some(n) = number(v) else {
            continue;
        };
        numbers += 1;
        float_sum += n.float;
        match n.exact {
            Some(e) => exact_sum = exact_sum.and_then(|s| s.add(e)),
            None => floats = true,
        }
        if min.is_none_or(|m| less(n, m)) {
            min = Some(n);
        }
        if max.is_none_or(|m| less(m, n)) {
            max = Some(n);
        }
    }
    let exact = exact_sum.filter(|_| !floats);
    let (sum, average) = if numbers == 0 {
        (None, None)
    } else {
        match exact {
            Some(s) => (
                Some(s.text()),
                Some(
                    s.divide(numbers)
                        .map_or_else(|| float_text(s.approx() / numbers as f64), Exact::text),
                ),
            ),
            None => (
                Some(float_text(float_sum)),
                Some(float_text(float_sum / numbers as f64)),
            ),
        }
    };
    SelectionStats {
        cells,
        values: present,
        distinct: u64::try_from(seen.len()).unwrap_or(u64::MAX),
        numbers,
        sum,
        average,
        min: min.map(number_text),
        max: max.map(number_text),
        approximate: numbers > 0 && exact.is_none(),
        cut,
    }
}

impl Runtime {
    /// Figures for rows `rows` and columns `columns` (by index) of result set `set`. At most
    /// [`STATS_ROWS`] rows are read.
    pub async fn selection_stats(
        &self,
        rid: u64,
        set: usize,
        rows: Range<u64>,
        columns: &[usize],
    ) -> Result<SelectionStats> {
        let r = self.running(rid)?;
        let width = r
            .execution
            .status()
            .sets
            .get(set)
            .map(|s| s.columns.len())
            .ok_or_else(|| Error::internal("that result set does not exist"))?;
        if columns.iter().any(|&c| c >= width) {
            return Err(Error::internal("that column does not exist"));
        }
        let wanted = rows.end.saturating_sub(rows.start);
        let end = rows.start + wanted.min(STATS_ROWS);
        let mut values = Vec::new();
        let mut at = rows.start;
        while at < end {
            let count = usize::try_from(end - at).unwrap_or(CHUNK).min(CHUNK);
            let window = r.execution.window(set, at, count).await?;
            if window.rows.is_empty() {
                break;
            }
            at += u64::try_from(window.rows.len()).unwrap_or(u64::MAX);
            for row in window.rows {
                let mut row = row;
                for &c in columns {
                    values.push(std::mem::replace(&mut row[c], Value::Null));
                }
            }
        }
        Ok(summarize(&values, wanted > STATS_ROWS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Value {
        Value::Decimal(s.into())
    }

    #[test]
    fn decimals_add_up_exactly() {
        let v = [dec("0.10"), dec("0.20"), dec("1234567.005"), Value::Null];
        let s = summarize(&v, false);
        assert_eq!(s.cells, 4);
        assert_eq!(s.values, 3);
        assert_eq!(s.numbers, 3);
        assert_eq!(s.sum.as_deref(), Some("1,234,567.305"));
        assert_eq!(s.average.as_deref(), Some("411,522.435"));
        assert_eq!(s.min.as_deref(), Some("0.10"));
        assert_eq!(s.max.as_deref(), Some("1,234,567.005"));
        assert!(!s.approximate);
    }

    #[test]
    fn integers_average_to_a_rounded_decimal() {
        let v = [Value::I64(1), Value::I64(2), Value::I64(2)];
        let s = summarize(&v, false);
        assert_eq!(s.sum.as_deref(), Some("5"));
        assert_eq!(s.average.as_deref(), Some("1.666667"));
        assert_eq!(s.distinct, 2);
        let negative = summarize(&[Value::I64(-1), Value::I64(-2)], false);
        assert_eq!(negative.average.as_deref(), Some("-1.5"));
        assert_eq!(negative.min.as_deref(), Some("-2"));
    }

    #[test]
    fn a_float_makes_the_figures_approximate() {
        let v = [Value::F64(0.1), Value::F64(0.2), Value::I64(1)];
        let s = summarize(&v, false);
        assert!(s.approximate);
        assert_eq!(s.sum.as_deref(), Some("1.3"));
        assert_eq!(s.max.as_deref(), Some("1"));
    }

    #[test]
    fn text_counts_but_does_not_add_up() {
        let v = [
            Value::Text("a".into()),
            Value::Text("a".into()),
            Value::Text("b".into()),
            dec("NaN"),
        ];
        let s = summarize(&v, true);
        assert_eq!((s.values, s.distinct, s.numbers), (4, 3, 0));
        assert_eq!(s.sum, None);
        assert_eq!(s.min, None);
        assert!(s.cut);
        assert!(!s.approximate);
    }

    #[test]
    fn only_finite_numbers_are_plotted() {
        for v in [
            Value::F64(f64::NAN),
            Value::F64(f64::INFINITY),
            Value::F32(f32::NEG_INFINITY),
            dec("Infinity"),
            dec("NaN"),
            Value::Text("12".into()),
        ] {
            assert_eq!(plot_value(&v), None, "{v:?}");
        }
        assert_eq!(plot_value(&dec("-2.5")), Some(-2.5));
        assert_eq!(plot_value(&Value::U64(7)), Some(7.0));
    }

    #[test]
    fn huge_sums_fall_back_to_floats() {
        let big = Value::I128(i128::MAX);
        let s = summarize(&[big.clone(), big], false);
        assert!(s.approximate);
        assert!(s.sum.unwrap().starts_with("340,282,366,920,938"));
        let u = summarize(&[Value::U128(u128::MAX)], false);
        assert!(u.approximate);
    }

    #[test]
    fn decimal_strings_are_read_carefully() {
        assert_eq!(
            Exact::parse("-12.3400"),
            Some(Exact {
                m: -123_400,
                scale: 4
            })
        );
        assert_eq!(Exact::parse(".5"), Some(Exact { m: 5, scale: 1 }));
        assert_eq!(Exact::parse("7."), Some(Exact { m: 7, scale: 0 }));
        for bad in ["", "-", ".", "1e5", "NaN", "1.2.3", "Infinity", "--1"] {
            assert_eq!(Exact::parse(bad), None, "{bad}");
        }
        assert_eq!(Exact { m: 5, scale: 3 }.text(), "0.005");
        assert_eq!(
            Exact {
                m: -1_234_500,
                scale: 2
            }
            .text(),
            "-12,345.00"
        );
        assert_eq!(float_text(-0.0000001), "0");
        assert_eq!(float_text(1_234.5), "1,234.5");
    }
}
