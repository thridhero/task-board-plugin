//! The JSON messages exchanged with the plugin's two pages.
//!
//! The board (a tool-window web view) and the detail form (a dialog, API 1.18)
//! are opaque-origin frames: `openidea.postMessage` / `onMessage` are their only
//! channel, so every message is one small JSON object with an `op` tag.
//! Timestamps are absolute UTC milliseconds produced by the page's `Date`,
//! never a local time string.

use openidea_plugin::Error;
use serde::Deserialize;
use serde_json::json;

use crate::model::{Board, Task};

/// The fields the detail form edits, sent whole with `create` and `update`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EditRequest {
    pub title: String,
    pub details: String,
    /// `todo`, `doing` or `done`; anything else leaves the status as it was.
    pub status: Option<String>,
    /// Absolute UTC milliseconds; `null` (or absent) means "no execution time".
    pub execute_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateRequest {
    id: String,
    #[serde(flatten)]
    edit: EditRequest,
}

/// A card dropped at a place in a column: `before` is the id it should precede,
/// absent meaning "at the end".
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveRequest {
    id: String,
    status: String,
    #[serde(default)]
    before: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdRequest {
    id: String,
    #[serde(default)]
    minutes: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct UrlRequest {
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImagePaste {
    data_url: String,
}

#[derive(Debug, Deserialize)]
struct ConflictRequest {
    id: String,
    take: String,
}

/// A request from one of the pages.
#[derive(Debug)]
pub enum PageMessage {
    /// The page is loaded; the string is the nonce it wants its `init` echoed with.
    Ready(Option<String>),
    State,
    Create(EditRequest),
    Update { id: String, edit: EditRequest },
    /// A card dragged to a column and a place: its new status and the card it
    /// should precede (`None`: last).
    Move { id: String, status: crate::model::Status, before: Option<String> },
    Delete(String),
    Send(String),
    Snooze { id: String, minutes: Option<u32> },
    ClearDone,
    /// A card was activated: open that task in the dialog.
    Detail(String),
    /// The card menu's edit entry: open that task with the fields ready to type.
    Edit(String),
    /// The toolbar's new-task button: open the dialog on an empty form.
    NewTask,
    /// A link in the rendered details: open it in the user's browser.
    OpenUrl(String),
    /// A screenshot was pasted into the details field: a `data:` URL to keep.
    PasteImage(String),
    /// The details field's `@` completion: list the project's files.
    Files,
    /// The toolbar's GitHub button was pressed. `repo` is the source picked
    /// from the sync-source menu, when the page sent one.
    SyncNow { repo: Option<String> },
    /// The button while no token is stored: ask for one.
    Connect,
    /// The dialog settled a conflict: `take` is `remote` or `local`.
    ResolveConflict { id: String, take: String },
}

pub fn parse(text: &str) -> Result<PageMessage, Error> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| Error::Invalid(error.to_string()))?;
    let op = value
        .get("op")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Invalid("a page message needs a string `op`".into()))?
        .to_owned();
    let invalid = |name: &str, error: serde_json::Error| Error::Invalid(format!("{name}: {error}"));
    match op.as_str() {
        "ready" => Ok(PageMessage::Ready(
            value.get("nonce").and_then(serde_json::Value::as_str).map(str::to_owned),
        )),
        "state" => Ok(PageMessage::State),
        "clear-done" => Ok(PageMessage::ClearDone),
        "new-task" => Ok(PageMessage::NewTask),
        "detail" => IdRequest::deserialize(value)
            .map(|r| PageMessage::Detail(r.id))
            .map_err(|error| invalid("detail", error)),
        "edit" => IdRequest::deserialize(value)
            .map(|r| PageMessage::Edit(r.id))
            .map_err(|error| invalid("edit", error)),
        "create" => EditRequest::deserialize(value).map(PageMessage::Create).map_err(|error| invalid("create", error)),
        "update" => UpdateRequest::deserialize(value)
            .map(|request| PageMessage::Update { id: request.id, edit: request.edit })
            .map_err(|error| invalid("update", error)),
        "move" => {
            let request = MoveRequest::deserialize(value).map_err(|error| invalid("move", error))?;
            let status = crate::model::Status::parse(&request.status)
                .ok_or_else(|| Error::Invalid(format!("move: unknown status {}", request.status)))?;
            Ok(PageMessage::Move { id: request.id, status, before: request.before })
        }
        "delete" => IdRequest::deserialize(value).map(|r| PageMessage::Delete(r.id)).map_err(|error| invalid("delete", error)),
        "send" => IdRequest::deserialize(value).map(|r| PageMessage::Send(r.id)).map_err(|error| invalid("send", error)),
        "snooze" => IdRequest::deserialize(value)
            .map(|request| PageMessage::Snooze { id: request.id, minutes: request.minutes })
            .map_err(|error| invalid("snooze", error)),
        "open-url" => UrlRequest::deserialize(value)
            .map(|request| PageMessage::OpenUrl(request.url))
            .map_err(|error| invalid("open-url", error)),
        "paste-image" => ImagePaste::deserialize(value)
            .map(|paste| PageMessage::PasteImage(paste.data_url))
            .map_err(|error| invalid("paste-image", error)),
        "files" => Ok(PageMessage::Files),
        "sync-now" => Ok(PageMessage::SyncNow {
            repo: value.get("repo").and_then(serde_json::Value::as_str).map(str::to_owned),
        }),
        "connect" => Ok(PageMessage::Connect),
        "resolve-conflict" => ConflictRequest::deserialize(value)
            .map(|request| PageMessage::ResolveConflict { id: request.id, take: request.take })
            .map_err(|error| invalid("resolve-conflict", error)),
        other => Err(Error::Invalid(format!("unknown op {other}"))),
    }
}

