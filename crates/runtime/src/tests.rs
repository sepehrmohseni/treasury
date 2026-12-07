#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use async_trait::async_trait;
use treasury_core::analyze::StatementClass;
use treasury_core::config::Engine;
use treasury_core::edit::RowChange;
use treasury_core::tx::TxStatus;
use treasury_ipc::{CellEdit, RowEdits};
use treasury_tests::mock::{MockDriver, PASSWORD};
use treasury_vault::{MemoryStore, Sealer};

struct Deny;

#[async_trait]
impl HostKeyPrompt for Deny {
    async fn confirm_new(&self, _: &str, _: u16, _: &str, _: &str) -> bool {
        false
    }
}

struct Fixture {
    rt: Runtime,
    driver: MockDriver,
    _dir: tempfile::TempDir,
}

fn runtime() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open_in_memory(Sealer::new(zeroize::Zeroizing::new([7u8; 32]))).unwrap());
    let secrets: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
    let driver = MockDriver::default();
    let rt = Runtime::new(
        store,
        secrets,
        vec![Arc::new(driver.clone())],
        KnownHosts::new(dir.path().join("known_hosts")),
        Arc::new(Deny),
        dir.path().to_path_buf(),
    );
    Fixture {
        rt,
        driver,
        _dir: dir,
    }
}

async fn open(rt: &Runtime, env: Environment) -> ConnectionConfig {
    let mut c = ConnectionConfig::new("orders-prod", Engine::Postgres, "mock").unwrap();
    c.environment = env;
    rt.secrets_of(&c.id)
        .set(
            treasury_core::config::SecretSlot::Password,
            &secrecy::SecretString::from(PASSWORD),
        )
        .unwrap();
    rt.connect(&c).await.unwrap();
    c
}

/// Reads the result to its end, as scrolling down would.
async fn finish(rt: &Runtime, rid: u64) -> ExecutionStatus {
    let mut start = 0;
    for _ in 0..1_000 {
        let s = rt.status(rid).unwrap();
        if s.finished {
            return s;
        }
        match rt.window(rid, 0, start, 100).await {
            Ok(w) if !w.rows.is_empty() => start += w.rows.len() as u64,
            // At the end of a set, asking for the next one reads the stream to its end.
            _ => {
                let next = rt.status(rid).unwrap().sets.len();
                let _ = rt.window(rid, next, 0, 1).await;
            }
        }
    }
    panic!("the statement never finished");
}

#[tokio::test]
async fn reads_run_and_are_remembered() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let p = f.rt.prepare(&c.id, "rows 25", None).await.unwrap();
    assert_eq!(p.class, StatementClass::Read);
    assert!(p.refused.is_none() && p.name_required.is_none());
    let rid =
        f.rt.run(&c.id, "rows 25", None, p.token, None, true)
            .await
            .unwrap();
    let w = f.rt.window(rid, 0, 0, 10).await.unwrap();
    assert_eq!(w.rows.len(), 10);
    let status = finish(&f.rt, rid).await;
    assert_eq!(status.sets[0].rows, 25);
    f.rt.close(rid);
    let history = f.rt.store().history(Some(&c.id), None, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text, "rows 25");
    assert_eq!(
        (history[0].status, history[0].rows),
        (RunStatus::Ok, Some(25))
    );
}

/// A script runs one statement after another, each read to its end first.
#[tokio::test]
async fn a_statement_can_be_read_to_its_end() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let p = f.rt.prepare(&c.id, "rows 2500", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "rows 2500", None, p.token, None, false)
            .await
            .unwrap();
    let status = f.rt.finish(rid).await.unwrap();
    assert!(status.finished && status.error.is_none());
    assert_eq!(status.sets[0].rows, 2500);
    let h = &f.rt.store().history(Some(&c.id), None, 1).unwrap()[0];
    assert_eq!((h.status, h.rows), (RunStatus::Ok, Some(2500)));
    // All of it can still be read.
    let w = f.rt.window(rid, 0, 2400, 200).await.unwrap();
    assert_eq!(w.rows.len(), 100);

    // A failure is in the status.
    let p = f.rt.prepare(&c.id, "syntax x", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "syntax x", None, p.token, None, false)
            .await
            .unwrap();
    let status = f.rt.finish(rid).await.unwrap();
    assert!(status.finished && status.error.is_some());
}

/// The grid reads only the rows it shows, so most results are closed before their stream ends.
#[tokio::test]
async fn results_closed_before_the_end_are_remembered() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let p = f.rt.prepare(&c.id, "rows 25", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "rows 25", None, p.token, None, true)
            .await
            .unwrap();
    // In the history from the start, as it runs.
    let running = f.rt.store().history(Some(&c.id), None, 10).unwrap();
    assert_eq!(running[0].status, RunStatus::Unfinished);
    f.rt.window(rid, 0, 0, 10).await.unwrap();
    // The time it took is how long the rows took to come, not how long the result stayed open.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    f.rt.close(rid);
    let done = f.rt.store().history(Some(&c.id), None, 10).unwrap();
    assert!(done[0].duration_ms < 250, "{} ms", done[0].duration_ms);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].status, RunStatus::Ok);
    assert!(done[0].rows.is_some_and(|n| n >= 10), "{:?}", done[0].rows);

    // Cancelled by the user, then closed.
    let p = f.rt.prepare(&c.id, "rows 25", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "rows 25", None, p.token, None, true)
            .await
            .unwrap();
    f.rt.cancel(rid).await.unwrap();
    f.rt.close(rid);
    assert_eq!(
        f.rt.store().history(Some(&c.id), None, 10).unwrap()[0].status,
        RunStatus::Cancelled
    );

    // Refused by the server.
    let p = f.rt.prepare(&c.id, "syntax x", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "syntax x", None, p.token, None, true)
            .await
            .unwrap();
    assert!(f.rt.window(rid, 0, 0, 10).await.is_err());
    assert_eq!(
        f.rt.store().history(Some(&c.id), None, 10).unwrap()[0].status,
        RunStatus::Failed
    );

    // Still open when Treasury quits.
    let p = f.rt.prepare(&c.id, "rows 3", None).await.unwrap();
    f.rt.run(&c.id, "rows 3", None, p.token, None, true)
        .await
        .unwrap();
    f.rt.close_all();
    let last = &f.rt.store().history(Some(&c.id), None, 10).unwrap()[0];
    assert_eq!((last.text.as_str(), last.status), ("rows 3", RunStatus::Ok));
}

