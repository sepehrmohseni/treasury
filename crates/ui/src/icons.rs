//! The interface's icons: Lucide's SVG files, bundled as they ship (ISC licence, in
//! `icons/LICENSE`). They draw in the text colour, so a button's state colours its icon too.

use leptos::prelude::*;
use treasury_core::schema::ObjectKind;

/// An icon, named for what it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    ArrowUpRight,
    Ban,
    Bookmark,
    Box,
    Boxes,
    Braces,
    CalendarClock,
    ChartColumn,
    Check,
    ChevronDown,
    ChevronRight,
    ChevronsDownUp,
    Columns,
    Copy,
    Database,
    Download,
    Eye,
    FastForward,
    FileCode,
    FilePlus,
    FileText,
    Folder,
    Funnel,
    HardDrive,
    History,
    Info,
    KeyRound,
    Layers,
    Link,
    ListEnd,
    ListOrdered,
    ListTree,
    Lock,
    LockOpen,
    Package,
    PanelRight,
    Play,
    Plug,
    Plus,
    Puzzle,
    Refresh,
    ScanSearch,
    ScrollText,
    Save,
    Search,
    Server,
    Settings,
    Square,
    SquareFunction,
    SquareTerminal,
    Table,
    TextAlignStart,
    Trash,
    Type,
    Undo,
    Unplug,
    Upload,
    Warehouse,
    X,
    Zap,
}