/// What the page needs to draw the GitHub button: whether a token is stored,
/// whether a run is in flight, the last outcome, and the repositories the
/// sync-source menu can offer.
pub fn sync_state(board: &Board, connected: bool, syncing: bool, sources: &[crate::github::SyncSource]) -> serde_json::Value {
    json!({
        "connected": connected,
        "syncing": syncing,
        "lastSuccessAt": board.sync.last_success_at,
        "error": board.sync.last_error,
        "conflicts": board.conflict_count(),
        "project": board.sync.config.project_title,
        "repo": board.sync.config.repo,
        "sources": sources,
    })
}

/// Adds the project scope to an outgoing message. The pages compare it with
/// their own: a board in another window belongs to another project and must not
/// draw this one's tasks.
fn emit(mut value: serde_json::Value, scope: &str) -> String {
    value["scope"] = json!(scope);
    value.to_string()
}

/// `emit` for the answer to a `ready`: the nonce makes every window adopt only
/// the `init` addressed to its own page, not the one broadcast for a sibling.
fn emit_init(mut value: serde_json::Value, scope: &str, nonce: Option<&str>) -> String {
    value["scope"] = json!(scope);
    if let Some(nonce) = nonce {
        value["nonce"] = json!(nonce);
    }
    value.to_string()
}

/// Everything the board needs to draw itself: the dictionary, the tasks, the
/// plugin's clock and the GitHub button's state.
pub fn init(
    locale: &str,
    strings: serde_json::Map<String, serde_json::Value>,
    board: &Board,
    now: i64,
    connected: bool,
    sources: &[crate::github::SyncSource],
    scope: &str,
    nonce: Option<&str>,
) -> String {
    emit_init(
        json!({
            "op": "init",
            "locale": locale,
            "strings": strings,
            "tasks": board.tasks,
            "now": now,
            "sync": sync_state(board, connected, false, sources),
        }),
        scope,
        nonce,
    )
}

pub fn state(board: &Board, now: i64, connected: bool, sources: &[crate::github::SyncSource], scope: &str) -> String {
    emit(
        json!({
            "op": "state",
            "tasks": board.tasks,
            "now": now,
            "sync": sync_state(board, connected, false, sources),
        }),
        scope,
    )
}

pub fn sync_start(scope: &str) -> String {
    emit(json!({"op": "sync-start"}), scope)
}