#[tokio::test]
async fn production_is_read_only_until_unlocked() {
    let f = runtime();
    let c = open(&f.rt, Environment::Production).await;
    let p = f.rt.prepare(&c.id, "write 1", None).await.unwrap();
    assert!(p.refused.is_some(), "{p:?}");
    // The review is repeated when running: a refused statement cannot be forced.
    assert_eq!(
        f.rt.run(&c.id, "write 1", None, p.token, None, true)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Guard
    );
    f.rt.unlock_writes(&c.id).await.unwrap();
    let p = f.rt.prepare(&c.id, "write 1", None).await.unwrap();
    assert!(p.refused.is_none(), "{p:?}");
    let rid =
        f.rt.run(&c.id, "write 1", None, p.token, None, true)
            .await
            .unwrap();
    let status = finish(&f.rt, rid).await;
    assert!(status.error.is_none(), "{:?}", status.error);
    f.rt.lock_writes(&c.id).await.unwrap();
    assert!(f.rt.live(&c.id).await.unwrap().read_only());
}

#[tokio::test]
async fn what_throws_data_away_runs_only_after_a_yes() {
    let f = runtime();
    let c = open(&f.rt, Environment::Local).await;
    let p = f.rt.prepare(&c.id, "drop numbers", None).await.unwrap();
    assert_eq!(
        p.confirm.as_deref(),
        Some("It drops what it names, and everything in it.")
    );
    assert!(p.refused.is_none() && p.name_required.is_none(), "{p:?}");
    // The review is repeated when running: without the yes, nothing runs.
    assert_eq!(
        f.rt.run(&c.id, "drop numbers", None, p.token, None, false)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Guard
    );
    let p = f.rt.prepare(&c.id, "drop numbers", None).await.unwrap();
    f.rt.acknowledge(p.token).unwrap();
    let rid =
        f.rt.run(&c.id, "drop numbers", None, p.token, None, false)
            .await
            .unwrap();
    assert!(finish(&f.rt, rid).await.error.is_none());
    // The yes was for that review only, which running used up.
    assert_eq!(
        f.rt.acknowledge(p.token).unwrap_err().kind,
        ErrorKind::Guard
    );
    // Everyday statements ask nothing.
    let p = f.rt.prepare(&c.id, "ddl create", None).await.unwrap();
    assert!(p.confirm.is_none(), "{p:?}");
}

#[tokio::test]
async fn reviews_are_single_use_and_tied_to_the_statement() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let p = f.rt.prepare(&c.id, "rows 1", None).await.unwrap();
    assert_eq!(
        f.rt.run(&c.id, "rows 2", None, p.token, None, true)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Guard,
        "a different statement must not run under another's review"
    );
    let p = f.rt.prepare(&c.id, "rows 1", None).await.unwrap();
    f.rt.run(&c.id, "rows 1", None, p.token, None, true)
        .await
        .unwrap();
    assert_eq!(
        f.rt.run(&c.id, "rows 1", None, p.token, None, true)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Guard,
        "a review is used once"
    );
    assert_eq!(
        f.rt.run(&c.id, "rows 1", None, 999_999, None, true)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Guard
    );
}

#[tokio::test]
async fn the_row_limit_stops_reading() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    f.rt.store().set_setting("row_limit", &50u64).unwrap();
    let p = f.rt.prepare(&c.id, "rows 500", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "rows 500", None, p.token, None, true)
            .await
            .unwrap();
    let status = finish(&f.rt, rid).await;
    assert_eq!(status.sets[0].rows, 50);
    assert!(status.sets[0].limited);
    let p = f.rt.prepare(&c.id, "rows 500", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "rows 500", None, p.token, None, false)
            .await
            .unwrap();
    assert_eq!(finish(&f.rt, rid).await.sets[0].rows, 500);
}

#[tokio::test]
async fn cancel_stops_a_running_statement() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let p = f.rt.prepare(&c.id, "sleep 30", None).await.unwrap();
    let rid =
        f.rt.run(&c.id, "sleep 30", None, p.token, None, true)
            .await
            .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    f.rt.cancel(rid).await.unwrap();
    let status = finish(&f.rt, rid).await;
    assert!(status.error.is_some());
}