impl Icon {
    /// The SVG file.
    fn svg(self) -> &'static str {
        match self {
            Icon::ArrowUpRight => include_str!("../icons/arrow-up-right.svg"),
            Icon::Ban => include_str!("../icons/ban.svg"),
            Icon::Bookmark => include_str!("../icons/bookmark.svg"),
            Icon::Box => include_str!("../icons/box.svg"),
            Icon::Boxes => include_str!("../icons/boxes.svg"),
            Icon::Braces => include_str!("../icons/braces.svg"),
            Icon::CalendarClock => include_str!("../icons/calendar-clock.svg"),
            Icon::ChartColumn => include_str!("../icons/chart-column.svg"),
            Icon::Check => include_str!("../icons/check.svg"),
            Icon::ChevronDown => include_str!("../icons/chevron-down.svg"),
            Icon::ChevronRight => include_str!("../icons/chevron-right.svg"),
            Icon::ChevronsDownUp => include_str!("../icons/chevrons-down-up.svg"),
            Icon::Columns => include_str!("../icons/columns-3.svg"),
            Icon::Copy => include_str!("../icons/copy.svg"),
            Icon::Database => include_str!("../icons/database.svg"),
            Icon::Download => include_str!("../icons/download.svg"),
            Icon::Eye => include_str!("../icons/eye.svg"),
            Icon::FastForward => include_str!("../icons/fast-forward.svg"),
            Icon::FileCode => include_str!("../icons/file-code.svg"),
            Icon::FilePlus => include_str!("../icons/file-plus.svg"),
            Icon::FileText => include_str!("../icons/file-text.svg"),
            Icon::Folder => include_str!("../icons/folder.svg"),
            Icon::Funnel => include_str!("../icons/funnel.svg"),
            Icon::HardDrive => include_str!("../icons/hard-drive.svg"),
            Icon::History => include_str!("../icons/history.svg"),
            Icon::Info => include_str!("../icons/info.svg"),
            Icon::KeyRound => include_str!("../icons/key-round.svg"),
            Icon::Layers => include_str!("../icons/layers.svg"),
            Icon::Link => include_str!("../icons/link.svg"),
            Icon::ListEnd => include_str!("../icons/list-end.svg"),
            Icon::ListOrdered => include_str!("../icons/list-ordered.svg"),
            Icon::ListTree => include_str!("../icons/list-tree.svg"),
            Icon::Lock => include_str!("../icons/lock.svg"),
            Icon::LockOpen => include_str!("../icons/lock-open.svg"),
            Icon::Package => include_str!("../icons/package.svg"),
            Icon::PanelRight => include_str!("../icons/panel-right.svg"),
            Icon::Play => include_str!("../icons/play.svg"),
            Icon::Plug => include_str!("../icons/plug.svg"),
            Icon::Plus => include_str!("../icons/plus.svg"),
            Icon::Puzzle => include_str!("../icons/puzzle.svg"),
            Icon::Refresh => include_str!("../icons/refresh-cw.svg"),
            Icon::ScanSearch => include_str!("../icons/scan-search.svg"),
            Icon::ScrollText => include_str!("../icons/scroll-text.svg"),
            Icon::Save => include_str!("../icons/save.svg"),
            Icon::Search => include_str!("../icons/search.svg"),
            Icon::Server => include_str!("../icons/server.svg"),
            Icon::Settings => include_str!("../icons/settings.svg"),
            Icon::Square => include_str!("../icons/square.svg"),
            Icon::SquareFunction => include_str!("../icons/square-function.svg"),
            Icon::SquareTerminal => include_str!("../icons/square-terminal.svg"),
            Icon::Table => include_str!("../icons/table.svg"),
            Icon::TextAlignStart => include_str!("../icons/text-align-start.svg"),
            Icon::Trash => include_str!("../icons/trash-2.svg"),
            Icon::Type => include_str!("../icons/type.svg"),
            Icon::Undo => include_str!("../icons/undo-2.svg"),
            Icon::Unplug => include_str!("../icons/unplug.svg"),
            Icon::Upload => include_str!("../icons/upload.svg"),
            Icon::Warehouse => include_str!("../icons/warehouse.svg"),
            Icon::X => include_str!("../icons/x.svg"),
            Icon::Zap => include_str!("../icons/zap.svg"),
        }
    }

    /// The icon of objects of `kind` in the navigator, the tab strip and the object editor.
    pub fn of(kind: ObjectKind) -> Icon {
        match kind {
            ObjectKind::Group | ObjectKind::KeyPrefix => Icon::Folder,
            ObjectKind::Database => Icon::Database,
            ObjectKind::Catalog | ObjectKind::Keyspace => Icon::Boxes,
            ObjectKind::Schema => Icon::ListTree,
            ObjectKind::Table => Icon::Table,
            ObjectKind::View => Icon::Eye,
            ObjectKind::MaterializedView => Icon::Layers,
            ObjectKind::Function => Icon::SquareFunction,
            ObjectKind::Procedure => Icon::SquareTerminal,
            ObjectKind::Package => Icon::Package,
            ObjectKind::Sequence => Icon::ListOrdered,
            ObjectKind::Synonym => Icon::Link,
            ObjectKind::Type => Icon::Type,
            ObjectKind::Extension => Icon::Puzzle,
            ObjectKind::Index => Icon::Search,
            ObjectKind::Constraint | ObjectKind::Key => Icon::KeyRound,
            ObjectKind::Trigger => Icon::Zap,
            ObjectKind::Event => Icon::CalendarClock,
            ObjectKind::Column => Icon::Columns,
            ObjectKind::Collection => Icon::Braces,
            ObjectKind::Stage => Icon::Box,
            ObjectKind::Warehouse => Icon::Warehouse,
            ObjectKind::Volume => Icon::HardDrive,
        }
    }
}

/// Icon `i`, 16 px, hidden from screen readers: the control around it carries the name.
pub fn icon(i: Icon) -> impl IntoView {
    view! { <span class="icon" aria-hidden="true" inner_html=i.svg()></span> }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_an_svg_that_draws_with_the_text_colour() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/icons");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "svg") {
                continue;
            }
            let svg = std::fs::read_to_string(&path).unwrap();
            assert!(svg.contains("<svg"), "{path:?}");
            assert!(svg.contains("stroke=\"currentColor\""), "{path:?}");
            // The content security policy refuses style attributes.
            assert!(!svg.contains("style="), "{path:?}");
            seen += 1;
        }
        assert!(seen > 0);
        assert!(Icon::Database.svg().contains("lucide-database"));
    }
}