/// Asks the page to show the sync-source menu: the board has several possible
/// GitHub repositories and no choice on record yet.
pub fn sync_choose(sources: &[crate::github::SyncSource], scope: &str) -> String {
    emit(json!({"op": "sync-choose", "sources": sources}), scope)
}

pub fn sync_progress(page: u32, scope: &str) -> String {
    emit(json!({"op": "sync-progress", "page": page}), scope)
}

pub fn sync_done(counts: &crate::github::Counts, scope: &str) -> String {
    emit(
        json!({
            "op": "sync-done",
            "added": counts.added,
            "updated": counts.updated,
            "detached": counts.detached,
            "conflicts": counts.conflicts,
            "truncated": counts.truncated,
        }),
        scope,
    )
}

pub fn sync_failed(message: &str, scope: &str) -> String {
    emit(json!({"op": "sync-failed", "message": message}), scope)
}

pub fn toast(level: &str, message: &str, scope: &str) -> String {
    emit(json!({"op": "toast", "level": level, "message": message}), scope)
}

/// The dialog's first message: the form for `task`, or an empty one for a new
/// task. It is also what resets an open dialog to another task. `intent` is
/// `view` when a card was opened to read it, `edit` when the card menu asked
/// for the fields (or a new form is being made).
pub fn detail_init(
    locale: &str,
    strings: serde_json::Map<String, serde_json::Value>,
    task: Option<&Task>,
    now: i64,
    intent: &str,
    scope: &str,
    nonce: Option<&str>,
) -> String {
    emit_init(
        json!({"op": "init", "locale": locale, "strings": strings, "task": task, "now": now, "intent": intent}),
        scope,
        nonce,
    )
}

/// The dialog's task after a change: the page refreshes its meta line.
pub fn detail_task(task: &Task, scope: &str) -> String {
    emit(json!({"op": "task", "task": task}), scope)
}

/// A task was created from the dialog: the form switches to that task.
pub fn detail_created(task: &Task, scope: &str) -> String {
    emit(json!({"op": "created", "task": task}), scope)
}

/// The task is gone: the dialog closes itself.
pub fn detail_deleted(scope: &str) -> String {
    emit(json!({"op": "deleted"}), scope)
}

/// A screenshot the dialog should show: `reference` is the `open-task:` name the
/// details carry, `dataUrl` the pixels.
pub fn image(reference: &str, data_url: &str, scope: &str) -> String {
    emit(json!({"op": "image", "ref": reference, "dataUrl": data_url}), scope)
}

/// The answer to a paste: the reference to insert, and the pixels to show at
/// once (the preview must not wait for a reload of the form).
pub fn image_added(reference: &str, data_url: &str, scope: &str) -> String {
    emit(json!({"op": "image-added", "ref": reference, "dataUrl": data_url}), scope)
}