#[tokio::test]
async fn only_writes_report_rows_changed() {
    let f = runtime();
    let c = open(&f.rt, Environment::Local).await;
    for (statement, affected) in [("ddl", None), ("write 1", Some(1))] {
        let p = f.rt.prepare(&c.id, statement, None).await.unwrap();
        let rid =
            f.rt.run(&c.id, statement, None, p.token, None, true)
                .await
                .unwrap();
        let status = finish(&f.rt, rid).await;
        assert_eq!(status.sets[0].affected, affected, "{statement}");
    }
}

/// Runs `statement` to its end and returns the result's id.
async fn run_all(f: &Fixture, c: &ConnectionConfig, statement: &str) -> u64 {
    let p = f.rt.prepare(&c.id, statement, None).await.unwrap();
    let rid =
        f.rt.run(&c.id, statement, None, p.token, None, true)
            .await
            .unwrap();
    finish(&f.rt, rid).await;
    rid
}

fn cell(row: u64, value: Option<&str>) -> CellEdit {
    CellEdit {
        row,
        column: 0,
        value: value.map(str::to_owned),
    }
}

#[tokio::test]
async fn edits_reach_rows_by_the_key_the_server_sent() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let rid = run_all(&f, &c, "rows 5").await;
    let info = f.rt.edit_info(rid, 0).await.unwrap();
    assert_eq!(info.table.as_deref(), Some("numbers"));
    assert_eq!(info.columns, vec![true]);

    // Row 1 holds n = 2, row 3 holds n = 4. The second edit of a cell replaces the first, and a
    // row that is deleted needs no update.
    let edits = RowEdits {
        cells: vec![
            cell(1, Some("20")),
            cell(1, Some("22")),
            cell(3, Some("40")),
            cell(4, None),
        ],
        deletes: vec![3, 3],
        inserts: vec![],
        expire: None,
    };
    assert_eq!(f.rt.edit_review(rid, 0, &edits).await.unwrap().len(), 3);
    assert_eq!(f.rt.edit_apply(rid, 0, &edits).await.unwrap(), 3);
    let applied = f.driver.applied();
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0].key_columns, vec!["n".to_owned()]);
    assert_eq!(
        applied[0].changes,
        vec![
            RowChange::Update {
                key: vec![Value::I64(2)],
                set: vec![("n".into(), Value::I64(22))],
            },
            RowChange::Update {
                key: vec![Value::I64(5)],
                set: vec![("n".into(), Value::Null)],
            },
            RowChange::Delete {
                key: vec![Value::I64(4)],
            },
        ]
    );

    let typo = RowEdits {
        cells: vec![cell(0, Some("two"))],
        deletes: Vec::new(),
        inserts: vec![],
        expire: None,
    };
    let err = f.rt.edit_apply(rid, 0, &typo).await.unwrap_err();
    assert!(matches!(err.kind, ErrorKind::Config { .. }), "{err:?}");
    assert!(f.rt.edit_apply(rid, 0, &RowEdits::default()).await.is_err());
    // A table has no expiry to change.
    assert_eq!(info.expiry, None);
    let expire = RowEdits {
        expire: Some(treasury_core::edit::Expiry::After(60)),
        ..RowEdits::default()
    };
    let err = f.rt.edit_apply(rid, 0, &expire).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Guard);
    assert_eq!(f.driver.applied().len(), 1, "nothing more was applied");
}

#[tokio::test]
async fn production_edits_wait_for_unlocked_writes() {
    let f = runtime();
    let c = open(&f.rt, Environment::Production).await;
    let rid = run_all(&f, &c, "rows 3").await;
    let edits = RowEdits {
        cells: vec![cell(0, Some("9"))],
        deletes: Vec::new(),
        inserts: vec![],
        expire: None,
    };
    let err = f.rt.edit_apply(rid, 0, &edits).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Guard);
    assert!(f.driver.applied().is_empty());
    f.rt.unlock_writes(&c.id).await.unwrap();
    assert_eq!(f.rt.edit_apply(rid, 0, &edits).await.unwrap(), 1);
}

