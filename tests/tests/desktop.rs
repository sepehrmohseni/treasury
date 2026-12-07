//! The desktop app end to end. `tauri-driver` starts the real app, and the test works its window
//! the way a person would, against PostgreSQL in a container: add a connection from a connection
//! string, run statements, read the grid, edit rows in place after reading the statements the
//! edits become, confirm a DELETE after seeing its row count, work in several tabs and save one
//! as a query, search the history, and find the tabs and the history again after a restart.
//!
//! It runs through `cargo xtask ci desktop`, which builds the app, starts a display when there is
//! none and sets `TREASURY_APP` to the binary.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod desktop {
    use std::path::{Path, PathBuf};
    use testcontainers::core::wait::LogWaitStrategy;
    use testcontainers::core::{IntoContainerPort, WaitFor};
    use testcontainers::runners::AsyncRunner;
    use testcontainers::{GenericImage, ImageExt};
    use treasury_tests::docker::{sshd_image, with_startup};
    use treasury_tests::webdriver::{Session, TauriDriver, key};

    const PASSWORD: &str = "desktop-password";

    fn native_driver() -> PathBuf {
        std::env::var_os("TREASURY_NATIVE_DRIVER")
            .map_or_else(|| PathBuf::from("/usr/bin/WebKitWebDriver"), PathBuf::from)
    }

    /// Replaces the editor's text with `sql` and runs it with the toolbar button.
    fn run(s: &Session, sql: &str) {
        let editor = s.wait(".editor textarea", 10);
        s.clear(&editor);
        s.keys(&editor, sql);
        s.click_css(".editor-tools .run");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connect_query_edit_and_confirm_a_delete() {
        let app = PathBuf::from(
            std::env::var_os("TREASURY_APP")
                .expect("TREASURY_APP is not set; run this through `cargo xtask ci desktop`"),
        );
        let pg = with_startup(
            GenericImage::new("postgres", "19.0-alpine")
                .with_exposed_port(5432.tcp())
                // The image starts the server twice: once to initialise, then for real.
                .with_wait_for(WaitFor::log(
                    LogWaitStrategy::stdout_or_stderr(
                        "database system is ready to accept connections",
                    )
                    .with_times(2),
                )),
        )
        .with_env_var("POSTGRES_PASSWORD", PASSWORD)
        .with_env_var("POSTGRES_DB", "treasury")
        .start()
        .await
        .expect("start postgres");
        let host = pg.get_host().await.unwrap().to_string();
        let port = pg.get_host_port_ipv4(5432.tcp()).await.unwrap();
        // An SSH server that reaches the database on the containers' network.
        let sshd = with_startup(sshd_image().await)
            .start()
            .await
            .expect("start sshd");
        let ssh_host = sshd.get_host().await.unwrap().to_string();
        let ssh_port = sshd.get_host_port_ipv4(22.tcp()).await.unwrap();
        let pg_inside = pg.get_bridge_ip_address().await.unwrap();
        let redis = with_startup(
            GenericImage::new("redis", "7.4.12-alpine")
                .with_exposed_port(6379.tcp())
                .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections")),
        )
        .with_cmd(["redis-server", "--requirepass", PASSWORD])
        .start()
        .await
        .expect("start redis");
        let redis_host = redis.get_host().await.unwrap().to_string();
        let redis_port = redis.get_host_port_ipv4(6379.tcp()).await.unwrap();

        // A fresh profile, so the run starts from the first-launch screen.
        let profile = tempfile::tempdir().unwrap();
        let data = profile.path().join("data");
        let cache = profile.path().join("cache");
        // The release feed the app checks at start, served here with a newer version.
        let feed = serve_feed();
        let driver = TauriDriver::start(
            &native_driver(),
            &[
                ("XDG_DATA_HOME", &data),
                ("XDG_CACHE_HOME", &cache),
                ("TREASURY_UPDATE_URL", Path::new(&feed)),
            ],
        );
        let s = driver.session(&app);
        let shots = std::env::var_os("TREASURY_SCREENSHOTS").map(PathBuf::from);
        let shot = |name: &str| {
            if let Some(dir) = &shots {
                s.screenshot(&dir.join(format!("{name}.png")));
            }
        };

        // First launch: the two ways in, and the newer version is offered.
        s.wait_text(".home h1", "Connect to a database", 60);
        // The page's own script ran (the content security policy allows it) and saw no errors.
        assert_eq!(
            s.script("return window.__startupErrors"),
            serde_json::json!([])
        );
        s.wait_text(".statusbar .update", "Treasury 99.0.0 is available", 30);
        // The menu bar and the main toolbar are there from the start.
        s.wait_text(".menubar", "SQL Editor", 10);
        s.wait(".main-toolbar .tb-new-connection", 10);
        shot("1-home");
        s.click_css(".statusbar .update .btn:not(.primary)");
        assert!(s.find(".statusbar .update").is_none());

        // A connection from a connection string.
        s.click_css(".home .actions .btn.primary");
        let uri = s.wait("#cf-uri", 10);
        s.keys(
            &uri,
            &format!("postgres://postgres:{PASSWORD}@{host}:{port}/treasury?sslmode=disable"),
        );
        let name = s.wait("#cf-name", 10);
        s.click(&name);
        s.keys(&name, "smoke");
        shot("2-form");
        s.click_css(".dialog button[type=submit]");

        // Connected: the toolbar names it and the server answers.
        s.wait_text(".toolbar .conn-picker", "smoke", 30);
        s.wait_text(".statusbar", "PostgreSQL", 60);

        run(&s, "CREATE TABLE smoke (id int PRIMARY KEY, name text)");
        s.wait_text(&shown(".grid .message"), "Done", 30);
        run(
            &s,
            "INSERT INTO smoke VALUES (1, 'one'), (2, 'two'), (3, NULL)",
        );
        s.wait_text(&shown(".grid .message"), "3 rows changed", 30);

        // The SQL Editor menu runs the statement under the cursor, as Ctrl+Enter does.
        let editor = s.wait(".editor textarea", 10);
        s.clear(&editor);
        s.keys(&editor, "SELECT id, name FROM smoke ORDER BY id");
        s.click_css(".menubar .menu-title[data-menu='3']");
        s.wait_text(".menu-pop", "Execute statement", 10);
        shot("2b-menu");
        s.click_css(".menu-pop .m-run");
        assert!(s.find(".menu-pop").is_none());
        let grid = s.wait_text(&shown(".grid table"), "two", 30);
        assert!(grid.contains("one") && grid.contains("NULL"), "{grid}");
        s.wait_text(&shown(".result-foot"), "3 rows", 10);
        shot("3-grid");

        // In the smallest window the app allows, the menus, the toolbar, the editor, its
        // results and the status bar all stay in view, and nothing scrolls sideways.
        let (width, height) = s.window_size();
        s.resize(880, 560);
        s.wait_script(
            "return window.innerWidth <= 900 && window.innerHeight <= 580",
            10,
        );
        shot("3c-small-window");
        assert_eq!(
            s.script(
                "const box = (css) => document.querySelector(css).getBoundingClientRect(); \
                 const tools = [...document.querySelectorAll('.main-toolbar > *')]; \
                 const run = box('.editor-tools .run'); \
                 const body = [...document.querySelectorAll('.result-body')] \
                     .find((b) => b.offsetParent !== null).getBoundingClientRect(); \
                 return [box('.menubar').height <= 30, \
                         tools.every((t) => t.getBoundingClientRect().right <= window.innerWidth), \
                         run.bottom <= box('.editor-area').bottom, \
                         box('.editor').height >= 100, \
                         body.height >= 90, \
                         box('.statusbar').bottom <= window.innerHeight, \
                         document.documentElement.scrollWidth <= window.innerWidth]"
            ),
            serde_json::json!([true, true, true, true, true, true, true])
        );
        s.resize(width, height);
        s.wait_script(
            "return window.innerWidth > 900 && window.innerHeight > 580",
            10,
        );

        // Editing in place: change a cell, mark a row for deletion, read the statements, save.
        s.wait_text(&shown(".result-foot .edit-state"), "can be edited", 30);
        let two = s.wait(&cell(2, 2), 10);
        s.double_click(&two);
        // The editor opens with its text selected, so typing replaces it. WebDriver's own clear
        // would blur the field, which saves the edit and closes the editor.
        let input = s.wait(".cell-input", 10);
        s.script_on(
            &input,
            "arguments[0].value = 'deux'; \
             arguments[0].dispatchEvent(new Event('input', { bubbles: true }))",
        );
        s.keys(&input, &key::ENTER.to_string());
        s.wait_text(&shown(".result-foot .pending"), "1 change", 10);
        s.click_css(&cell(3, 1));
        s.click_css(&shown(".result-foot .delete-row"));
        s.wait_text(&shown(".result-foot .pending"), "2 changes", 10);
        shot("4-edits");
        s.click_css(&shown(".result-foot .btn.primary"));
        let review = s.wait_text(".dialog .statements", "UPDATE", 30);
        assert!(
            review.contains("'deux'") && review.contains("DELETE FROM"),
            "{review}"
        );
        shot("5-review");
        s.click_css(".dialog .btn.primary");
        s.wait_text(".statusbar", "Saved. 2 rows changed.", 30);
        // The statement runs again, so the grid shows the rows as they are now.
        s.wait_text(&shown(".grid table"), "deux", 30);
        s.wait_text(&shown(".result-foot"), "2 rows", 30);

        // A DELETE on a shared database shows its row count first.
        run(&s, "DELETE FROM smoke WHERE id = 1");
        let dialog = s.wait_text(".dialog", "It changes 1 row", 30);
        assert!(dialog.contains("smoke"), "{dialog}");
        shot("6-confirm");
        s.click_css(".dialog .btn.primary");
        s.wait_text(&shown(".grid .message"), "1 row changed", 30);

        run(&s, "SELECT id, name FROM smoke");
        s.wait_text(&shown(".result-foot"), "1 row", 30);
        assert_eq!(s.text(&s.wait(&cell(1, 2), 10)), "deux");
        shot("7-after");

        // Copy: a click, then a shift-click, selects a rectangle; "Copy as" puts it on the
        // clipboard in the format picked.
        s.click_css(&cell(1, 1));
        s.script_on(
            &s.wait(&cell(1, 2), 10),
            "arguments[0].dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))",
        );
        // The footer adds up the numbers selected, and says how long the statement took.
        s.wait_text(
            &shown(".result-foot .sel-stats"),
            "2 cells · sum 2 · avg 2 · min 2 · max 2",
            10,
        );
        let rows = s.text(&s.wait(&shown(".result-foot .rows-text"), 10));
        assert!(
            rows.starts_with("1 row in ") && rows.ends_with(" ms"),
            "{rows}"
        );
        // Shift+Enter shows the selected value in full.
        s.keys(
            &s.wait(&shown(".grid"), 10),
            &format!("{}{}{}", key::SHIFT, key::ENTER, key::NULL),
        );
        s.wait_text(".dialog.value-viewer .value-text", "deux", 10);
        s.wait_text(".dialog.value-viewer header", "name, row 1", 10);
        s.click_css(".dialog.value-viewer footer .btn.primary");
        s.wait_script("return !document.querySelector('.dialog.value-viewer')", 10);
        s.script_on(
            &s.wait(&shown(".result-foot .copy-as"), 10),
            "arguments[0].value = 'CSV'; \
             arguments[0].dispatchEvent(new Event('change', { bubbles: true }))",
        );
        // The notice comes once the clipboard took the text. WebKit lets a page write to the
        // clipboard but not read it back, so the text itself is checked in the runtime's tests.
        s.wait_text(".statusbar", "Copied 1 row as CSV.", 10);

        // A new row, typed in at the top of the grid, is saved with the other changes.
        s.click_css(&shown(".result-foot .add-row"));
        for (column, value) in [(2, "7"), (3, "seven")] {
            let cell = s.wait(
                &shown(&format!(".grid tr.new-row td:nth-child({column})")),
                10,
            );
            s.double_click(&cell);
            let input = s.wait(".cell-input", 10);
            s.script_on(
                &input,
                &format!(
                    "arguments[0].value = '{value}'; \
                     arguments[0].dispatchEvent(new Event('input', {{ bubbles: true }}))"
                ),
            );
            s.keys(&input, &key::ENTER.to_string());
        }
        s.wait_text(&shown(".result-foot .pending"), "1 change", 10);
        s.click_css(&shown(".result-foot .btn.primary"));
        let review = s.wait_text(".dialog .statements", "INSERT INTO", 30);
        assert!(review.contains("'seven'"), "{review}");
        s.click_css(".dialog .btn.primary");
        s.wait_text(".statusbar", "Saved. 1 row changed.", 30);
        s.wait_text(&shown(".grid table"), "seven", 30);

        // The navigator: the connection is a node of the tree, expanded once it opened, with
        // its schemas and their objects under it.
        s.wait(".navigator .item.connection.active[aria-expanded=true]", 10);
        s.wait_item(".tree .item", "public", 10);
        // The server's own schemas stay out of the way until they are asked for.
        assert!(!s.page_text().contains("pg_catalog"));
        s.click_css(".nav-tools .nav-system");
        s.wait_item(".tree .item", "pg_catalog", 10);
        s.click_css(".nav-tools .nav-system");
        s.wait_script(
            "return ![...document.querySelectorAll('.tree .item')].some(e => e.innerText.includes('pg_catalog'))",
            10,
        );
        s.click(&s.wait_item(".tree .item", "public", 10));
        s.click(&s.wait_item(".tree .item", "Tables", 10));
        let table = s.wait_item(".tree .item", "smoke", 10);
        // A double-click opens the table's editor at its columns.
        s.double_click(&table);
        s.wait_text(".tab-strip .etab.on", "smoke", 10);
        s.wait_text(".object-title", "in public", 10);
        let columns = s.wait_text(".object-props .columns-table", "name", 30);
        assert!(
            columns.contains("integer") && columns.contains("text") && columns.contains("PK"),
            "{columns}"
        );
        s.click_css(".props-nav .s-indexes");
        s.wait_text(".object-props .indexes-table", "smoke_pkey", 30);
        s.click_css(".props-nav .s-ddl");
        s.wait_text(".object-props .ddl-text", "CREATE TABLE", 30);
        shot("8-tree");
        // Export data, from the right-click menu: a format, then the file.
        s.script_on(
            &s.wait_item(".tree .item", "smoke", 10),
            "arguments[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 120, clientY: 300 }))",
        );
        s.click_css(".context-menu .m-export");
        s.wait_text(".dialog.export header", "Export data: smoke", 10);
        s.click_css(".dialog.export .ex-xlsx");
        s.wait_text(".dialog.export", "next sheet", 10);
        assert_eq!(
            s.script("return document.querySelector('.dialog.export .ex-xlsx').getAttribute('aria-pressed')"),
            serde_json::json!("true")
        );
        shot("8a-export");
        s.click_css(".dialog.export footer .btn:not(.primary)");
        s.wait_script("return !document.querySelector('.dialog.export')", 10);
        // Its rows, from the right-click menu, in the grid that edits them.
        s.script_on(
            &s.wait_item(".tree .item", "smoke", 10),
            "arguments[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 120, clientY: 300 }))",
        );
        s.click_css(".context-menu .m-data");
        assert!(s.find(".context-menu").is_none());
        s.wait(".object-tabs .data-tab.on", 10);
        s.wait_text(&shown(".grid table"), "deux", 30);
        s.wait_text(&shown(".result-foot .edit-state"), "can be edited", 30);
        assert_eq!(tab_count(&s), 2);
        shot("8b-table-data");
        // The filter box reads only the rows that match, from the server.
        let filter = s.wait(&shown(".filter-input"), 10);
        s.keys(&filter, "name = 'seven'");
        s.keys(&filter, &key::ENTER.to_string());
        s.wait_text(&shown(".result-foot"), "1 row", 30);
        assert!(!s.text(&s.wait(&shown(".grid table"), 10)).contains("deux"));
        // Anything but one condition is refused, and the rows stay as they were.
        s.script_on(
            &filter,
            "arguments[0].value = '1 = 1; DROP TABLE smoke'; \
             arguments[0].dispatchEvent(new Event('input', { bubbles: true }))",
        );
        s.click_css(&shown(".filter-apply"));
        s.wait_text(&shown(".data-error"), "one condition", 10);
        s.wait_text(&shown(".result-foot"), "1 row", 10);
        s.click_css(&shown(".filter-clear"));
        s.wait_text(&shown(".result-foot"), "2 rows", 30);
        assert!(s.find(&shown(".data-error")).is_none());
        // A click on a header sorts on the server: smallest first, then largest first.
        s.click(&s.wait_item(&shown(".grid th .col-sort"), "id", 10));
        s.wait(&shown(".grid th[aria-sort=ascending]"), 30);
        s.wait_text(&cell(1, 2), "deux", 30);
        s.click(&s.wait_item(&shown(".grid th .col-sort"), "id", 10));
        s.wait(&shown(".grid th[aria-sort=descending]"), 30);
        s.wait_text(&cell(1, 2), "seven", 30);
        s.wait_text(&shown(".sort-state"), "Sorted by id ↓", 10);
        // The row panel shows the selected row one field per line, and stays open.
        s.click_css(&cell(2, 2));
        s.click_css(&shown(".result-foot .row-panel-toggle"));
        let row = s.wait_text(&shown(".row-panel"), "deux", 10);
        assert!(row.contains("Row 2") && row.contains("name"), "{row}");
        shot("8c-table-filter");
        // A field of the row panel changes in place, like a cell of the grid, and the change
        // waits with the others to be saved or discarded.
        s.double_click(&s.wait_item(&shown(".row-panel .row-fields dd.can-edit"), "deux", 10));
        let field = s.wait(&shown(".row-panel .field-input"), 10);
        s.script_on(
            &field,
            "arguments[0].value = 'two'; \
             arguments[0].dispatchEvent(new Event('input', { bubbles: true }))",
        );
        s.keys(&field, &key::ENTER.to_string());
        s.wait_text(&shown(".result-foot .pending"), "1 change", 10);
        s.wait_text(&cell(2, 2), "two", 10);
        s.wait_text(&shown(".row-panel .row-fields dd.changed"), "two", 10);
        s.click(&s.wait_item(&shown(".result-foot .btn"), "Discard", 10));
        s.wait_text(&cell(2, 2), "deux", 10);
        // A table made in a SQL editor shows in the navigator once it exists.
        s.click(&s.wait_item(".tab-strip .etab-title", "Query 1", 10));
        run(&s, "CREATE TABLE smoke_later (id int)");
        s.wait_text(&shown(".grid .message"), "Done", 30);
        s.wait_item(".tree .item", "smoke_later", 30);
        // What throws data away asks first, on every connection.
        run(&s, "DROP TABLE smoke_later");
        s.wait_text(".dialog .confirm-why", "It drops what it names", 30);
        assert!(
            s.find("#gd-name").is_none(),
            "a development connection asks for a yes only"
        );
        shot("11b-confirm-drop");
        s.click_css(".dialog .btn.primary");
        s.wait_text(&shown(".grid .message"), "Done", 30);
        s.wait_script(
            "return ![...document.querySelectorAll('.tree .item')].some(e => e.innerText.includes('smoke_later'))",
            30,
        );
        // Each SQL tab runs in the schema picked in the toolbar, as in the connection's own
        // until another is picked.
        run(&s, "CREATE SCHEMA sales");
        s.wait_text(&shown(".grid .message"), "Done", 30);
        run(
            &s,
            "CREATE TABLE sales.items (id int PRIMARY KEY, name text)",
        );
        s.wait_text(&shown(".grid .message"), "Done", 30);
        run(&s, "INSERT INTO sales.items VALUES (1, 'pen')");
        s.wait_text(&shown(".grid .message"), "1 row changed", 30);
        s.wait_text(".toolbar .scope-picker", "public", 30);
        s.click_css(".toolbar .scope-picker");
        let sales = s.wait_item(".picker-list li", "sales", 30);
        shot("11c-schema-picker");
        s.click(&sales);
        assert!(s.find(".picker-pop").is_none());
        s.wait_text(".toolbar .scope-picker", "sales", 10);
        run(&s, "SELECT name FROM items");
        s.wait_text(&shown(".grid table"), "pen", 30);
        // Ctrl+0 opens the list from the keyboard; arrows and Enter pick, Escape closes it.
        let editor = s.wait(".editor textarea", 10);
        s.keys(&editor, &format!("{}0{}", key::CONTROL, key::NULL));
        let filter = s.wait(".picker-filter", 10);
        s.keys(&filter, "publ");
        s.wait_text(".picker-list li.on", "public", 30);
        s.keys(&filter, &key::ESCAPE.to_string());
        s.wait_script("return !document.querySelector('.picker-pop')", 10);
        s.wait_text(".toolbar .scope-picker", "sales", 10);
        // SET search_path typed in the editor moves the picker too.
        run(&s, "SET search_path TO public");
        s.wait_text(".toolbar .scope-picker", "public", 30);
        run(&s, "SELECT id, name FROM smoke ORDER BY id");
        s.wait_text(&shown(".result-foot"), "2 rows", 30);
        // The result of any query filters and sorts on the server: the query is read again
        // with the condition and the order laid over it, and its text stays as typed.
        s.click(&s.wait_item(&shown(".grid th .col-sort"), "name", 10));
        s.wait_text(&shown(".result-filter .sort-state"), "Sorted by name ↑", 30);
        s.click(&s.wait_item(&shown(".grid th .col-sort"), "name", 10));
        s.wait_text(&shown(".result-filter .sort-state"), "Sorted by name ↓", 30);
        s.wait_text(&cell(1, 2), "seven", 30);
        // Its rows can still be edited.
        s.wait(&shown(".result-foot .add-row"), 30);
        let filter = s.wait(&shown(".result-filter .filter-input"), 10);
        s.keys(&filter, &format!("id > 2{}", key::ENTER));
        s.wait_text(&shown(".result-foot"), "1 row", 30);
        shot("11d-result-filter");
        s.wait_text(".editor pre", "SELECT id, name FROM smoke ORDER BY id", 10);
        // A condition the server cannot read says so above the rows, which stay as they were.
        let filter = s.wait(&shown(".result-filter .filter-input"), 10);
        s.clear(&filter);
        s.keys(&filter, &format!("no_such_column > 2{}", key::ENTER));
        s.wait_text(&shown(".result-filter .data-error"), "no_such_column", 30);
        s.wait_text(&shown(".result-foot"), "1 row", 10);
        s.click_css(&shown(".result-filter .filter-clear"));
        s.wait_text(&shown(".result-foot"), "2 rows", 30);
        s.click_css(&shown(".result-filter .sort-clear"));
        s.wait_script(
            "return !document.querySelector('.pane:not([hidden]) .result-filter .sort-state')",
            30,
        );
        s.wait_text(&cell(1, 2), "deux", 30);

        // Manual commit: changes wait in a transaction until Commit or Roll back, and the
        // toolbar counts them.
        s.click_css(".toolbar .tx-mode");
        s.wait_text(".toolbar .tx-mode", "Manual commit", 10);
        s.wait_text(".toolbar .tx-count", "Nothing to commit", 10);
        run(&s, "INSERT INTO public.smoke VALUES (99, 'pending')");
        s.wait_text(&shown(".grid .message"), "1 row changed", 30);
        s.wait_text(".toolbar .tx-count", "1 statement to commit", 10);
        shot("11e-manual-commit");
        // Leaving manual commit waits for the transaction to end.
        s.click_css(".toolbar .tx-mode");
        s.wait_text(
            ".statusbar",
            "Commit or roll back the open transaction first",
            10,
        );
        s.click_css(".toolbar .tx-rollback");
        s.wait_text(".statusbar", "Rolled back.", 10);
        s.wait_text(".toolbar .tx-count", "Nothing to commit", 10);
        run(&s, "SELECT count(*) AS n FROM public.smoke WHERE id = 99");
        s.wait_text(&cell(1, 1), "0", 30);
        run(&s, "INSERT INTO public.smoke VALUES (99, 'kept')");
        s.wait_text(".toolbar .tx-count", "1 statement to commit", 30);
        s.click_css(".toolbar .tx-commit");
        s.wait_text(".statusbar", "Committed.", 10);
        s.wait_text(".toolbar .tx-count", "Nothing to commit", 10);
        // Inside the transaction, the rows a change touches are counted as they stand in it:
        // the committed row and the one still waiting.
        run(&s, "INSERT INTO public.smoke VALUES (100, 'held')");
        s.wait_text(".toolbar .tx-count", "1 statement to commit", 30);
        run(&s, "DELETE FROM public.smoke WHERE id >= 99");
        s.wait_text(".dialog", "It changes 2 rows", 30);
        s.click_css(".dialog .btn.primary");
        s.wait_text(".toolbar .tx-count", "2 statements to commit", 30);
        s.click_css(".toolbar .tx-commit");
        s.wait_text(".toolbar .tx-count", "Nothing to commit", 10);
        s.click_css(".toolbar .tx-mode");
        s.wait_text(".toolbar .tx-mode", "Auto-commit", 10);
        assert!(s.find(".toolbar .tx-count").is_none());
        run(&s, "SELECT id, name FROM smoke ORDER BY id");
        s.wait_text(&cell(1, 2), "deux", 30);

        // Import rows, from the right-click menu on a table: the file and how it reads, the
        // table column each file column goes into, then the statements, before anything is
        // written. The file is checked again when the import starts.
        let files = tempfile::tempdir().unwrap();
        let csv = files.path().join("people.csv");
        std::fs::write(&csv, "ID;Name\n201;uno\n202;dos\nx;tres\n").unwrap();
        s.script_on(
            &s.wait_item(".tree .item", "smoke", 10),
            "arguments[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 120, clientY: 300 }))",
        );
        s.click_css(".context-menu .m-import-rows");
        s.wait_text(".dialog.import-rows header", "Import rows into smoke", 10);
        let set_path = |s: &Session| {
            s.script_on(
                &s.wait("#ir-path", 10),
                &format!(
                    "arguments[0].value = {}; \
                     arguments[0].dispatchEvent(new Event('change', {{ bubbles: true }}))",
                    serde_json::json!(csv.to_string_lossy())
                ),
            );
        };
        set_path(&s);
        s.wait_text(".dialog .ir-count", "3 rows to import", 30);
        // The text of a select is its chosen option's, which some WebKit versions do not give
        // through WebDriver.
        s.wait_script(
            "const d = document.querySelector('#ir-delimiter'); \
             return !!d && d.selectedOptions[0].textContent === 'Found in the file: Semicolon'",
            10,
        );
        s.wait_text(".dialog .ir-sample", "tres", 10);
        shot("11f-import-source");
        // On a screen shorter than the dialog, its steps scroll and its buttons stay in view.
        s.script(
            "const d = document.querySelector('.dialog.import-rows'); \
             d.style.maxHeight = '320px'; d.style.minHeight = '0'",
        );
        assert_eq!(
            s.script(
                "const d = document.querySelector('.dialog.import-rows').getBoundingClientRect(); \
                 const b = document.querySelector('.dialog .ir-next').getBoundingClientRect(); \
                 const body = document.querySelector('.dialog.import-rows .body'); \
                 return [b.top >= d.top && b.bottom <= d.bottom && d.bottom <= window.innerHeight, \
                         body.scrollHeight > body.clientHeight]"
            ),
            serde_json::json!([true, true])
        );
        s.script(
            "const d = document.querySelector('.dialog.import-rows'); \
             d.style.maxHeight = ''; d.style.minHeight = ''",
        );
        s.click_css(".dialog .ir-next");
        // ID and Name found id and name; a value that is not a number stops the import here.
        s.wait_text(
            ".dialog .ir-problems",
            "Row 4, id: “x” is not a whole number.",
            30,
        );
        s.wait_text(".dialog .ir-first", "201", 10);
        assert_eq!(
            s.script("return document.querySelector('.dialog .ir-next').disabled"),
            serde_json::json!(true)
        );
        shot("11g-import-columns");
        // Left out, the key has no value: the server refuses the rows and nothing is written.
        s.script_on(
            &s.wait(".dialog .ir-mapping .ir-target", 10),
            "arguments[0].value = ''; arguments[0].dispatchEvent(new Event('change', { bubbles: true }))",
        );
        s.wait_script("return !document.querySelector('.dialog .ir-problems')", 30);
        s.wait_script(
            "return !document.querySelector('.dialog .ir-next').disabled",
            30,
        );
        s.click_css(".dialog .ir-next");
        s.wait_text(".dialog .ir-import", "Import 3 rows", 10);
        s.click_css(".dialog .ir-import");
        s.wait_text(".dialog .dialog-alert", "Nothing was imported", 60);
        // The file fixed, read again: its columns are matched by name again.
        std::fs::write(&csv, "ID;Name\n201;uno\n202;dos\n203;tres\n").unwrap();
        s.click_css(".dialog .ir-back");
        s.click_css(".dialog .ir-back");
        set_path(&s);
        s.wait_script(
            "return !document.querySelector('.dialog .ir-next').disabled",
            30,
        );
        s.click_css(".dialog .ir-next");
        s.wait_text(".dialog .ir-first", "201", 10);
        assert!(s.find(".dialog .ir-problems").is_none());
        s.click_css(".dialog .ir-next");
        let statements = s.wait_text(".dialog .ir-statements", "INSERT INTO", 10);
        assert!(
            statements.contains("'uno'") && statements.contains("203"),
            "{statements}"
        );
        shot("11h-import-review");
        s.click_css(".dialog .ir-import");
        s.wait_text(".statusbar", "Imported 3 rows into smoke.", 60);
        s.wait_script("return !document.querySelector('.dialog.import-rows')", 10);
        run(&s, "SELECT count(*) AS n FROM smoke WHERE id > 200");
        s.wait_text(&cell(1, 1), "3", 30);
        run(&s, "DELETE FROM smoke WHERE id > 200");
        s.wait_text(".dialog", "It changes 3 rows", 30);
        s.click_css(".dialog .btn.primary");
        s.wait_text(&shown(".grid .message"), "3 rows changed", 30);
        run(&s, "SELECT id, name FROM smoke ORDER BY id");
        s.wait_text(&cell(1, 2), "deux", 30);

        s.click(&s.wait_item(".tab-strip .etab-title", "smoke", 10));
        // Properties again, then back to the SQL editor, which kept its text.
        s.click_css(".object-tabs .props-tab");
        s.wait(".object-props .props-nav", 10);

        // Tabs: each keeps its text and its result while another is shown.
        s.click_css(".tab-strip .etab-new");
        s.wait_text(".tab-strip .etab.on", "Query 2", 10);
        run(&s, "SELECT 'second tab' AS note");
        s.wait_text(&shown(".grid table"), "second tab", 30);
        s.click(&s.wait_item(".tab-strip .etab-title", "Query 1", 10));
        s.wait_text(".editor pre", "SELECT id, name FROM smoke", 10);
        assert_eq!(s.text(&s.wait(&cell(1, 2), 10)), "deux");

        // A tab saved as a query, in a folder, takes the query's name.
        s.click(&s.wait_item(".tab-strip .etab-title", "Query 2", 10));
        s.wait_text(".editor pre", "second tab", 10);
        s.click_css(".toolbar .save-query");
        let name = s.wait("#sq-name", 10);
        s.keys(&name, "Second tab");
        s.keys(&s.wait("#sq-folder", 10), "checks / daily");
        shot("9-save-query");
        s.click_css(".dialog button[type=submit]");
        s.wait_text(".statusbar", "Saved \"Second tab\".", 10);
        s.wait_text(".tab-strip .etab.on", "Second tab", 10);
        s.click_css(".side-views .view-queries");
        let list = s.wait_text(".list.queries", "checks/daily", 10);
        assert!(list.contains("Second tab"), "{list}");
        shot("10-tabs-and-queries");

        // Changing the text marks the tab until Ctrl+S saves the query again.
        let editor = s.wait(".editor textarea", 10);
        s.keys(&editor, " ");
        s.wait(".tab-strip .etab.on .changed-dot", 10);
        s.keys(&editor, &format!("{}s{}", key::CONTROL, key::NULL));
        s.wait_script(
            "return !document.querySelector('.tab-strip .etab.on .changed-dot')",
            10,
        );

        // A tab whose text is saved closes without asking, and the query opens it again.
        s.click_css(".tab-strip .etab.on .etab-close");
        s.wait_script(
            "return document.querySelectorAll('.tab-strip .etab').length === 2",
            10,
        );
        s.click(&s.wait_item(".list.queries .item", "Second tab", 10));
        s.wait_text(".tab-strip .etab.on", "Second tab", 10);
        s.wait_text(".editor pre", "second tab", 10);

        // A tab with text saved nowhere else asks first.
        s.click_css(".tab-strip .etab-new");
        s.wait_text(".tab-strip .etab.on", "Query 2", 10);
        s.keys(&s.wait(".editor textarea", 10), "SELECT 'draft'");
        s.click_css(".tab-strip .etab.on .etab-close");
        s.wait_text(".dialog", "not saved as a query", 10);
        s.click_css(".dialog footer .btn:first-child");
        assert!(s.find(".dialog").is_none());
        assert_eq!(tab_count(&s), 4);

        // History: what ran on this connection, searchable; an entry opens in a new tab, since
        // the one shown holds text.
        s.click_css(".side-views .view-history");
        s.wait_text(".list.history", "SELECT 'second tab' AS note", 10);
        s.keys(&s.wait("#history-search", 10), "insert into smoke one");
        s.wait_script(
            "const e = [...document.querySelectorAll('.list.history .entry-text')]; \
             return e.length === 1 && e[0].innerText.startsWith('INSERT INTO smoke')",
            10,
        );
        shot("11-history");
        s.click_css(".list.history .entry");
        s.wait_text(".tab-strip .etab.on", "Query 3", 10);
        s.wait_text(".editor pre", "INSERT INTO smoke", 10);

        // Format lays the statement out on lines, as one edit that can be undone.
        s.click_css(".toolbar .format");
        s.wait_text(".editor pre", "VALUES\n", 10);
        // WebDriver's keys do not reach WebKit's editing commands, so the page is asked to undo,
        // as Ctrl+Z does for a person.
        assert_eq!(
            s.script("return document.execCommand('undo')"),
            serde_json::json!(true)
        );
        s.wait_text(".editor pre", "INSERT INTO smoke VALUES (1, 'one')", 10);

        // Run all: every statement in turn, each with its own result.
        let editor = s.wait(".editor textarea", 10);
        s.clear(&editor);
        s.keys(
            &editor,
            "CREATE TABLE script_t (n int);\nINSERT INTO script_t VALUES (1), (2);\n\
             SELECT n FROM script_t ORDER BY n",
        );
        s.click_css(".toolbar .run-all");
        s.wait_text(".statusbar", "Ran all 3 statements.", 30);
        let tabs = s.wait_text(&shown(".result-tabs"), "3 · Result", 30);
        assert!(
            tabs.contains("1 · Done") && tabs.contains("2 · 2 rows changed"),
            "{tabs}"
        );
        assert_eq!(s.text(&s.wait(&cell(2, 1), 10)), "2");
        shot("12-run-all");
        s.click(&s.wait_item(&shown(".result-tabs button"), "2 · 2 rows", 10));
        s.wait_text(&shown(".grid .message"), "2 rows changed", 10);

        // The value viewer lays out XML on indented lines, and shows binary data as a hex dump
        // and, when it holds one, as the image.
        // A 32 by 32 PNG of 115 bytes.
        let png = "89504e470d0a1a0a0000000d4948445200000020000000200802000000fc18eda30000003a4944415478da63d0cff6c78abebc7f8c1591aa9e61\
                   d482510b868005d4320897fa510b462d180a168c1615a3168c5a305a1f8c5a306a011001006c345e6adfce0ea20000000049454e44ae426082";
        run(
            &s,
            &format!(
                "SELECT '<order><item>pen</item></order>'::xml AS doc, decode('{png}', 'hex') AS png"
            ),
        );
        s.wait_text(&shown(".grid table"), "<order>", 30);
        let viewer = |column: usize| {
            s.click_css(&cell(1, column));
            s.keys(
                &s.wait(&shown(".grid"), 10),
                &format!("{}{}{}", key::SHIFT, key::ENTER, key::NULL),
            );
        };
        viewer(1);
        s.wait_text(
            ".dialog.value-viewer .value-text",
            "<order>\n  <item>pen</item>\n</order>",
            10,
        );
        s.click_css(".dialog.value-viewer footer .btn.primary");
        s.wait_script("return !document.querySelector('.dialog.value-viewer')", 10);
        viewer(2);
        s.wait_text(".dialog.value-viewer .value-text", "|.PNG........IHDR|", 10);
        s.wait_script(
            "return document.querySelector('.dialog.value-viewer .value-image:not(.broken)')?.naturalWidth === 32",
            10,
        );
        s.wait_text(".dialog.value-viewer .value-size", "115 bytes", 10);
        shot("12a-binary-value");
        s.click_css(".dialog.value-viewer footer .btn.primary");
        s.wait_script("return !document.querySelector('.dialog.value-viewer')", 10);

        // A script stops at the first statement that fails.
        s.clear(&editor);
        s.keys(
            &editor,
            "SELECT 1 AS one; SELECT * FROM no_such_table; SELECT 3 AS three",
        );
        s.click_css(".toolbar .run-all");
        let bar = s.wait_text(
            ".statusbar",
            "Statement 2 of 3 failed, so the ones after it did not run",
            30,
        );
        assert!(bar.contains("no_such_table"), "{bar}");
        let tabs = s.text(&s.wait(&shown(".result-tabs"), 10));
        assert!(!tabs.contains("3") && !tabs.contains("2 ·"), "{tabs}");

        // Explain: the plan of the statement under the cursor, in a tab beside the results.
        s.clear(&editor);
        s.keys(&editor, "SELECT n FROM script_t WHERE n > 1 ORDER BY n");
        s.click_css(".toolbar .explain");
        s.wait_text(&shown(".plan-title"), "Estimated plan", 30);
        let tree = s.wait_text(&shown(".plan-tree"), "Sort", 10);
        assert!(tree.contains("script_t"), "{tree}");
        // Measuring runs it and times each step.
        s.click_css(&shown(".plan-measure"));
        s.wait_text(&shown(".plan-title"), "Measured plan", 30);
        s.wait_text(&shown(".plan-tree thead"), "Time (ms)", 10);
        shot("12b-plan");
        // A statement that could write is never run to measure it: the estimate comes back.
        s.clear(&editor);
        s.keys(&editor, "DELETE FROM script_t");
        s.click_css(".toolbar .explain");
        s.wait_text(&shown(".plan-tree"), "ModifyTable", 30);
        s.click_css(&shown(".plan-measure"));
        s.wait_text(&shown(".plan-note"), "could change data", 30);
        assert_eq!(s.text(&s.wait(&shown(".plan-title"), 10)), "Estimated plan");
        // Running a statement shows its result rather than the plan, and the rows are all there.
        run(&s, "SELECT count(*) AS n FROM script_t");
        s.wait_text(&cell(1, 1), "2", 30);
        assert!(s.find(&shown(".plan")).is_none());
        s.click_css(&shown(".result-tabs .plan-tab"));
        s.wait(&shown(".plan"), 10);
        s.click(&s.wait_item(&shown(".result-tabs button"), "Result", 10));
        s.wait_text(&cell(1, 1), "2", 10);

        // A chart of the rows, in place of the grid: bars of the first column of numbers by
        // the column of text, then a second column beside the first, then lines.
        run(
            &s,
            "SELECT 'item ' || g AS name, g AS n, g * 1.5 AS amount FROM generate_series(1, 12) g",
        );
        s.wait_text(&cell(1, 1), "item 1", 30);
        s.click_css(&shown(".result-foot .chart-toggle"));
        let bars = |n: usize| {
            format!(
                "return document.querySelectorAll('.pane:not([hidden]) .chart-plot svg .bar').length === {n}"
            )
        };
        s.wait_script(&bars(12), 30);
        s.wait_script(
            "return document.querySelector('.pane:not([hidden]) .grid').hidden",
            10,
        );
        s.script(
            "const s = document.querySelectorAll('.pane:not([hidden]) .chart-value')[1]; \
             s.value = s.querySelector('option:last-child').value; \
             s.dispatchEvent(new Event('change', { bubbles: true }));",
        );
        s.wait_script(&bars(24), 30);
        s.wait_script(
            "return document.querySelector('.pane:not([hidden]) .chart-plot svg').textContent.includes('amount')",
            10,
        );
        s.click_css(&shown(".chart-bar .chart-line"));
        s.wait_script(
            "return document.querySelectorAll('.pane:not([hidden]) .chart-plot svg .line').length === 2",
            30,
        );
        // The arrow keys read each row's values.
        let plot = s.wait(&shown(".chart-plot"), 10);
        s.keys(&plot, &format!("{}{}", key::RIGHT, key::RIGHT));
        let tip = s.wait_text(&shown(".chart-tip"), "item 2", 10);
        assert!(tip.contains("3.0") && tip.contains("amount"), "{tip}");
        // The chart wears the theme's colours, the sheet behind it and the first column blue,
        // and the tooltip stands beside its row: the content security policy refuses style
        // attributes, which would leave the one black and the other in the corner.
        let paint = s.script(
            "const svg = document.querySelector('.pane:not([hidden]) .chart-plot svg'); \
             const tip = document.querySelector('.pane:not([hidden]) .chart-tip'); \
             return [getComputedStyle(svg.querySelector('.bg')).fill, \
               getComputedStyle(svg.querySelector('.line')).stroke, \
               tip.offsetLeft > 40 ? 'beside' : 'in the corner at ' + tip.offsetLeft].join(' | ');",
        );
        assert_eq!(
            paint.as_str(),
            Some("rgb(251, 249, 244) | rgb(37, 125, 224) | beside")
        );
        shot("12c-chart");
        // The grid comes back as it was.
        s.click_css(&shown(".result-foot .chart-toggle"));
        s.wait_text(&cell(1, 1), "item 1", 10);
        // A click on a cell shows its row in the row panel; this is also the project site's
        // picture of the window.
        s.click_css(".side-views .view-connections");
        s.wait_item(".tree .item", "Tables", 30);
        s.click(&s.wait(&cell(3, 2), 10));
        let row = s.wait_text(&shown(".row-panel"), "item 3", 10);
        assert!(row.contains("4.5"), "{row}");
        shot("site");

        // Completion: a table after FROM, then a column of the table the statement names.
        s.clear(&editor);
        s.keys(&editor, "SELECT * FROM smo");
        s.wait_text(".completions", "smoke", 30);
        shot("13-complete");
        s.keys(&editor, &key::ENTER.to_string());
        s.wait_text(".editor pre", "SELECT * FROM smoke", 10);
        s.keys(&editor, " WHERE na");
        s.wait_text(".completions", "name", 30);
        s.keys(&editor, &key::ENTER.to_string());
        s.wait_text(".editor pre", "SELECT * FROM smoke WHERE name", 10);
        assert!(s.find(".completions").is_none());

        // Ctrl+/ comments the line out and back in; Enter keeps the indentation; Tab and
        // Shift+Tab indent and outdent.
        s.keys(&editor, &format!("{}/{}", key::CONTROL, key::NULL));
        s.wait_text(".editor pre", "-- SELECT * FROM smoke WHERE name", 10);
        s.keys(&editor, &format!("{}/{}", key::CONTROL, key::NULL));
        s.wait_value(&editor, "SELECT * FROM smoke WHERE name", 10);
        s.clear(&editor);
        s.keys(
            &editor,
            &format!("SELECT{}{}a,{}b", key::ENTER, key::TAB, key::ENTER),
        );
        s.wait_value(&editor, "SELECT\n    a,\n    b", 10);
        // WebKitGTK names Shift+Tab "Unidentified"; only its code and key code say Tab.
        s.keys(&editor, &format!("{}{}{}", key::SHIFT, key::TAB, key::NULL));
        s.wait_value(&editor, "SELECT\n    a,\nb", 10);
        // F1 lists the shortcuts.
        s.keys(&editor, &key::F1.to_string());
        s.wait_text(".dialog.shortcuts", "Explain the statement", 10);
        s.click_css(".dialog.shortcuts .btn.primary");
        s.wait_script("return !document.querySelector('.dialog.shortcuts')", 10);

        // The command palette: Ctrl+K, a few letters of a table's name, Enter shows its rows.
        s.keys(&editor, &format!("{}k{}", key::CONTROL, key::NULL));
        let input = s.wait("#palette-input", 10);
        s.keys(&input, "scrt");
        s.wait_text(".palette-list li.on", "script_t", 30);
        shot("14-palette");
        s.keys(&input, &key::ENTER.to_string());
        assert!(s.find(".palette").is_none());
        s.wait_text(".tab-strip .etab.on", "script_t", 10);
        s.wait_text(&shown(".result-foot"), "2 rows", 30);
        s.click_css(".side-views .view-connections");

        // A production connection opens read-only, refuses writes until they are unlocked, and
        // then wants its name typed for a DELETE without WHERE.
        s.click_css(".nav-tools .nav-new");
        let uri = s.wait("#cf-uri", 10);
        s.keys(
            &uri,
            &format!("postgres://postgres:{PASSWORD}@{host}:{port}/treasury?sslmode=disable"),
        );
        let name = s.wait("#cf-name", 10);
        s.click(&name);
        s.keys(&name, "smoke-prod");
        let env = s.wait("#cf-env", 10);
        s.script_on(
            &env,
            "arguments[0].value = 'Production'; \
             arguments[0].dispatchEvent(new Event('change', { bubbles: true }))",
        );
        s.wait_text(".dialog", "Production connections open read-only", 10);
        s.click_css(".dialog button[type=submit]");
        s.wait_text(".toolbar .conn-picker", "smoke-prod", 30);
        s.wait(".toolbar .badge.ro", 30);
        shot("15-production");
        run(&s, "DELETE FROM smoke");
        s.wait_text(".dialog", "Unlock writes to run it", 30);
        shot("16-refused");
        s.click_css(".dialog .btn.primary");
        s.wait_text(".statusbar", "Writes unlocked for 15 minutes", 30);
        run(&s, "DELETE FROM smoke");
        s.wait_text(".dialog", "It changes 2 rows", 30);
        let typed = s.wait("#gd-name", 10);
        s.keys(&typed, "smoke-prod");
        s.wait_script(
            "return document.querySelector('.dialog .btn.primary').disabled === false",
            10,
        );
        shot("17-type-the-name");
        s.click_css(".dialog .btn.primary");
        s.wait_text(&shown(".grid .message"), "2 rows changed", 30);

        // Production connections keep no history unless their settings say so.
        s.click_css(".side-views .view-history");
        let history = s.wait_text(".list.history", "keeps no history", 10);
        assert!(history.contains("No statements have run"), "{history}");
        s.click_css(".side-views .view-connections");

        // An SSH tunnel set up in the form, to the database as the SSH host reaches it; the
        // host key is trusted when asked.
        s.click_css(".nav-tools .nav-new");
        let uri = s.wait("#cf-uri", 10);
        s.keys(
            &uri,
            &format!("postgres://postgres:{PASSWORD}@{pg_inside}:5432/treasury?sslmode=disable"),
        );
        let name = s.wait("#cf-name", 10);
        s.click(&name);
        s.keys(&name, "via-ssh");
        s.click_css("details.ssh > summary");
        s.click_css("#cf-ssh-on");
        s.keys(&s.wait("#cf-ssh-host", 10), &ssh_host);
        let p = s.wait("#cf-ssh-port", 10);
        s.script_on(
            &p,
            &format!(
                "arguments[0].value = '{ssh_port}'; \
                 arguments[0].dispatchEvent(new Event('input', {{ bubbles: true }}))"
            ),
        );
        s.keys(&s.wait("#cf-ssh-user", 10), "treasury");
        s.script_on(
            &s.wait("#cf-ssh-auth", 10),
            "arguments[0].value = 'Password'; \
             arguments[0].dispatchEvent(new Event('change', { bubbles: true }))",
        );
        s.keys(&s.wait("#cf-ssh-secret", 10), "tunnel-password");
        shot("18-ssh");
        // On a screen shorter than the form, the form scrolls between its title and its
        // buttons, so the buttons stay in view.
        s.script("document.querySelector('.dialog').style.maxHeight = '320px'");
        assert_eq!(
            s.script(
                "const d = document.querySelector('.dialog').getBoundingClientRect(); \
                 const b = document.querySelector('.dialog button[type=submit]').getBoundingClientRect(); \
                 const body = document.querySelector('.dialog .body'); \
                 return [b.top >= d.top && b.bottom <= d.bottom && d.bottom <= window.innerHeight, \
                         body.scrollHeight > body.clientHeight]"
            ),
            serde_json::json!([true, true])
        );
        s.script("document.querySelector('.dialog').style.maxHeight = ''");
        s.click_css(".dialog button[type=submit]");
        s.wait_text(".dialog", "Unknown SSH host", 30);
        s.click_css(".dialog .btn.primary");
        s.wait_text(".toolbar .conn-picker", "via-ssh", 30);
        s.wait_text(".statusbar", "PostgreSQL", 60);
        run(&s, "SELECT inet_server_addr() AS server");
        s.wait_text(&shown(".result-foot"), "1 row", 30);

        // The open connection is marked in the list, and its tree is under it.
        let active = s.wait_text(".list .item.active", "via-ssh", 10);
        assert!(active.contains("Connected"), "{active}");
        s.wait(".list .item.active .link-open", 10);

        // A connection that cannot be opened says why, where the work is, with what to do next.
        s.click_css(".nav-tools .nav-new");
        s.keys(
            &s.wait("#cf-uri", 10),
            &format!("postgres://postgres:{PASSWORD}@127.0.0.1:1/treasury?sslmode=disable"),
        );
        let name = s.wait("#cf-name", 10);
        s.click(&name);
        s.keys(&name, "nowhere");
        s.click_css(".dialog button[type=submit]");
        let banner = s.wait_text(".conn-banner.failed", "Could not connect to nowhere.", 60);
        assert!(banner.contains("127.0.0.1:1"), "{banner}");
        s.wait_text(".list .conn-state.failed", "Could not connect", 10);
        s.wait(".list .item.active .link-failed", 10);
        assert_eq!(
            s.script("return document.querySelector('.editor-tools .run').disabled"),
            serde_json::json!(true)
        );
        shot("19-failed");
        // Trying again tries again, and fails the same way.
        s.click_css(".conn-banner .retry");
        s.wait_text(".conn-banner.failed", "Could not connect to nowhere.", 60);
        // "Edit connection" opens its form; deleting it there takes it off the list.
        s.click_css(".conn-banner .btn:not(.primary)");
        s.wait_text(".dialog header", "Edit connection", 10);
        s.click_css(".dialog .delete-connection");
        s.click_css(".dialog .confirm-delete");
        s.wait_script(
            "return ![...document.querySelectorAll('.list > .item')].some(e => e.innerText.includes('nowhere'))",
            10,
        );
        // With connections saved, the first screen says where to start.
        s.wait_text(".home h1", "Open a connection", 10);
        // Collapse folds every connection; a click opens one again with its tree.
        s.click_css(".nav-tools .nav-collapse");
        assert!(s.find(".navigator .tree").is_none());
        s.click(&s.wait_item(".navigator > .item", "smoke-prod", 10));
        s.wait_item(".navigator .tree .item", "public", 30);

        // The server overview: the light figures at once, storage and statistics when asked.
        s.script_on(
            &s.wait_item(".navigator > .item", "smoke-prod", 10),
            "arguments[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 80, clientY: 200 }))",
        );
        s.click_css(".context-menu .m-overview");
        // Each group of figures is a list of its own; the body holds them all.
        let overview = s.wait_text(".dialog.overview .body", "Connections", 30);
        assert!(overview.contains("Version"), "{overview}");
        s.wait_text(".dialog.overview header", "Server overview: smoke-prod", 10);
        let more = s.wait(".dialog.overview .ov-more", 10);
        assert_eq!(s.text(&more).trim(), "Read storage and statistics");
        s.click(&more);
        s.wait_text(".dialog.overview", "Largest tables", 60);
        shot("18b-overview");
        s.click_css(".dialog.overview footer .btn.primary");
        s.wait_script("return !document.querySelector('.dialog.overview')", 10);

        // Disconnecting with changes waiting for Commit asks what becomes of them.
        s.click(&s.wait_item(".tab-strip .etab-title", "via-ssh / Query 1", 10));
        s.wait_text(".toolbar .conn-picker", "via-ssh", 30);
        s.click_css(".toolbar .tx-mode");
        s.wait_text(".toolbar .tx-mode", "Manual commit", 10);
        run(&s, "CREATE TABLE tx_probe (id int)");
        s.wait_text(".toolbar .tx-count", "1 statement to commit", 30);
        s.script_on(
            &s.wait_item(".navigator > .item", "via-ssh", 10),
            "arguments[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 80, clientY: 200 }))",
        );
        s.click_css(".context-menu .m-disconnect");
        s.wait_text(".dialog header", "Changes wait for Commit", 10);
        s.wait_text(".dialog .tx-pending", "via-ssh: 1 statement", 10);
        shot("18c-end-transaction");
        s.click_css(".dialog .end-rollback");
        s.wait_script("return !document.querySelector('.dialog')", 10);
        s.wait_script(
            "const e = [...document.querySelectorAll('.navigator > .item')].find(e => e.innerText.includes('via-ssh')); \
             return e && !e.innerText.includes('Connected')",
            30,
        );

        // Deleting a connection asks first; the right-click menu edits it.
        s.script_on(
            &s.wait_item(".navigator > .item", "via-ssh", 10),
            "arguments[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 80, clientY: 200 }))",
        );
        s.click_css(".context-menu .m-edit");
        s.wait_text(".dialog header", "Edit connection", 10);
        s.click_css(".dialog .delete-connection");
        s.wait_text(".dialog", "cannot be undone", 10);
        s.click_css(".dialog .confirm-delete");
        s.wait_script(
            "return ![...document.querySelectorAll('.list > .item')].some(e => e.innerText.includes('via-ssh'))",
            10,
        );
        // Redis: commands one per line, and keys grouped by ":" in the tree.
        s.click_css(".nav-tools .nav-new");
        s.keys(
            &s.wait("#cf-uri", 10),
            &format!("redis://default:{PASSWORD}@{redis_host}:{redis_port}/0"),
        );
        let name = s.wait("#cf-name", 10);
        s.click(&name);
        s.keys(&name, "cache");
        s.click_css(".dialog button[type=submit]");
        s.wait_text(".toolbar .conn-picker", "cache", 30);
        s.wait_text(".statusbar", "Redis 7.4", 60);
        let editor = s.wait(".editor textarea", 10);
        s.script_on(
            &editor,
            "arguments[0].value = 'HSET user:1 name ada lang rust\\nHGETALL user:1'; \
             arguments[0].dispatchEvent(new Event('input', { bubbles: true }))",
        );
        s.click_css(".toolbar .run-all");
        s.wait_text(".statusbar", "Ran all 2 statements.", 30);
        let tabs = s.wait_text(&shown(".result-tabs"), "2 · Result", 30);
        assert!(tabs.contains("1 · 2 rows changed"), "{tabs}");
        s.wait_text(&shown(".grid table"), "ada", 30);
        s.click(&s.wait_item(".tree .item", "db0", 30));
        s.click(&s.wait_item(".tree .item", "user:", 30));
        let key = s.wait_item(".tree .item", "hash", 30);
        shot("19-redis");
        s.double_click(&key);
        s.wait_text(".tab-strip .etab.on", "user:1", 10);
        s.wait_text(".editor pre", "HGETALL user:1", 10);
        s.wait_text(&shown(".grid table"), "rust", 30);

        // A hash's value edited in the grid becomes HSET, read before it runs.
        s.double_click(&s.wait_item(&shown(".grid td"), "rust", 10));
        let input = s.wait(".cell-input", 10);
        s.script_on(
            &input,
            "arguments[0].value = 'go'; \
             arguments[0].dispatchEvent(new Event('input', { bubbles: true }))",
        );
        s.keys(&input, &key::ENTER.to_string());
        s.click_css(&shown(".result-foot .btn.primary"));
        s.wait_text(".dialog .statements", "HSET user:1 lang go", 30);
        s.click_css(".dialog .btn.primary");
        s.wait_text(".statusbar", "Saved. 1 row changed.", 30);
        s.wait_text(&shown(".grid table"), "go", 30);

        // The key's expiry is shown beside its rows, and changes with them.
        s.wait_text(&shown(".result-foot .expiry"), "Expires: never", 30);
        s.click_css(&shown(".result-foot .expiry"));
        s.script_on(
            &s.wait(".expiry-amount", 10),
            "arguments[0].value = '2'; \
             arguments[0].dispatchEvent(new Event('input', { bubbles: true }))",
        );
        s.script_on(
            &s.wait(".expiry-unit", 10),
            "arguments[0].value = '3600'; \
             arguments[0].dispatchEvent(new Event('change', { bubbles: true }))",
        );
        s.click_css(".expiry-edit .expiry-set");
        s.wait_text(
            &shown(".result-foot .expiry"),
            "Expires in 2 h (unsaved)",
            10,
        );
        s.click_css(&shown(".result-foot .btn.primary"));
        s.wait_text(".dialog .statements", "EXPIRE user:1 7200", 30);
        s.click_css(".dialog .btn.primary");
        s.wait_text(".statusbar", "Saved. The key's expiry changed.", 30);
        // Read again after the save: 7,200 seconds or just under, depending on the clock.
        s.wait_script(
            "const b = document.querySelector('.pane:not([hidden]) .result-foot .expiry'); \
             return !!b && /^Expires in (2 h|1 h 59 min)$/.test(b.textContent.trim())",
            30,
        );
        shot("19b-redis-expiry");

        // A cluster is set up by its nodes, and the form keeps them.
        s.click_css(".nav-tools .nav-new");
        let change = |css: &str, value: &str| {
            s.script_on(
                &s.wait(css, 10),
                &format!(
                    "arguments[0].value = '{value}'; \
                     arguments[0].dispatchEvent(new Event('change', {{ bubbles: true }}))"
                ),
            );
        };
        change("#cf-engine", "Redis");
        change("#cf-topology", "A cluster");
        s.keys(&s.wait("#cf-sentinels", 10), "node-a:7000, node-b:7001");
        let name = s.wait("#cf-name", 10);
        s.click(&name);
        s.keys(&name, "grid-cluster");
        s.click(&s.wait_item(".dialog footer .btn", "Save", 10));
        s.script_on(
            &s.wait_item(".navigator > .item", "grid-cluster", 10),
            "arguments[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 80, clientY: 200 }))",
        );
        s.click_css(".context-menu .m-edit");
        s.wait("#cf-sentinels", 10);
        assert_eq!(
            s.script(
                "return [document.querySelector('#cf-topology').value, \
                 document.querySelector('#cf-sentinels').value]"
            ),
            serde_json::json!(["A cluster", "node-a:7000, node-b:7001"])
        );
        s.click_css(".dialog .delete-connection");
        s.click_css(".dialog .confirm-delete");
        s.wait_script(
            "return ![...document.querySelectorAll('.list > .item')].some(e => e.innerText.includes('grid-cluster'))",
            10,
        );

        s.click(&s.wait_item(".list > .item", "smoke-prod", 10));
        s.wait_text(".toolbar .conn-picker", "smoke-prod", 30);
        // The connection picker moves a SQL tab, with its text, to another connection; once the
        // strip holds several connections' tabs, each says whose it is.
        s.click_css(".tab-strip .etab-new");
        let editor = s.wait(".editor textarea", 10);
        s.wait_value(&editor, "", 10);
        s.keys(&editor, "SELECT 'moved' AS note");
        s.click_css(".toolbar .conn-picker");
        let filter = s.wait(".picker-filter", 10);
        s.keys(&filter, "smo");
        s.wait_text(".picker-list", "smoke-prod", 10);
        shot("19c-connection-picker");
        let only_smoke = "return [...document.querySelectorAll('.picker-list li')]\
             .find(li => li.querySelector('.label').innerText === 'smoke')";
        s.wait_script(&format!("{only_smoke} !== undefined"), 10);
        s.script(&format!(
            "{only_smoke}.dispatchEvent(new MouseEvent('mousedown', {{ bubbles: true }}))"
        ));
        s.wait_script(
            "return document.querySelector('.toolbar .conn-picker .picker-label').innerText === 'smoke'",
            30,
        );
        s.wait_text(".tab-strip .etab.on", "smoke / Query", 10);
        s.wait_text(".editor pre", "SELECT 'moved'", 10);
        s.click_css(".editor-tools .run");
        s.wait_text(&shown(".grid table"), "moved", 30);
        s.click(&s.wait_item(".tab-strip .etab-title", "smoke-prod / Query 1", 10));
        s.wait_text(".toolbar .conn-picker", "smoke-prod", 30);

        // Settings switches the theme.
        // The sidebar keeps the width it is dragged to.
        s.script_on(
            &s.wait(".side-resize", 10),
            "arguments[0].dispatchEvent(new MouseEvent('mousedown', { bubbles: true, clientX: 300 })); \
             window.dispatchEvent(new MouseEvent('mousemove', { clientX: 360 })); \
             window.dispatchEvent(new MouseEvent('mouseup', { clientX: 360 }))",
        );
        s.wait_script(
            "return document.querySelector('.app').style.getPropertyValue('--side') === '360px'",
            10,
        );
        let wide = s.script("return window.innerWidth").as_f64().unwrap();
        s.click_css(".main-toolbar .settings");
        let theme = s.wait("#st-theme", 10);
        // The check for a new version can be turned off, and stays off.
        s.click_css("#st-update");
        let pick = |css: &str, value: &str| {
            s.script_on(
                &s.wait(css, 10),
                &format!(
                    "arguments[0].value = '{value}'; \
                     arguments[0].dispatchEvent(new Event('change', {{ bubbles: true }}))"
                ),
            );
        };
        s.script_on(
            &theme,
            "arguments[0].value = 'dark'; \
             arguments[0].dispatchEvent(new Event('change', { bubbles: true }))",
        );
        // Compact rows pack the lists and the grid.
        pick("#st-density", "compact");
        s.click_css(".dialog .btn.primary");
        s.wait_script(
            "return document.documentElement.dataset.theme === 'dark'",
            10,
        );
        s.wait_script(
            "return document.documentElement.dataset.density === 'compact' \
             && document.querySelector('.tree .item').getBoundingClientRect().height === 20",
            10,
        );
        // Controls take the theme's colours too, not the system's white.
        s.wait_script(
            "return getComputedStyle(document.querySelector('#nav-filter')).backgroundColor \
             !== 'rgb(255, 255, 255)'",
            10,
        );
        s.wait_text(&shown(".result-tabs"), "2 rows changed", 10);
        // However many tabs the strip holds, the window never scrolls sideways, and each tab
        // keeps a readable width and names its connection: the tabs of a deleted one went
        // with it.
        s.wait_script(
            "return document.scrollingElement.scrollLeft === 0 \
             && document.querySelector('.app').scrollLeft === 0 \
             && document.querySelector('.sidebar').getBoundingClientRect().left === 0 \
             && [...document.querySelectorAll('.tab-strip .etab')].every(e => e.querySelector('.etab-conn') \
                    && e.getBoundingClientRect().width >= 96)",
            5,
        );
        // The strip scrolls instead, with the tab shown in sight.
        s.wait_script(
            "const strip = document.querySelector('.tab-scroll').getBoundingClientRect(); \
             const on = document.querySelector('.tab-strip .etab.on').getBoundingClientRect(); \
             return on.left >= strip.left && on.right <= strip.right",
            5,
        );
        shot("20-dark");
        // The list beside the strip names every open tab, found by its name or its
        // connection's.
        s.click_css(".tab-strip .etab-list");
        let filter = s.wait(".tab-list .picker-filter", 10);
        s.keys(&filter, "second");
        s.wait_text(".tab-list .picker-list", "Second tab", 10);
        shot("20a-tab-list");
        s.keys(&filter, &key::ENTER.to_string());
        s.wait_text(".tab-strip .etab.on", "Second tab", 10);
        s.click_css(".tab-strip .etab-list");
        let filter = s.wait(".tab-list .picker-filter", 10);
        s.keys(&filter, "prod");
        s.keys(&filter, &key::ENTER.to_string());
        s.wait_text(".tab-strip .etab.on", "smoke-prod / Query 1", 10);
        s.click_css(".main-toolbar .settings");
        s.wait("#st-theme", 10);
        // "Check now" asks again whenever you like, says what it found and offers the update,
        // which shows in the status bar again although "Not now" put it away at start.
        s.click_css(".dialog .check-now");
        s.wait_text(".dialog .update-check", "Treasury 99.0.0 is available.", 30);
        s.wait(".dialog .update-check .install", 10);
        s.wait_text(".statusbar .update", "Treasury 99.0.0 is available", 10);
        shot("21-settings");
        // About names the version, the author and the license.
        s.click_css(".dialog footer .about");
        let about = s.wait_text(".dialog.about", "Sepehr Mohseni", 10);
        assert!(about.contains("MIT or Apache-2.0"), "{about}");
        assert!(
            about.contains("Copyright (c) 2026 Sepehr Mohseni"),
            "{about}"
        );
        s.wait_script(
            "return /^\\d+\\.\\d+\\.\\d+/.test(document.querySelector('.about-name .version').innerText)",
            10,
        );
        shot("21b-about");
        s.click_css(".dialog.about footer .btn.primary");
        s.wait_script("return !document.querySelector('.dialog.about')", 10);
        // Size draws the whole window larger. WebDriver's clicks miss on a zoomed page, so
        // while it is on, the test clicks through scripts.
        s.click_css(".main-toolbar .settings");
        // Settings has read what is stored once the update check, read last, shows as off.
        s.wait_script(
            "return document.querySelector('#st-update')?.checked === false",
            10,
        );
        pick("#st-zoom", "125");
        s.click_css(".dialog .btn.primary");
        s.wait_script(&format!("return window.innerWidth < {wide} * 0.9"), 10);
        let press = |css: &str| {
            s.script_on(&s.wait(css, 10), "arguments[0].click()");
        };
        press(".main-toolbar .settings");
        s.wait("#st-system", 10);
        press(".dialog footer .btn:not(.primary):not(.about)");
        s.wait_script("return !document.querySelector('#st-system')", 10);

        // After a restart: the password came back from the keychain, and the tabs with their
        // text, the saved query and the draft among them.
        // Nothing in the interface failed along the way.
        assert_eq!(
            s.script("return window.__startupErrors"),
            serde_json::json!([])
        );
        drop(s);
        assert!(saved_connection(&data), "the connection was not saved");
        let s = driver.session(&app);
        // Connections are saved, so the first screen points at the list.
        s.wait_text(".home h1", "Open a connection", 60);
        assert!(
            !s.page_text().contains("kept only until Treasury quits"),
            "the app found no keychain"
        );
        // The size came back with the window; it is set back to 100% before the test clicks
        // again.
        s.wait_script(&format!("return window.innerWidth < {wide} * 0.9"), 10);
        s.script_on(
            &s.wait(".main-toolbar .settings", 10),
            "arguments[0].click()",
        );
        s.wait_script(
            "return document.querySelector('#st-update')?.checked === false \
             && document.querySelector('#st-zoom').value === '125'",
            10,
        );
        s.script_on(
            &s.wait("#st-zoom", 10),
            "arguments[0].value = '100'; \
             arguments[0].dispatchEvent(new Event('change', { bubbles: true }))",
        );
        s.script_on(&s.wait(".dialog .btn.primary", 10), "arguments[0].click()");
        s.wait_script(&format!("return window.innerWidth >= {wide}"), 10);
        s.click(&s.wait_item(".list > .item", "smoke", 30));
        s.wait_text(".statusbar", "PostgreSQL", 60);
        let strip = s.wait_text(".tab-strip", "Second tab", 30);
        for title in ["Query 1", "Query 2", "Query 3", "script_t"] {
            assert!(strip.contains(title), "{strip}");
        }
        // A table's editor holds no work of its own, so it is not brought back.
        assert_eq!(
            s.script("return document.querySelectorAll('.tab-strip .etab.object').length"),
            serde_json::json!(0),
            "{strip}"
        );
        s.click(&s.wait_item(".tab-strip .etab-title", "smoke / Query 2", 10));
        s.wait_text(".editor pre", "SELECT 'draft'", 10);
        run(&s, "SELECT count(*) AS n FROM smoke");
        s.wait_text(&shown(".result-foot"), "1 row", 30);
        // Settings came back: the row panel is open, the sidebar as wide as it was left, and
        // the check for a new version off, so the newer version is not offered at start.
        s.wait(&shown(".row-panel"), 10);
        assert_eq!(
            s.script("return document.querySelector('.app').style.getPropertyValue('--side')"),
            serde_json::json!("360px")
        );
        s.wait_script(
            "return document.documentElement.dataset.density === 'compact'",
            10,
        );
        s.click_css(".main-toolbar .settings");
        s.wait("#st-theme", 10);
        s.wait_script(
            "return document.querySelector('#st-update').checked === false \
             && document.querySelector('#st-zoom').value === '100'",
            10,
        );
        assert!(s.find(".statusbar .update").is_none());
        s.click_css(".dialog footer .btn:not(.primary):not(.about)");

        // The history kept from before the restart, and clearing it.
        s.click_css(".side-views .view-history");
        s.wait_text(".list.history", "SELECT 'second tab' AS note", 10);
        s.click_css(".list.history .clear-history");
        s.wait_text(".dialog", "cannot be undone", 10);
        s.click_css(".dialog .btn.danger");
        s.wait_text(".statusbar", "Cleared the history of \"smoke\"", 10);
        s.wait_text(".list.history", "No statements have run", 10);
        assert_eq!(
            s.script("return window.__startupErrors"),
            serde_json::json!([])
        );
        drop(s);
        drop(driver);
    }

    /// Serves an update feed announcing version 99.0.0 on a local port, and returns its URL.
    fn serve_feed() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!(
            "http://127.0.0.1:{}/latest.json",
            listener.local_addr().unwrap().port()
        );
        let platform = |p: &str| {
            format!(
                "\"{p}\": {{ \"signature\": \"unused\", \
                 \"url\": \"http://127.0.0.1:9/treasury.AppImage\" }}"
            )
        };
        let body = format!(
            "{{ \"version\": \"99.0.0\", \"notes\": \"A test release.\", \
             \"pub_date\": \"2026-11-26T00:00:00Z\", \"platforms\": {{ {}, {} }} }}",
            platform("linux-x86_64"),
            platform("linux-aarch64")
        );
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    /// `css` inside the result pane of the tab shown; the other tabs keep theirs, hidden.
    fn shown(css: &str) -> String {
        format!(".pane:not([hidden]) {css}")
    }

    /// The grid cell at `row` (from 1) and `column` (from 1, after the row number) of the tab
    /// shown. The first body row is the spacer above the rows in view.
    fn cell(row: usize, column: usize) -> String {
        shown(&format!(
            ".grid tbody tr:nth-child({}) td:nth-child({})",
            row + 1,
            column + 1
        ))
    }

    /// How many tabs the strip shows.
    fn tab_count(s: &Session) -> u64 {
        s.script("return document.querySelectorAll('.tab-strip .etab').length")
            .as_u64()
            .unwrap()
    }

    /// Whether the app's database under `data` holds a connection.
    fn saved_connection(data: &Path) -> bool {
        let dir = data.join("io.github.sepehrmohseni.treasury");
        std::fs::metadata(dir.join("treasury.db")).is_ok_and(|m| m.len() > 0)
    }
}