/// The project's files for the details field's `@` completion. Paths are
/// project-relative and `/`-separated, so the page inserts what an agent reads;
/// `truncated` says the list stopped at the plugin's cap.
pub fn files(paths: &[String], truncated: bool, scope: &str) -> String {
    emit(json!({"op": "files", "files": paths, "truncated": truncated}), scope)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task() -> Task {
        Task {
            id: "7".into(),
            title: "T".into(),
            details: String::new(),
            status: crate::model::Status::Todo,
            order: 0,
            created_at: 1,
            updated_at: 1,
            execute_at: Some(2),
            sent_at: None,
            notified_at: None,
            external: None,
        }
    }

    #[test]
    fn every_page_request_parses() {
        assert!(matches!(parse(r#"{"op":"ready"}"#).unwrap(), PageMessage::Ready(None)));
        assert!(matches!(
            parse(r#"{"op":"ready","nonce":"n1"}"#).unwrap(),
            PageMessage::Ready(Some(nonce)) if nonce == "n1"
        ));
        assert!(matches!(parse(r#"{"op":"state"}"#).unwrap(), PageMessage::State));
        assert!(matches!(parse(r#"{"op":"clear-done"}"#).unwrap(), PageMessage::ClearDone));
        assert!(matches!(parse(r#"{"op":"new-task"}"#).unwrap(), PageMessage::NewTask));
        assert!(matches!(parse(r#"{"op":"detail","id":"7"}"#).unwrap(), PageMessage::Detail(id) if id == "7"));
        assert!(matches!(parse(r#"{"op":"edit","id":"7"}"#).unwrap(), PageMessage::Edit(id) if id == "7"));

        let PageMessage::Create(edit) = parse(
            r#"{"op":"create","title":"T","details":"D","status":"doing","executeAt":1760000000000}"#,
        )
        .unwrap()
        else {
            panic!("create")
        };
        assert_eq!(edit.title, "T");
        assert_eq!(edit.details, "D");
        assert_eq!(edit.status.as_deref(), Some("doing"));
        assert_eq!(edit.execute_at, Some(1_760_000_000_000));

        let PageMessage::Update { id, edit } =
            parse(r#"{"op":"update","id":"7","title":"T","executeAt":null}"#).unwrap()
        else {
            panic!("update")
        };
        assert_eq!(id, "7");
        assert_eq!(edit.title, "T");
        assert_eq!(edit.execute_at, None);

        let PageMessage::Move { id, status, before } =
            parse(r#"{"op":"move","id":"7","status":"doing","before":"3"}"#).unwrap()
        else {
            panic!("move")
        };
        assert_eq!((id.as_str(), status, before.as_deref()), ("7", crate::model::Status::Doing, Some("3")));
        assert!(
            matches!(parse(r#"{"op":"move","id":"7","status":"done"}"#).unwrap(), PageMessage::Move { before: None, .. }),
            "a move without `before` appends"
        );
        assert!(matches!(parse(r#"{"op":"move","id":"7","status":"nope"}"#), Err(Error::Invalid(_))));

        assert!(matches!(parse(r#"{"op":"delete","id":"7"}"#).unwrap(), PageMessage::Delete(id) if id == "7"));
        assert!(matches!(parse(r#"{"op":"send","id":"7"}"#).unwrap(), PageMessage::Send(id) if id == "7"));
        let PageMessage::Snooze { id, minutes } = parse(r#"{"op":"snooze","id":"7","minutes":3}"#).unwrap() else {
            panic!("snooze")
        };
        assert_eq!((id.as_str(), minutes), ("7", Some(3)));
        assert!(matches!(
            parse(r#"{"op":"open-url","url":"https://example.com/pr/128"}"#).unwrap(),
            PageMessage::OpenUrl(url) if url == "https://example.com/pr/128"
        ));
        assert!(matches!(
            parse(r#"{"op":"paste-image","dataUrl":"data:image/png;base64,AAAA"}"#).unwrap(),
            PageMessage::PasteImage(data) if data == "data:image/png;base64,AAAA"
        ));
        assert!(matches!(
            parse(r#"{"op":"sync-now"}"#).unwrap(),
            PageMessage::SyncNow { repo: None }
        ));
        assert!(matches!(
            parse(r#"{"op":"sync-now","repo":"acme/api"}"#).unwrap(),
            PageMessage::SyncNow { repo: Some(repo) } if repo == "acme/api"
        ));
        assert!(matches!(parse(r#"{"op":"connect"}"#).unwrap(), PageMessage::Connect));
        assert!(matches!(parse(r#"{"op":"files"}"#).unwrap(), PageMessage::Files));
        let PageMessage::ResolveConflict { id, take } =
            parse(r#"{"op":"resolve-conflict","id":"7","take":"remote"}"#).unwrap()
        else {
            panic!("resolve-conflict")
        };
        assert_eq!((id.as_str(), take.as_str()), ("7", "remote"));
    }

    #[test]
    fn a_request_the_plugin_does_not_understand_is_reported() {
        assert_eq!(parse("{}").unwrap_err(), Error::Invalid("a page message needs a string `op`".into()));
        assert!(matches!(parse(r#"{"op":"explode"}"#), Err(Error::Invalid(message)) if message.contains("explode")));
        assert!(matches!(parse("not json"), Err(Error::Invalid(_))));
        assert!(matches!(parse(r#"{"op":"create","title":7}"#), Err(Error::Invalid(_))));
        assert!(matches!(parse(r#"{"op":"paste-image"}"#), Err(Error::Invalid(_))), "a paste needs its data URL");
    }

    #[test]
    fn the_outgoing_messages_carry_the_page_names() {
        let mut board = Board::new();
        board.tasks.push(task());
        let message = state(&board, 42, true, &[], "/project");
        assert!(message.contains(r#""op":"state""#), "{message}");
        assert!(message.contains(r#""now":42"#), "{message}");
        assert!(message.contains(r#""executeAt":2"#), "{message}");
        assert!(message.contains(r#""connected":true"#), "{message}");
        assert!(message.contains(r#""scope":"/project""#), "{message}");
        let sources = [crate::github::SyncSource {
            repo: "acme/api".into(),
            label: "api".into(),
            current: true,
            checkout: true,
        }];
        board.sync.config.repo = "acme/api".into();
        let message = state(&board, 42, true, &sources, "/project");
        assert!(message.contains(r#""repo":"acme/api""#), "{message}");
        assert!(
            message.contains(r#""sources":[{"checkout":true,"current":true,"label":"api","repo":"acme/api"}]"#),
            "{message}"
        );
        assert!(sync_choose(&sources, "/project").contains(r#""op":"sync-choose""#));
        assert_eq!(toast("error", "boom", "/p"), r#"{"level":"error","message":"boom","op":"toast","scope":"/p"}"#);

        let pieces = detail_init("zh-CN", serde_json::Map::new(), None, 42, "edit", "/p", None);
        assert!(pieces.contains(r#""task":null"#), "{pieces}");
        assert!(pieces.contains(r#""op":"init""#), "{pieces}");
        assert!(pieces.contains(r#""intent":"edit""#), "{pieces}");
        assert!(pieces.contains(r#""scope":"/p""#), "{pieces}");
        assert!(
            detail_init("en", serde_json::Map::new(), Some(&task()), 42, "view", "/p", Some("n1"))
                .contains(r#""nonce":"n1""#)
        );
        assert!(
            detail_init("en", serde_json::Map::new(), Some(&task()), 42, "view", "/p", None)
                .contains(r#""executeAt":2"#)
        );
        assert!(
            detail_init("en", serde_json::Map::new(), Some(&task()), 42, "view", "/p", None)
                .contains(r#""intent":"view""#)
        );
        assert!(detail_task(&task(), "/p").contains(r#""op":"task""#));
        assert!(detail_created(&task(), "/p").contains(r#""op":"created""#));
        assert_eq!(detail_deleted("/p"), r#"{"op":"deleted","scope":"/p"}"#);

        let image = image("open-task:shot-1.png", "data:image/png;base64,AAAA", "/p");
        assert!(image.contains(r#""op":"image""#), "{image}");
        assert!(image.contains(r#""ref":"open-task:shot-1.png""#), "{image}");
        assert!(image.contains(r#""dataUrl":"data:image/png;base64,AAAA""#), "{image}");
        assert!(
            image_added("open-task:shot-1.png", "data:image/png;base64,AAAA", "/p")
                .contains(r#""op":"image-added""#)
        );

        let files = files(&["src/a.rs".to_owned(), "README.md".to_owned()], true, "/p");
        assert!(files.contains(r#""op":"files""#), "{files}");
        assert!(files.contains(r#""files":["src/a.rs","README.md"]"#), "{files}");
        assert!(files.contains(r#""truncated":true"#), "{files}");
        assert!(files.contains(r#""scope":"/p""#), "{files}");

        assert!(sync_start("/p").contains(r#""op":"sync-start""#));
        assert!(sync_progress(3, "/p").contains(r#""page":3"#));
        assert!(sync_failed("boom", "/p").contains(r#""message":"boom""#));
        let counts = crate::github::Counts { added: 2, conflicts: 1, ..crate::github::Counts::default() };
        let done = sync_done(&counts, "/p");
        assert!(done.contains(r#""added":2"#), "{done}");
        assert!(done.contains(r#""conflicts":1"#), "{done}");
    }
}