#[tokio::test]
async fn results_the_analyzer_cannot_place_say_why() {
    let f = runtime();
    let c = open(&f.rt, Environment::Local).await;
    let rid = run_all(&f, &c, "types").await;
    let info = f.rt.edit_info(rid, 0).await.unwrap();
    assert!(info.table.is_none());
    assert!(info.reason.is_some_and(|r| r.contains("rows N")));
    let err =
        f.rt.edit_apply(
            rid,
            0,
            &RowEdits {
                cells: vec![cell(0, Some("x"))],
                deletes: Vec::new(),
                inserts: vec![],
                expire: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Guard);
}

#[tokio::test]
async fn production_keeps_no_history_unless_asked_to() {
    let f = runtime();
    let prod = open(&f.rt, Environment::Production).await;
    run_all(&f, &prod, "rows 1").await;
    assert!(
        f.rt.store()
            .history(Some(&prod.id), None, 10)
            .unwrap()
            .is_empty()
    );

    let mut kept = ConnectionConfig::new("audited-prod", Engine::Postgres, "mock").unwrap();
    kept.environment = Environment::Production;
    kept.history = Some(true);
    f.rt.secrets_of(&kept.id)
        .set(
            treasury_core::config::SecretSlot::Password,
            &secrecy::SecretString::from(PASSWORD),
        )
        .unwrap();
    f.rt.connect(&kept).await.unwrap();
    run_all(&f, &kept, "rows 1").await;
    assert_eq!(
        f.rt.store()
            .history(Some(&kept.id), None, 10)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn the_catalog_lists_tables_with_their_schema_and_columns() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let catalog = f.rt.catalog(&c.id).await.unwrap();
    assert!(catalog.complete);
    let [t] = catalog.entries.as_slice() else {
        panic!("{catalog:?}");
    };
    assert_eq!(
        (t.name.as_str(), t.schema.as_deref(), t.database.as_deref()),
        ("types", Some("main"), Some("db"))
    );
    let columns = f.rt.columns(&c.id, &t.path).await.unwrap();
    assert_eq!(columns[0].name, "i");
    // Read once, then kept.
    assert!(Arc::ptr_eq(&catalog, &f.rt.catalog(&c.id).await.unwrap()));
    // A statement that changes the schema makes it read again.
    run_all(&f, &c, "ddl").await;
    assert!(!Arc::ptr_eq(&catalog, &f.rt.catalog(&c.id).await.unwrap()));
}

#[tokio::test]
async fn a_range_of_a_result_copies_as_text() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let rid = run_all(&f, &c, "rows 30").await;
    let tsv =
        f.rt.copy(rid, 0, 2..5, &[0], treasury_ipc::CopyFormat::Tsv)
            .await
            .unwrap();
    assert_eq!(
        (tsv.text.as_str(), tsv.rows, tsv.cut),
        ("3\n4\n5\n", 3, false)
    );
    let md =
        f.rt.copy(rid, 0, 0..1, &[0], treasury_ipc::CopyFormat::Markdown)
            .await
            .unwrap();
    assert_eq!(md.text, "| n |\n| --- |\n| 1 |\n");
    // The mock's rows come from its table "numbers".
    let insert =
        f.rt.copy(rid, 0, 0..1, &[0], treasury_ipc::CopyFormat::Insert)
            .await
            .unwrap();
    assert!(
        insert.text.contains("INSERT INTO") && insert.text.contains("numbers"),
        "{}",
        insert.text
    );
}

#[tokio::test]
async fn one_value_is_read_in_full_for_the_viewer() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let rid = run_all(&f, &c, "types").await;
    let text = f.rt.cell_view(rid, 0, 0, 2).await.unwrap();
    assert_eq!(text.text, "héllo");
    assert!(!text.null && !text.json && !text.cut);
    let int = f.rt.cell_view(rid, 0, 0, 1).await.unwrap();
    assert_eq!(int.text, "-42");
    assert!(f.rt.cell_view(rid, 0, 0, 9).await.is_err());
    assert!(f.rt.cell_view(rid, 0, 5, 0).await.is_err());
}

#[tokio::test]
async fn xml_and_binary_values_are_laid_out_for_the_viewer() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let rid = run_all(&f, &c, "inspect").await;
    let xml = f.rt.cell_view(rid, 0, 0, 0).await.unwrap();
    assert_eq!(xml.xml.as_deref(), Some("<a>\n  <b>1</b>\n</a>"));
    assert!(xml.dump.is_none() && xml.image.is_none());
    let png = f.rt.cell_view(rid, 0, 0, 1).await.unwrap();
    assert_eq!(png.bytes, Some(16));
    assert!(
        png.image
            .as_deref()
            .is_some_and(|u| u.starts_with("data:image/png;base64,iVBORw0KGgo")),
        "{:?}",
        png.image
    );
    assert!(
        png.dump
            .as_deref()
            .is_some_and(|d| d.contains("|.PNG........IHDR|"))
    );
    let raw = f.rt.cell_view(rid, 0, 0, 2).await.unwrap();
    assert!(raw.image.is_none() && raw.xml.is_none());
    assert_eq!(
        raw.dump.as_deref(),
        Some("00000000  00 01 02                                          |...|\n")
    );
}

#[tokio::test]
async fn selection_figures_add_up_the_rows_read() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let rid = run_all(&f, &c, "rows 30").await;
    let s = f.rt.selection_stats(rid, 0, 0..30, &[0]).await.unwrap();
    assert_eq!((s.cells, s.numbers), (30, 30));
    assert_eq!(s.sum.as_deref(), Some("465"));
    assert_eq!(s.average.as_deref(), Some("15.5"));
    assert_eq!(
        (s.min.as_deref(), s.max.as_deref()),
        (Some("1"), Some("30"))
    );
    assert!(f.rt.selection_stats(rid, 0, 0..2, &[3]).await.is_err());
}

#[tokio::test]
async fn a_read_exports_every_row_and_nothing_else_is_exported() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let dir = tempfile::tempdir().unwrap();
    let csv = treasury_export::Format::csv();
    // More rows than the row limit: an export reads them all.
    let path = dir.path().join("numbers.csv");
    let report =
        f.rt.export_query(&c.id, "rows 2500", &path, &csv)
            .await
            .unwrap();
    assert_eq!(report.rows, 2_500);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 2_501);
    assert_eq!(text.lines().last(), Some("2500"));
    // A statement that could write is never run for an export.
    let err =
        f.rt.export_query(&c.id, "write 1", &dir.path().join("w.csv"), &csv)
            .await
            .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Guard);
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("numbers.csv")]);
}

