//! The rows a chart of a result draws: each row's label and, for each column picked, its value
//! as a number. Only the first rows are read, as many as the kind of chart can show legibly.

use crate::Runtime;
use crate::stats::plot_value;
use treasury_core::format::{FormatOptions, display};
use treasury_core::value::Value;
use treasury_core::{Error, Result};
use treasury_ipc::{CHART_SERIES, ChartData, ChartRequest, ChartSeries};

/// The most characters of a row's label a chart keeps.
const LABEL_CHARS: usize = 80;

fn text(v: &Value) -> String {
    let cell = display(
        v,
        &FormatOptions {
            max_chars: LABEL_CHARS,
            max_bytes: LABEL_CHARS * 4,
        },
    );
    if cell.null {
        "NULL".to_owned()
    } else {
        cell.text
    }
}

impl Runtime {
    /// The first rows of result set `set`, read for a chart as `request` asks.
    pub async fn chart_data(
        &self,
        rid: u64,
        set: usize,
        request: &ChartRequest,
    ) -> Result<ChartData> {
        if request.values.is_empty() {
            return Err(Error::unsupported("Pick a column of numbers to chart."));
        }
        if request.values.len() > CHART_SERIES {
            return Err(Error::unsupported(format!(
                "A chart shows up to {CHART_SERIES} columns of numbers."
            )));
        }
        let r = self.running(rid)?;
        let columns = r
            .execution
            .status()
            .sets
            .get(set)
            .map(|s| s.columns.clone())
            .ok_or_else(|| Error::internal("that result set does not exist"))?;
        let column = |i: usize| {
            columns
                .get(i)
                .ok_or_else(|| Error::internal("that column does not exist"))
        };
        let label_name = request
            .label
            .map(|i| column(i).map(|c| c.name.clone()))
            .transpose()?;
        let mut series = request
            .values
            .iter()
            .map(|&i| {
                Ok(ChartSeries {
                    name: column(i)?.name.clone(),
                    values: Vec::new(),
                    texts: Vec::new(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let limit = request.kind.rows();
        // One row more than drawn says whether there are more.
        let window = r.execution.window(set, 0, limit + 1).await?;
        let cut = window.rows.len() > limit;
        let mut labels = Vec::new();
        let mut skipped = 0u64;
        for (n, row) in window.rows.iter().take(limit).enumerate() {
            labels.push(match request.label {
                Some(i) => row.get(i).map_or_else(String::new, text),
                None => (n + 1).to_string(),
            });
            for (s, &i) in series.iter_mut().zip(&request.values) {
                let v = row.get(i).unwrap_or(&Value::Null);
                let number = plot_value(v);
                if number.is_none() && !matches!(v, Value::Null) {
                    skipped += 1;
                }
                s.values.push(number);
                s.texts.push(text(v));
            }
        }
        Ok(ChartData {
            label_name,
            labels,
            series,
            cut,
            skipped,
        })
    }
}
