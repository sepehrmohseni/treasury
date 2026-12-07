//! The Treasury interface. It shows what the app's runtime decides and sends the user's actions
//! back; every rule (guardrails, formatting, parsing) runs in Rust, most of it on the app side.

#![forbid(unsafe_code)]

mod actions;
mod app;
mod chart;
mod complete;
mod dialogs;
mod editor;
mod export;
mod generate;
mod grid;
mod history;
mod home;
mod icons;
mod import_rows;
mod ipc;
mod menubar;
mod navigator;
mod objects;
mod overview;
mod palette;
mod pickers;
mod plan;
mod shortcuts;
mod sidebar;
mod state;
mod tabs;
mod textedit;
mod toolbar;
mod tx;
mod value;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