#[tokio::test]
async fn a_chart_reads_the_first_rows_as_numbers() {
    use treasury_ipc::{ChartKind, ChartRequest};
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let rid = run_all(&f, &c, "rows 300").await;
    let bars = ChartRequest {
        kind: ChartKind::Bar,
        label: None,
        values: vec![0],
    };
    let d = f.rt.chart_data(rid, 0, &bars).await.unwrap();
    // Bars stop at 200 rows and say there are more; lines take all 300.
    assert_eq!(d.labels.len(), 200);
    assert!(d.cut);
    assert_eq!((d.labels[0].as_str(), d.labels[199].as_str()), ("1", "200"));
    assert_eq!(d.series[0].name, "n");
    assert_eq!(d.series[0].values[199], Some(200.0));
    assert_eq!(d.series[0].texts[199], "200");
    assert_eq!(d.label_name, None);
    let lines = ChartRequest {
        kind: ChartKind::Line,
        label: Some(0),
        values: vec![0],
    };
    let d = f.rt.chart_data(rid, 0, &lines).await.unwrap();
    assert_eq!(d.labels.len(), 300);
    assert!(!d.cut);
    assert_eq!(d.label_name.as_deref(), Some("n"));
    // Values that are not numbers are left out and counted; the labels are the values' text.
    let rid = run_all(&f, &c, "types").await;
    let mixed = ChartRequest {
        kind: ChartKind::Bar,
        label: Some(2),
        values: vec![1, 2, 0],
    };
    let d = f.rt.chart_data(rid, 0, &mixed).await.unwrap();
    assert_eq!(d.labels, vec!["héllo".to_owned()]);
    assert_eq!(d.series[0].values, vec![Some(-42.0)]);
    assert_eq!(d.series[1].values, vec![None]);
    assert_eq!(d.skipped, 2);
    // Nothing to plot, too many columns, or a column that is not there: refused.
    for values in [vec![], vec![1, 1, 1, 1], vec![9]] {
        let request = ChartRequest {
            kind: ChartKind::Bar,
            label: None,
            values,
        };
        assert!(f.rt.chart_data(rid, 0, &request).await.is_err());
    }
}

#[tokio::test]
async fn plans_are_read_on_the_read_only_session_and_only_reads_are_measured() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let session = |p: &Plan| {
        p.root
            .properties
            .iter()
            .find(|(k, _)| k == "Session")
            .map(|(_, v)| v.clone())
    };
    let read = f.rt.explain(&c.id, "rows 5", None, true).await.unwrap();
    assert_eq!(read.mode, ExplainMode::Analyze);
    assert_eq!(read.root.actual_rows, Some(7.0));
    assert_eq!(session(&read).as_deref(), Some("read-only"));
    // A statement that could write is never run to measure it, only estimated.
    let write = f.rt.explain(&c.id, "write 1", None, true).await.unwrap();
    assert_eq!(write.mode, ExplainMode::Estimate);
    assert_eq!(write.root.actual_rows, None);
    let ddl = f.rt.explain(&c.id, "ddl x", None, true).await.unwrap();
    assert_eq!(ddl.mode, ExplainMode::Estimate);
    // Not asked to measure: the estimate.
    let estimate = f.rt.explain(&c.id, "rows 5", None, false).await.unwrap();
    assert_eq!(estimate.mode, ExplainMode::Estimate);
    f.rt.cancel_explain(&c.id).await.unwrap();
    // A closed connection has no plans.
    f.rt.disconnect(&c.id).await;
    assert!(f.rt.explain(&c.id, "rows 5", None, false).await.is_err());
}

#[tokio::test]
async fn the_overview_reads_light_figures_then_heavy_ones() {
    use treasury_core::health::{MetricSet, MetricStatus};
    let f = runtime();
    let c = open(&f.rt, Environment::Production).await;
    let light = f.rt.metrics(&c.id, MetricSet::Light).await.unwrap();
    assert_eq!(light.len(), 2);
    assert!(matches!(
        &light[1].status,
        MetricStatus::NeedsGrant { grant } if grant == "pg_monitor"
    ));
    let heavy = f.rt.metrics(&c.id, MetricSet::Heavy).await.unwrap();
    assert_eq!(heavy[0].id, "largest_tables");
    f.driver.restart();
    assert!(f.rt.metrics(&c.id, MetricSet::Light).await.is_err());
}

/// Runs `statement` to its end in the tab scope `scope`.
async fn run_in(f: &Fixture, c: &ConnectionConfig, statement: &str, scope: Option<&Scope>) -> u64 {
    let p = f.rt.prepare(&c.id, statement, scope).await.unwrap();
    let rid =
        f.rt.run(&c.id, statement, scope, p.token, None, true)
            .await
            .unwrap();
    finish(&f.rt, rid).await;
    rid
}

