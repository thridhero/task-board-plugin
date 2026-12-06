//! The board lives in the project: `<root>/.openidea/open-task/board.json`.
//!
//! The plugin's own storage keeps the board of a window without a project, and
//! the legacy global board the first project imports once. A project file is
//! what survives a plugin uninstall; `project.write` is required.

use openidea_plugin::host::{self, Project};
use openidea_plugin::{Error, LogLevel};

use crate::model::Board;

/// The project-relative file the board is kept in. `project.write` creates the
/// missing `.openidea/open-task/` directories, like the IDE's own project files.
pub const PROJECT_FILE: &str = ".openidea/open-task/board.json";
/// The plugin-storage key of the global board (legacy, and no-project windows).
pub const KEY: &str = "board";
/// Set once the legacy global board has been copied into a project.
pub const MIGRATED: &str = "board-migrated";

/// Reads the board of `project`, or the global board when there is none.
///
/// A project without a board file imports the legacy global board once; after
/// that the project file is the authority and the global copy is removed.
/// Only a board-open action calls this (the `open` / `new-task` commands and an
/// event from the board view): background checks and page-independent commands
/// use [`peek`], so a scheduled tick never moves the old board.
pub fn load(project: Option<&Project>) -> Board {
    match project {
        Some(project) => load_project(project),
        None => load_global(),
    }
}

/// Writes the board into `project`, or into plugin storage when there is none.
pub fn save(project: Option<&Project>, board: &Board) -> Result<(), Error> {
    let json = serde_json::to_string(board).map_err(|error| Error::Failed(error.to_string()))?;
    match project {
        Some(project) => project.write_file(PROJECT_FILE, &json),
        None => host::storage::set(KEY, &json),
    }
}

/// The board currently on disk for `project`, without importing the legacy one.
/// Status and reminders use it so a background tick cannot move the old board.
pub fn peek(project: Option<&Project>) -> Board {
    match project {
        Some(project) => match project.read_file(PROJECT_FILE) {
            Ok(json) => parse(&json, PROJECT_FILE),
            Err(Error::NotFound(_)) => Board::new(),
            Err(error) => {
                host::log(LogLevel::Warn, &format!("open-task: could not read {PROJECT_FILE}: {error}"));
                Board::new()
            }
        },
        None => load_global(),
    }
}

fn load_project(project: &Project) -> Board {
    match project.read_file(PROJECT_FILE) {
        Ok(json) => parse(&json, PROJECT_FILE),
        Err(Error::NotFound(_)) => import_legacy(project),
        Err(error) => {
            host::log(LogLevel::Warn, &format!("open-task: could not read {PROJECT_FILE}: {error}"));
            Board::new()
        }
    }
}

fn load_global() -> Board {
    match host::storage::get(KEY) {
        Ok(Some(json)) => parse(&json, KEY),
        Ok(None) => Board::new(),
        Err(error) => {
            host::log(LogLevel::Warn, &format!("open-task: could not read the board: {error}"));
            Board::new()
        }
    }
}

/// Copies the old global board into `project` the first time a project opens
/// without one, then removes the global copy so the next project starts empty.
fn import_legacy(project: &Project) -> Board {
    if matches!(host::storage::get(MIGRATED), Ok(Some(_))) {
        return Board::new();
    }
    let Some(json) = host::storage::get(KEY).ok().flatten() else { return Board::new() };
    let Some(board) = decode(&json, KEY) else { return Board::new() };
    match project.write_file(PROJECT_FILE, &json) {
        Ok(()) => {
            let _ = host::storage::set(MIGRATED, "1");
            let _ = host::storage::delete(KEY);
            host::log(LogLevel::Info, "open-task: moved the old board into this project");
            board
        }
        Err(error) => {
            // Show the old board rather than pretending it is gone; the next
            // save still reports the real write failure.
            host::log(LogLevel::Warn, &format!("open-task: could not move the old board into the project: {error}"));
            board
        }
    }
}

fn parse(json: &str, source: &str) -> Board {
    decode(json, source).unwrap_or_else(Board::new)
}