/// The database a statement of a tab in `scope` runs in.
async fn database_of(f: &Fixture, c: &ConnectionConfig, scope: Option<&Scope>) -> String {
    let rid = run_in(f, c, "where", scope).await;
    let w = f.rt.window(rid, 0, 0, 1).await.unwrap();
    match &w.rows[0][0] {
        Value::Text(t) => t.clone(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn each_tab_works_in_its_own_database() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let live = f.rt.live(&c.id).await.unwrap();
    assert_eq!(live.default_scope, Some(Scope::database("main")));
    let choices = f.rt.scopes(&c.id).await.unwrap();
    assert_eq!(choices.databases, ["main", "sales"]);
    assert!(choices.schemas.is_empty());

    let sales = Scope::database("sales");
    // A tab that chose nothing works where the connection opened; nothing is switched for it.
    assert_eq!(database_of(&f, &c, None).await, "main");
    assert!(f.driver.entered().is_empty());
    // Tabs take turns on the shared session, each in its own database, which is switched only
    // when the last statement ran elsewhere.
    assert_eq!(database_of(&f, &c, Some(&sales)).await, "sales");
    assert_eq!(database_of(&f, &c, Some(&sales)).await, "sales");
    assert_eq!(database_of(&f, &c, None).await, "main");
    assert_eq!(f.driver.entered(), ["sales", "main"]);

    // A statement reviewed in one database does not run in another.
    let p = f.rt.prepare(&c.id, "rows 1", Some(&sales)).await.unwrap();
    let err =
        f.rt.run(&c.id, "rows 1", None, p.token, None, true)
            .await
            .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Guard);

    // `use sales` typed in a tab moves the session there, and the tab follows: its next
    // statement, now in "sales", needs no switch.
    let p = f.rt.prepare(&c.id, "use sales", None).await.unwrap();
    assert_eq!(p.enters, Some(sales.clone()));
    let before = f.driver.entered().len();
    run_in(&f, &c, "use sales", None).await;
    assert_eq!(database_of(&f, &c, Some(&sales)).await, "sales");
    assert_eq!(f.driver.entered().len(), before);
    // After a rollback Treasury cannot tell where the session is, so it moves it again.
    run_in(&f, &c, "rollback", Some(&sales)).await;
    assert_eq!(database_of(&f, &c, Some(&sales)).await, "sales");
    assert_eq!(f.driver.entered().len(), before + 1);
    // A database the server does not have fails the statement, and nothing runs.
    let nowhere = Scope::database("nowhere");
    let p = f.rt.prepare(&c.id, "where", Some(&nowhere)).await.unwrap();
    assert!(
        f.rt.run(&c.id, "where", Some(&nowhere), p.token, None, true)
            .await
            .is_err()
    );
    assert_eq!(database_of(&f, &c, None).await, "main");

    // Edits go to the database their rows came from, even after another tab moved the session.
    let rid = run_in(&f, &c, "rows 3", Some(&sales)).await;
    assert_eq!(database_of(&f, &c, None).await, "main");
    let edits = RowEdits {
        cells: vec![cell(0, Some("10"))],
        deletes: vec![],
        inserts: vec![],
        expire: None,
    };
    f.rt.edit_apply(rid, 0, &edits).await.unwrap();
    assert_eq!(f.driver.applied_in(), ["sales"]);
}

/// In manual commit mode, changes wait in a transaction until Commit, and Roll back throws
/// them away; reads open none.
#[tokio::test]
async fn manual_commit_holds_changes_until_commit() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    assert!(!f.rt.transaction(&c.id).await.unwrap().manual);
    assert!(f.rt.set_manual_commit(&c.id, true).await.unwrap().manual);
    run_all(&f, &c, "rows 3").await;
    assert_eq!(
        f.rt.transaction(&c.id).await.unwrap().status,
        TxStatus::Idle
    );
    run_all(&f, &c, "write").await;
    run_all(&f, &c, "write").await;
    assert_eq!(f.driver.kept(), 0);
    let tx = f.rt.transaction(&c.id).await.unwrap();
    assert_eq!((tx.status, tx.statements), (TxStatus::Open, 2));
    assert_eq!(f.rt.open_transactions(), vec![(c.id.clone(), 2)]);
    let tx = f.rt.commit(&c.id).await.unwrap();
    assert_eq!((tx.status, tx.statements), (TxStatus::Idle, 0));
    assert_eq!(f.driver.kept(), 2);

    run_all(&f, &c, "write").await;
    assert_eq!(f.rt.transaction(&c.id).await.unwrap().statements, 1);
    f.rt.rollback(&c.id).await.unwrap();
    assert_eq!(f.driver.kept(), 2);
    assert!(f.rt.open_transactions().is_empty());
}

/// Without manual commit, each change is kept as it ends, and a typed BEGIN is followed until
/// its COMMIT.
#[tokio::test]
async fn a_typed_begin_is_followed_until_its_commit() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    run_all(&f, &c, "write").await;
    assert_eq!(f.driver.kept(), 1);
    assert_eq!(
        f.rt.transaction(&c.id).await.unwrap().status,
        TxStatus::Idle
    );
    run_all(&f, &c, "begin").await;
    run_all(&f, &c, "write").await;
    let tx = f.rt.transaction(&c.id).await.unwrap();
    assert_eq!((tx.status, tx.statements), (TxStatus::Open, 1));
    assert_eq!(f.driver.kept(), 1);
    run_all(&f, &c, "commit").await;
    assert_eq!(f.driver.kept(), 2);
    assert_eq!(
        f.rt.transaction(&c.id).await.unwrap().status,
        TxStatus::Idle
    );
}

/// Manual commit mode is left only once the open transaction is committed or rolled back, and
/// a connection can be set to start in it.
#[tokio::test]
async fn manual_commit_is_left_once_nothing_waits() {
    let f = runtime();
    let mut c = ConnectionConfig::new("orders", Engine::Postgres, "mock").unwrap();
    c.manual_commit = true;
    f.rt.secrets_of(&c.id)
        .set(
            treasury_core::config::SecretSlot::Password,
            &secrecy::SecretString::from(PASSWORD),
        )
        .unwrap();
    f.rt.connect(&c).await.unwrap();
    assert!(f.rt.transaction(&c.id).await.unwrap().manual);
    run_all(&f, &c, "write").await;
    let err = f.rt.set_manual_commit(&c.id, false).await.unwrap_err();
    assert!(matches!(err.kind, ErrorKind::Guard), "{err:?}");
    f.rt.rollback(&c.id).await.unwrap();
    assert!(!f.rt.set_manual_commit(&c.id, false).await.unwrap().manual);
    run_all(&f, &c, "write").await;
    assert_eq!(f.driver.kept(), 1);
}

/// A transaction a statement failed in can only be rolled back.
#[tokio::test]
async fn a_failed_transaction_can_only_be_rolled_back() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    f.rt.set_manual_commit(&c.id, true).await.unwrap();
    run_all(&f, &c, "write").await;
    run_all(&f, &c, "boom").await;
    assert_eq!(
        f.rt.transaction(&c.id).await.unwrap().status,
        TxStatus::Failed
    );
    let err = f.rt.commit(&c.id).await.unwrap_err();
    assert!(err.message.contains("can only be rolled back"), "{err:?}");
    let tx = f.rt.rollback(&c.id).await.unwrap();
    assert_eq!(tx.status, TxStatus::Idle);
    assert_eq!(f.driver.kept(), 0);
}

/// Changes made while writes were unlocked are committed only while they still are.
#[tokio::test]
async fn locked_writes_refuse_the_commit() {
    let f = runtime();
    let mut c = ConnectionConfig::new("orders", Engine::Postgres, "mock").unwrap();
    c.read_only = true;
    f.rt.secrets_of(&c.id)
        .set(
            treasury_core::config::SecretSlot::Password,
            &secrecy::SecretString::from(PASSWORD),
        )
        .unwrap();
    f.rt.connect(&c).await.unwrap();
    f.rt.unlock_writes(&c.id).await.unwrap();
    f.rt.set_manual_commit(&c.id, true).await.unwrap();
    run_all(&f, &c, "write").await;
    f.rt.lock_writes(&c.id).await.unwrap();
    let err = f.rt.commit(&c.id).await.unwrap_err();
    assert!(matches!(err.kind, ErrorKind::Guard), "{err:?}");
    f.rt.unlock_writes(&c.id).await.unwrap();
    f.rt.commit(&c.id).await.unwrap();
    assert_eq!(f.driver.kept(), 1);
}

/// Saved grid edits wait in the transaction with the statements.
#[tokio::test]
async fn saved_edits_wait_for_the_commit() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    f.rt.set_manual_commit(&c.id, true).await.unwrap();
    let rid = run_all(&f, &c, "rows 5").await;
    let edits = RowEdits {
        cells: vec![cell(1, Some("20")), cell(2, Some("30"))],
        deletes: Vec::new(),
        inserts: vec![],
        expire: None,
    };
    f.rt.edit_apply(rid, 0, &edits).await.unwrap();
    let tx = f.rt.transaction(&c.id).await.unwrap();
    assert_eq!((tx.status, tx.statements), (TxStatus::Open, 2));
    f.rt.rollback(&c.id).await.unwrap();
}

/// The table rows are imported into.
fn people() -> treasury_core::schema::ObjectPath {
    use treasury_core::schema::{ObjectKind, ObjectPath};
    ObjectPath::root()
        .child(ObjectKind::Database, "db")
        .child(ObjectKind::Schema, "main")
        .child(ObjectKind::Table, "people")
}

/// A file named `name` holding `text`, in the fixture's directory.
fn csv(f: &Fixture, name: &str, text: &str) -> treasury_ipc::RowImport {
    let path = f._dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    treasury_ipc::RowImport::new(path.to_string_lossy())
}

/// A file of `n` people, `name_of(i)` naming the i-th.
fn many(f: &Fixture, n: u64, name_of: impl Fn(u64) -> String) -> treasury_ipc::RowImport {
    let mut text = String::from("id,name\n");
    for i in 1..=n {
        text.push_str(&format!("{i},{}\n", name_of(i)));
    }
    csv(f, "many.csv", &text)
}