fn decode(json: &str, source: &str) -> Option<Board> {
    match serde_json::from_str::<Board>(json) {
        Ok(mut board) => {
            board.repair();
            Some(board)
        }
        Err(error) => {
            host::log(LogLevel::Warn, &format!("open-task: {source} is not readable, starting empty: {error}"));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Status, TaskFields};
    use openidea_plugin::mock::MockHost;

    fn project_host() -> MockHost {
        MockHost::install().with_capabilities(&["storage", "project.read", "project.write"])
    }

    #[test]
    fn an_empty_storage_yields_an_empty_board() {
        let _host = MockHost::install();
        let board = load(None);
        assert!(board.tasks.is_empty());
        assert_eq!(board.version, 3);
    }

    #[test]
    fn a_saved_global_board_reads_back_with_everything_the_page_set() {
        let host = MockHost::install();
        let mut board = Board::new();
        let mut fields = TaskFields { title: "Write the notes".into(), ..TaskFields::default() };
        fields.details = "two paragraphs".into();
        fields.status = Some(Status::Doing);
        fields.execute_at = Some(1_760_000_000_000);
        let id = board.create(1_760_000_000_000, fields).unwrap();
        save(None, &board).unwrap();
        assert_eq!(host.storage().len(), 1, "one key holds the global board");

        let read = load(None);
        assert_eq!(read.task(&id), board.task(&id));
    }

    #[test]
    fn a_saved_project_board_reads_back_from_the_project_file() {
        let host = project_host();
        let project = host.invocation().project().expect("mock project");
        let mut board = Board::new();
        let id = board
            .create(
                1_760_000_000_000,
                TaskFields { title: "In the project".into(), ..TaskFields::default() },
            )
            .unwrap();
        save(Some(&project), &board).unwrap();

        let json = project.read_file(PROJECT_FILE).unwrap();
        assert!(json.contains("In the project"));
        assert!(host.storage().get(KEY).is_none(), "the project board does not use plugin storage");

        let read = load(Some(&project));
        assert_eq!(read.task(&id), board.task(&id));
    }

    #[test]
    fn the_legacy_board_moves_into_the_first_project_once() {
        let host = project_host();
        let project = host.invocation().project().expect("mock project");
        let mut board = Board::new();
        let id = board
            .create(1_760_000_000_000, TaskFields { title: "Old task".into(), ..TaskFields::default() })
            .unwrap();
        save(None, &board).unwrap();

        let read = load(Some(&project));
        assert_eq!(read.task(&id), board.task(&id), "the old board is shown");
        assert_eq!(
            project.read_file(PROJECT_FILE).unwrap(),
            serde_json::to_string(&read).unwrap(),
            "and written into the project"
        );
        assert!(host.storage().get(KEY).is_none(), "the global copy is gone");
        assert!(host.storage().get(MIGRATED).is_some());
    }

    #[test]
    fn peek_reads_a_project_without_moving_the_legacy_board() {
        let host = project_host();
        let project = host.invocation().project().expect("mock project");
        let mut board = Board::new();
        board
            .create(1_760_000_000_000, TaskFields { title: "Old task".into(), ..TaskFields::default() })
            .unwrap();
        save(None, &board).unwrap();

        assert!(peek(Some(&project)).tasks.is_empty());
        assert!(host.storage().get(KEY).is_some(), "peek never migrates");
    }

    #[test]
    fn a_damaged_global_value_starts_empty_instead_of_failing() {
        let host = MockHost::install();
        openidea_plugin::host::storage::set(KEY, "{ not json").unwrap();
        let board = load(None);
        assert!(board.tasks.is_empty());
        assert!(host.logs().iter().any(|(_, message)| message.contains("not readable")));
    }

    #[test]
    fn a_damaged_project_file_starts_empty_and_is_not_overwritten_by_a_load() {
        let host = project_host();
        host.add_file(PROJECT_FILE, "{ not json");
        let project = host.invocation().project().expect("mock project");
        let board = load(Some(&project));
        assert!(board.tasks.is_empty());
        assert!(host.logs().iter().any(|(_, message)| message.contains("not readable")));
    }
}