fn inserted(f: &Fixture) -> Vec<Vec<(String, Value)>> {
    f.driver
        .applied()
        .into_iter()
        .flat_map(|c| c.changes)
        .map(|c| match c {
            RowChange::Insert { values } => values,
            other => panic!("not an insert: {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn an_import_preview_matches_columns_and_checks_every_value() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let req = csv(
        &f,
        "people.csv",
        "ID,name,born,active,extra\n1,Ann,1990-05-17,yes,x\n2,,,no,y\nthree,Cy,,true,z\n",
    );
    let p = f.rt.import_preview(&c.id, &people(), &req).await.unwrap();
    assert_eq!(p.table, "main.people");
    assert!(!p.workbook);
    assert_eq!(p.delimiter, Some(','));
    assert_eq!(p.encoding.as_deref(), Some("UTF-8"));
    assert_eq!(p.file_columns, ["ID", "name", "born", "active", "extra"]);
    // By name, without case; `extra` goes nowhere.
    let mapping: Vec<Option<&str>> = p.mapping.iter().map(Option::as_deref).collect();
    assert_eq!(
        mapping,
        [Some("id"), Some("Name"), Some("born"), Some("active"), None]
    );
    assert_eq!((p.rows, p.bad_rows), (3, 1));
    assert_eq!(p.problems, ["Row 4, id: “three” is not a whole number."]);
    assert_eq!(p.sample.len(), 3);
    assert_eq!(p.statements.len(), 2);
    assert_eq!(p.columns.len(), 4);
    assert!(!p.waits);

    // Nothing is written while a value does not fit.
    let err = f.rt.import_rows(&c.id, &people(), &req).await.unwrap_err();
    assert_eq!(
        err.message,
        "Nothing was imported: 1 row holds values that do not fit their column. Row 4, id: \
         “three” is not a whole number."
    );
    assert!(f.driver.applied().is_empty());

    // Leaving the column out, the rest fits; empty cells are NULL.
    let mut req = req;
    req.mapping = Some(vec![None, Some("Name".into()), Some("born".into())]);
    let p = f.rt.import_preview(&c.id, &people(), &req).await.unwrap();
    assert_eq!((p.bad_rows, p.problems.len()), (0, 0));
    assert_eq!(p.mapping.len(), 5);
    assert_eq!(f.rt.import_rows(&c.id, &people(), &req).await.unwrap(), 3);
    assert_eq!(
        inserted(&f)[1],
        [
            ("Name".to_owned(), Value::Null),
            ("born".to_owned(), Value::Null)
        ]
    );
    assert_eq!(
        inserted(&f)[0],
        [
            ("Name".to_owned(), Value::Text("Ann".into())),
            ("born".to_owned(), Value::Text("1990-05-17".into()))
        ]
    );
}

#[tokio::test]
async fn an_import_writes_every_row_in_one_transaction() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let req = many(&f, 1201, |i| format!("n{i}"));
    assert_eq!(
        f.rt.import_rows(&c.id, &people(), &req).await.unwrap(),
        1201
    );
    // In chunks, committed together.
    assert_eq!(f.driver.applied().len(), 3);
    let rows = inserted(&f);
    assert_eq!(rows.len(), 1201);
    assert_eq!(
        rows[1200],
        [
            ("id".to_owned(), Value::I64(1201)),
            ("Name".to_owned(), Value::Text("n1201".into()))
        ]
    );
    let tx = f.rt.transaction(&c.id).await.unwrap();
    assert_eq!(tx.status, TxStatus::Idle);
    assert_eq!(f.rt.import_progress(&c.id).await.unwrap(), None);
}

#[tokio::test]
async fn a_refused_row_undoes_the_whole_import() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let req = many(&f, 600, |i| {
        if i == 550 {
            "refused".into()
        } else {
            format!("n{i}")
        }
    });
    let err = f.rt.import_rows(&c.id, &people(), &req).await.unwrap_err();
    // Rows 2 to 501 of the file went in first, and were undone.
    assert_eq!(
        err.message,
        "Nothing was imported: the server refused a row from 502 to 601 of the file. invalid \
         input syntax for type integer: \"refused\""
    );
    assert!(f.driver.applied().is_empty());
    let tx = f.rt.transaction(&c.id).await.unwrap();
    assert_eq!(tx.status, TxStatus::Idle);
}

#[tokio::test]
async fn in_manual_commit_mode_imported_rows_wait_for_the_commit() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    f.rt.set_manual_commit(&c.id, true).await.unwrap();
    run_all(&f, &c, "write").await;
    let req = many(&f, 3, |i| format!("n{i}"));
    let p = f.rt.import_preview(&c.id, &people(), &req).await.unwrap();
    assert!(p.waits);
    assert_eq!(f.rt.import_rows(&c.id, &people(), &req).await.unwrap(), 3);
    assert!(f.driver.applied().is_empty());
    let tx = f.rt.transaction(&c.id).await.unwrap();
    assert_eq!((tx.status, tx.statements), (TxStatus::Open, 4));

    // A failed import leaves the transaction as it was.
    let bad = many(&f, 600, |i| {
        if i == 599 {
            "refused".into()
        } else {
            format!("n{i}")
        }
    });
    assert!(f.rt.import_rows(&c.id, &people(), &bad).await.is_err());
    let tx = f.rt.transaction(&c.id).await.unwrap();
    assert_eq!((tx.status, tx.statements), (TxStatus::Open, 4));
    f.rt.commit(&c.id).await.unwrap();
    assert_eq!(inserted(&f).len(), 3);
    assert_eq!(f.driver.kept(), 1);
}

#[tokio::test]
async fn a_cancelled_import_writes_nothing() {
    let f = runtime();
    let c = open(&f.rt, Environment::Development).await;
    let req = many(&f, 1000, |i| {
        if i == 1 {
            "slow".into()
        } else {
            format!("n{i}")
        }
    });
    let rt = Arc::new(f.rt);
    let running = {
        let (rt, id) = (rt.clone(), c.id.clone());
        tokio::spawn(async move { rt.import_rows(&id, &people(), &req).await })
    };
    // The first chunk is being written.
    let mut seen = None;
    for _ in 0..100 {
        seen = rt.import_progress(&c.id).await.unwrap();
        if seen.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(seen.map(|p| p.total), Some(1000));
    rt.import_cancel(&c.id).await.unwrap();
    let err = running.await.unwrap().unwrap_err();
    assert_eq!(
        err.message,
        "The import was cancelled. Nothing was imported."
    );
    assert!(f.driver.applied().is_empty());
}

#[tokio::test]
async fn a_read_only_connection_imports_nothing() {
    let f = runtime();
    let c = open(&f.rt, Environment::Production).await;
    let req = many(&f, 2, |i| format!("n{i}"));
    let err = f.rt.import_rows(&c.id, &people(), &req).await.unwrap_err();
    assert_eq!(
        err.message,
        "This connection is read-only. Unlock writes to import rows."
    );
    // The preview reads; it writes nothing.
    let p = f.rt.import_preview(&c.id, &people(), &req).await.unwrap();
    assert_eq!(p.rows, 2);
}
