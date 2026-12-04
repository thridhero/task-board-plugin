//! The board's data model and every rule the plugin enforces on it.
//!
//! The same JSON reaches the plugin's storage and the web page, so every field
//! is camelCase and every timestamp is an absolute UTC millisecond: the page
//! turns the user's local time into one, the plugin only compares numbers. The
//! plugin never formats a local time (no time zone data in a Wasm component).

use std::collections::HashSet;

use serde::de::Deserializer;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

/// Most tasks one board holds; keeps storage small and the page responsive.
pub const MAX_TASKS: usize = 500;
/// Most deletion tombstones kept: enough to stop a re-import, small enough to
/// never crowd the board's storage.
pub const MAX_TOMBSTONES: usize = 500;
/// Characters a title may have (after whitespace is collapsed).
pub const MAX_TITLE_CHARS: usize = 200;
/// Characters the details may have.
pub const MAX_DETAILS_CHARS: usize = 20_000;

/// One column of the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Todo,
    Doing,
    Done,
}

impl Status {
    pub fn key(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Doing => "doing",
            Self::Done => "done",
        }
    }

    /// The status a stored or page-sent value names; unknown values are
    /// `None`, and stored values then fall back to `todo` when read.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "todo" => Some(Self::Todo),
            "doing" => Some(Self::Doing),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

impl Serialize for Status {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

impl<'de> Deserialize<'de> for Status {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::parse(&raw).unwrap_or(Self::Todo))
    }
}

/// Where a card came from: a GitHub issue inside a Projects v2 board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct External {
    /// Only `github` today.
    pub provider: String,
    /// `owner/repo`.
    pub repo: String,
    pub number: u64,
    pub url: String,
    /// The Projects v2 item's node id, for a later write-back.
    pub item_id: String,
    /// The issue's `updatedAt`, in UTC milliseconds.
    pub remote_updated_at: i64,
    /// The Status option's name exactly as the project spells it.
    pub remote_status: String,
    /// Fingerprint of the local fields at the last successful sync: when it no
    /// longer matches, the user edited the card and a sync must not overwrite it.
    pub local_hash: String,
    /// The item is gone from the project: the card stays, but stops syncing.
    #[serde(default)]
    pub detached: bool,
    /// Both sides changed; the user picks a version.
    #[serde(default)]
    pub conflict: bool,
    /// The user settled a conflict by keeping their own text: from then on a
    /// remote change asks again instead of overwriting what they wrote.
    #[serde(default)]
    pub local_wins: bool,
    /// What GitHub said when the conflict was found, so "use GitHub's version"
    /// works without another request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_snapshot: Option<RemoteSnapshot>,
}

/// The remote version of the three editable fields, kept only while a card is
/// in conflict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSnapshot {
    pub title: String,
    pub details: String,
    pub status: Status,
}

/// One card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    /// Decimal, from [`Board`]'s counter: a `viewItem`-safe key and a command argument.
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub details: String,
    pub status: Status,
    /// Manual position inside its column: smaller comes first. A move renumbers
    /// the column; boards stored before this field existed fall back to
    /// `created_at` (and are normalised once by [`Board::repair`]).
    #[serde(default)]
    pub order: i64,
    pub created_at: i64,
    pub updated_at: i64,
    /// When the task should run, absolute UTC milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execute_at: Option<i64>,
    /// When it was last handed to the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<i64>,
    /// When the plugin last reminded the user it is due; cleared when its
    /// execution time changes, so a new time gets a new reminder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notified_at: Option<i64>,
    /// Present when the card was imported from GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<External>,
}

impl Task {
    /// Past its execution time and not done: the board marks it as due.
    pub fn overdue(&self, now: i64) -> bool {
        self.status != Status::Done && self.execute_at.is_some_and(|at| at <= now)
    }

    /// Due and not reminded yet: the scheduler's work list.
    pub fn needs_reminder(&self, now: i64) -> bool {
        self.overdue(now) && self.notified_at.is_none()
    }

    /// What is handed to the agent: the title, then the details, with any
    /// screenshot reference turned into the file's path so the agent can open it.
    pub fn agent_text(&self) -> String {
        let details = crate::shots::for_agent(self.details.trim()).trim().to_owned();
        if details.is_empty() { self.title.clone() } else { format!("{}\n\n{details}", self.title) }
    }
}

/// The fields the page edits, sent whole on every update.
#[derive(Clone, Debug, Default)]
pub struct TaskFields {
    pub title: String,
    pub details: String,
    /// `None` keeps the current status.
    pub status: Option<Status>,
    /// The new execution time; `None` removes it.
    pub execute_at: Option<i64>,
}

/// Why a page request changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    EmptyTitle,
    TitleTooLong,
    DetailsTooLong,
    TooManyTasks,
    NotFound,
}

/// The whole board, as stored under one storage key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub sync: SyncState,
}

/// What the GitHub button remembers between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncState {
    pub config: SyncConfig,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    /// Keys the user deleted, so a later pull does not bring them back.
    pub tombstones: Vec<Tombstone>,
}

/// Where to pull from. The token is not here: it lives in the secrets store.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncConfig {
    /// As the user typed it: a project URL, or `owner/number`.
    pub project: String,
    /// `owner/repo` entries, comma separated; empty means every repository.
    pub repo_filter: String,
    /// The repository picked from the sync-source menu for this board. Empty
    /// follows the open project's GitHub remote; a picked repository wins over
    /// `repo_filter` so a board never pulls another project's issues by accident.
    pub repo: String,
    /// Resolved once and reused: the project's node id.
    pub project_id: Option<String>,
    pub project_title: Option<String>,
    /// Shown in the UI only.
    pub login: Option<String>,
}

/// A card the user deleted: its issue is not pulled again until GitHub changes
/// it after `at`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tombstone {
    pub repo: String,
    pub number: u64,
    pub at: i64,
}

fn default_version() -> u32 {
    2
}


impl Default for Board {
    fn default() -> Self {
        Self::new()
    }
}

impl Board {
    pub fn new() -> Self {
        Self { version: 3, next_id: 1, tasks: Vec::new(), sync: SyncState::default() }
    }

    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    pub fn total(&self) -> usize {
        self.tasks.len()
    }

    /// Tasks past their execution time and not done, reminded or not.
    pub fn overdue_count(&self, now: i64) -> usize {
        self.tasks.iter().filter(|task| task.overdue(now)).count()
    }

    /// Tasks still waiting for their reminder, soonest first.
    pub fn reminders(&self, now: i64) -> Vec<Task> {
        let mut due: Vec<Task> = self.tasks.iter().filter(|task| task.needs_reminder(now)).cloned().collect();
        due.sort_by_key(|task| (task.execute_at.unwrap_or(0), task.created_at));
        due
    }

    pub fn create(&mut self, now: i64, fields: TaskFields) -> Result<String, Reject> {
        if self.tasks.len() >= MAX_TASKS {
            return Err(Reject::TooManyTasks);
        }
        let title = title_of(&fields.title)?;
        let details = details_of(&fields.details)?;
        let status = fields.status.unwrap_or(Status::Todo);
        let order = self.next_order(status);
        let id = self.take_id();
        self.tasks.push(Task {
            id: id.clone(),
            title,
            details,
            status,
            order,
            created_at: now,
            updated_at: now,
            execute_at: fields.execute_at,
            sent_at: None,
            notified_at: None,
            external: None,
        });
        Ok(id)
    }

    /// Adds a card pulled from GitHub; `None` when the board is full or the
    /// issue carries no usable title.
    pub fn import(&mut self, now: i64, fields: TaskFields, mut external: External) -> Option<String> {
        if self.tasks.len() >= MAX_TASKS {
            return None;
        }
        let title = title_of(&fields.title).ok()?;
        let details = details_of(&fields.details).ok()?;
        let status = fields.status.unwrap_or(Status::Todo);
        let order = self.next_order(status);
        let id = self.take_id();
        external.local_hash = hash_fields(&title, &details, status);
        self.tasks.push(Task {
            id: id.clone(),
            title,
            details,
            status,
            order,
            created_at: now,
            updated_at: now,
            execute_at: None,
            sent_at: None,
            notified_at: None,
            external: Some(external),
        });
        Some(id)
    }

    /// The position of that card, for the sync's in-place edits.
    pub fn imported_at(&self, repo: &str, number: u64) -> Option<usize> {
        self.tasks.iter().position(|task| {
            task.external.as_ref().is_some_and(|external| external.repo == repo && external.number == number)
        })
    }

    pub fn conflict_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.external.as_ref().is_some_and(|external| external.conflict))
            .count()
    }

    /// Records that the user deleted this card, so the next pull skips the
    /// issue unless GitHub touches it afterwards.
    pub fn remember_tombstone(&mut self, repo: &str, number: u64, at: i64) {
        self.forget_tombstone(repo, number);
        self.sync.tombstones.push(Tombstone { repo: repo.to_owned(), number, at });
        if self.sync.tombstones.len() > MAX_TOMBSTONES {
            self.sync.tombstones.remove(0);
        }
    }

    pub fn forget_tombstone(&mut self, repo: &str, number: u64) {
        self.sync.tombstones.retain(|stone| !(stone.repo == repo && stone.number == number));
    }

    pub fn tombstoned_at(&self, repo: &str, number: u64) -> Option<i64> {
        self.sync
            .tombstones
            .iter()
            .find(|stone| stone.repo == repo && stone.number == number)
            .map(|stone| stone.at)
    }

    /// Replaces the page-owned fields of `id`; the status is kept when the
    /// request did not name a recognizable one.
    pub fn update(&mut self, now: i64, id: &str, fields: TaskFields) -> Result<(), Reject> {
        let title = title_of(&fields.title)?;
        let details = details_of(&fields.details)?;
        let index = self.tasks.iter().position(|task| task.id == id).ok_or(Reject::NotFound)?;
        let previous = self.tasks[index].status;
        let status = fields.status.unwrap_or(previous);
        // A status change puts the card at the end of its new column; editing
        // the fields of a card leaves its place alone.
        let order = if status == previous { self.tasks[index].order } else { self.next_order(status) };
        let task = &mut self.tasks[index];
        let changed = task.title != title
            || task.details != details
            || task.status != status
            || task.execute_at != fields.execute_at;
        if task.execute_at != fields.execute_at {
            // A different time is a new promise: remind again when it comes.
            task.notified_at = None;
        }
        task.title = title;
        task.details = details;
        task.status = status;
        task.order = order;
        task.execute_at = fields.execute_at;
        if changed {
            task.updated_at = now;
        }
        if previous != status {
            self.renumber_column(previous);
        }
        Ok(())
    }

    /// Moves a card into `status` and places it directly before `before` (the
    /// id of the card it should precede), or at the end when `before` is `None`
    /// or names a card outside that column. Both columns are renumbered to
    /// `0..n`, so later drops stay predictable.
    pub fn move_task(
        &mut self,
        now: i64,
        id: &str,
        status: Status,
        before: Option<&str>,
    ) -> Result<(), Reject> {
        let Some(previous) = self.tasks.iter().find(|task| task.id == id).map(|task| task.status) else {
            return Err(Reject::NotFound);
        };
        let mut column: Vec<(i64, i64, u64, String)> = self
            .tasks
            .iter()
            .filter(|task| task.id != id && task.status == status)
            .map(|task| {
                (task.order, task.created_at, task.id.parse::<u64>().unwrap_or(u64::MAX), task.id.clone())
            })
            .collect();
        column.sort();
        let at = match before {
            Some(before) => column.iter().position(|(_, _, _, task_id)| task_id == before).unwrap_or(column.len()),
            None => column.len(),
        };
        column.insert(at, (i64::MAX, i64::MAX, u64::MAX, id.to_owned()));
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
            task.status = status;
            task.updated_at = now;
        }
        for (rank, (_, _, _, task_id)) in column.iter().enumerate() {
            if let Some(task) = self.tasks.iter_mut().find(|task| &task.id == task_id) {
                task.order = rank as i64;
            }
        }
        if previous != status {
            self.renumber_column(previous);
        }
        Ok(())
    }

    /// Rewrites one column's positions as `0..n` in their current order.
    fn renumber_column(&mut self, status: Status) {
        let mut column: Vec<(i64, i64, u64, String)> = self
            .tasks
            .iter()
            .filter(|task| task.status == status)
            .map(|task| {
                (task.order, task.created_at, task.id.parse::<u64>().unwrap_or(u64::MAX), task.id.clone())
            })
            .collect();
        column.sort();
        for (rank, (_, _, _, task_id)) in column.iter().enumerate() {
            if let Some(task) = self.tasks.iter_mut().find(|task| &task.id == task_id) {
                task.order = rank as i64;
            }
        }
    }

    /// The next free place at the end of `status`'s column.
    fn next_order(&self, status: Status) -> i64 {
        self.tasks
            .iter()
            .filter(|task| task.status == status)
            .map(|task| task.order)
            .max()
            .map_or(0, |order| order.saturating_add(1))
    }

    /// `true` when a task was there. A card that came from GitHub leaves a
    /// tombstone behind, so the next pull does not recreate it.
    pub fn delete(&mut self, now: i64, id: &str) -> bool {
        let Some(index) = self.tasks.iter().position(|task| task.id == id) else { return false };
        let task = self.tasks.remove(index);
        if let Some(external) = &task.external {
            self.remember_tombstone(&external.repo, external.number, now);
        }
        true
    }

    /// Removes every done task; returns how many left. Imported cards are
    /// tombstoned like a single delete.
    pub fn clear_done(&mut self, now: i64) -> usize {
        let mut kept = Vec::with_capacity(self.tasks.len());
        let mut removed = Vec::new();
        for task in std::mem::take(&mut self.tasks) {
            if task.status == Status::Done {
                removed.push(task);
            } else {
                kept.push(task);
            }
        }
        self.tasks = kept;
        for task in &removed {
            if let Some(external) = &task.external {
                self.remember_tombstone(&external.repo, external.number, now);
            }
        }
        removed.len()
    }

    /// Records the hand-off to the agent.
    pub fn mark_sent(&mut self, now: i64, id: &str) -> bool {
        match self.tasks.iter_mut().find(|task| task.id == id) {
            Some(task) => {
                task.sent_at = Some(now);
                task.updated_at = now;
                true
            }
            None => false,
        }
    }

    /// Marks `ids` as reminded, so a later tick stays quiet.
    pub fn mark_notified(&mut self, now: i64, ids: &[String]) {
        for task in &mut self.tasks {
            if ids.iter().any(|id| id == &task.id) {
                task.notified_at = Some(now);
            }
        }
    }

    /// Moves one task's execution time `minutes` ahead and forgets its
    /// reminder; `None` when there is no such task.
    pub fn snooze(&mut self, now: i64, id: &str, minutes: u32) -> Option<i64> {
        let task = self.tasks.iter_mut().find(|task| task.id == id)?;
        let until = now.saturating_add(i64::from(minutes).saturating_mul(60_000));
        task.execute_at = Some(until);
        task.notified_at = None;
        task.updated_at = now;
        Some(until)
    }

    /// Moves every task waiting for a reminder ahead; returns how many moved.
    pub fn snooze_due(&mut self, now: i64, minutes: u32) -> usize {
        let until = now.saturating_add(i64::from(minutes).saturating_mul(60_000));
        let mut moved = 0;
        for task in &mut self.tasks {
            if task.needs_reminder(now) {
                task.execute_at = Some(until);
                task.notified_at = None;
                task.updated_at = now;
                moved += 1;
            }
        }
        moved
    }

    fn take_id(&mut self) -> String {
        let id = self.next_id.to_string();
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Brings a value read from storage back to what the board promises:
    /// version 3, unique numeric ids, a counter past every id, a manual order in
    /// every column, and an imported card whose link to GitHub is unusable
    /// treated as a plain card.
    pub fn repair(&mut self) {
        let legacy = self.version < 3;
        let mut seen = HashSet::with_capacity(self.tasks.len());
        let mut kept = Vec::with_capacity(self.tasks.len());
        for mut task in std::mem::take(&mut self.tasks) {
            if task.id.parse::<u64>().is_err() || !seen.insert(task.id.clone()) {
                task.id = self.take_id();
                seen.insert(task.id.clone());
            }
            if task.external.as_ref().is_some_and(|external| external.repo.is_empty() || external.number == 0) {
                task.external = None;
            }
            kept.push(task);
        }
        self.tasks = kept;
        if legacy {
            // Before manual order existed, the page sorted a column by its
            // execution time and then by creation: keep exactly that order the
            // first time the board is read.
            self.assign_legacy_orders();
        }
        self.version = 3;
        if let Some(max) = self.tasks.iter().filter_map(|task| task.id.parse::<u64>().ok()).max() {
            if self.next_id <= max {
                self.next_id = max + 1;
            }
        }
    }

    /// Gives every card in a column a manual position that preserves the order
    /// the old page drew it in.
    fn assign_legacy_orders(&mut self) {
        for status in [Status::Todo, Status::Doing, Status::Done] {
            let mut column: Vec<(bool, i64, i64, u64, usize)> = self
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, task)| task.status == status)
                .map(|(index, task)| {
                    (
                        task.execute_at.is_none(),
                        task.execute_at.unwrap_or(0),
                        task.created_at,
                        task.id.parse::<u64>().unwrap_or(u64::MAX),
                        index,
                    )
                })
                .collect();
            column.sort();
            for (rank, (_, _, _, _, index)) in column.into_iter().enumerate() {
                self.tasks[index].order = rank as i64;
            }
        }
    }
}

/// A title is one line: whitespace, including pasted newlines, is collapsed.
pub(crate) fn title_of(raw: &str) -> Result<String, Reject> {
    let title = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return Err(Reject::EmptyTitle);
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(Reject::TitleTooLong);
    }
    Ok(title)
}

pub(crate) fn details_of(raw: &str) -> Result<String, Reject> {
    let details = raw.trim_end();
    if details.chars().count() > MAX_DETAILS_CHARS {
        return Err(Reject::DetailsTooLong);
    }
    Ok(details.to_owned())
}

/// A fingerprint of the three fields the sync may overwrite. It is kept in
/// `External::local_hash`: a mismatch means the user edited the card since the
/// last pull, and the next pull must leave it alone.
pub fn hash_fields(title: &str, details: &str, status: Status) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in title.bytes().chain([0x1f]).chain(details.bytes()).chain([0x1f]).chain(status.key().bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The wall clock in absolute UTC milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> i64 {
        1_760_000_000_000
    }

    fn fields(title: &str) -> TaskFields {
        TaskFields { title: title.to_owned(), ..TaskFields::default() }
    }

    #[test]
    fn a_new_task_starts_in_the_first_column_without_a_time() {
        let mut board = Board::new();
        let id = board.create(now(), fields("Fix the login retry")).unwrap();
        let task = board.task(&id).unwrap();
        assert_eq!(task.id, "1");
        assert_eq!(task.status, Status::Todo);
        assert_eq!((task.created_at, task.updated_at), (now(), now()));
        assert!(task.execute_at.is_none() && task.sent_at.is_none() && task.notified_at.is_none());
        assert!(task.external.is_none(), "a hand-written card has no GitHub link");
    }

    fn remote(repo: &str, number: u64, updated_at: i64) -> External {
        External {
            provider: "github".into(),
            repo: repo.into(),
            number,
            url: format!("https://github.com/{repo}/issues/{number}"),
            item_id: format!("PVTI_{number}"),
            remote_updated_at: updated_at,
            remote_status: "Todo".into(),
            local_hash: String::new(),
            detached: false,
            conflict: false,
            local_wins: false,
            conflict_snapshot: None,
        }
    }

    #[test]
    fn an_imported_card_remembers_its_issue_and_its_fingerprint() {
        let mut board = Board::new();
        let mut fields = fields("From GitHub");
        fields.status = Some(Status::Doing);
        let id = board.import(now(), fields, remote("acme/board", 12, 1_700_000_000_000)).unwrap();
        let task = board.task(&id).unwrap();
        let external = task.external.as_ref().unwrap();
        assert_eq!((external.repo.as_str(), external.number), ("acme/board", 12));
        assert_eq!(external.local_hash, hash_fields("From GitHub", "", Status::Doing));
        assert_eq!(board.imported_at("acme/board", 12), Some(0));
        assert!(board.imported_at("acme/board", 13).is_none());
    }

    #[test]
    fn deleting_an_imported_card_leaves_a_tombstone_and_a_plain_one_does_not() {
        let mut board = Board::new();
        let plain = board.create(now(), fields("Mine")).unwrap();
        let imported = board.import(now(), fields("Theirs"), remote("acme/board", 4, 1_700_000_000_000)).unwrap();

        assert!(board.delete(now(), &plain));
        assert!(board.sync.tombstones.is_empty(), "a hand-written card needs no tombstone");

        let later = now() + 1_000;
        assert!(board.delete(later, &imported));
        assert_eq!(board.tombstoned_at("acme/board", 4), Some(later));
        board.forget_tombstone("acme/board", 4);
        assert!(board.tombstoned_at("acme/board", 4).is_none());
    }

    #[test]
    fn clearing_done_tombstones_the_imported_cards_it_removes() {
        let mut board = Board::new();
        let id = board.import(now(), fields("Theirs"), remote("acme/board", 5, 1_700_000_000_000)).unwrap();
        let mut patch = fields("Theirs");
        patch.status = Some(Status::Done);
        board.update(now(), &id, patch).unwrap();
        assert_eq!(board.clear_done(now() + 5), 1);
        assert_eq!(board.tombstoned_at("acme/board", 5), Some(now() + 5));
    }

    #[test]
    fn the_fingerprint_follows_the_three_editable_fields() {
        let base = hash_fields("T", "D", Status::Todo);
        assert_eq!(base, hash_fields("T", "D", Status::Todo));
        assert_ne!(base, hash_fields("T ", "D", Status::Todo));
        assert_ne!(base, hash_fields("T", "D", Status::Doing));
    }

    #[test]
    fn titles_are_one_line_and_never_empty() {
        let mut board = Board::new();
        assert_eq!(board.create(now(), fields("  \n ")), Err(Reject::EmptyTitle));
        let id = board.create(now(), fields("  Split\n\tthis   over lines  ")).unwrap();
        assert_eq!(board.task(&id).unwrap().title, "Split this over lines");
        assert_eq!(board.create(now(), fields(&"x".repeat(MAX_TITLE_CHARS + 1))), Err(Reject::TitleTooLong));
        assert!(board.create(now(), fields(&"y".repeat(MAX_TITLE_CHARS))).is_ok());
    }

    #[test]
    fn details_keep_their_layout_but_not_a_trailing_run_of_spaces() {
        let mut board = Board::new();
        let mut task = fields("T");
        task.details = "line one\n\nline two  \n".into();
        let id = board.create(now(), task).unwrap();
        assert_eq!(board.task(&id).unwrap().details, "line one\n\nline two");
    }

    #[test]
    fn updates_replace_the_fields_and_touch_the_time_only_when_something_changed() {
        let mut board = Board::new();
        let id = board.create(now(), fields("First")).unwrap();
        let later = now() + 5_000;
        let mut patch = fields("First");
        patch.details = "more".into();
        patch.status = Some(Status::Doing);
        board.update(later, &id, patch).unwrap();
        let task = board.task(&id).unwrap();
        assert_eq!((task.title.as_str(), task.details.as_str(), task.status), ("First", "more", Status::Doing));
        assert_eq!(task.updated_at, later);

        let unchanged = now() + 9_000;
        let mut same = fields("First");
        same.details = "more".into();
        same.status = Some(Status::Doing);
        board.update(unchanged, &id, same).unwrap();
        assert_eq!(board.task(&id).unwrap().updated_at, later);
    }

    fn orders(board: &Board, status: Status) -> Vec<(String, i64)> {
        let mut tasks: Vec<&Task> = board.tasks.iter().filter(|task| task.status == status).collect();
        tasks.sort_by_key(|task| (task.order, task.created_at));
        tasks.iter().map(|task| (task.id.clone(), task.order)).collect()
    }

    #[test]
    fn new_cards_are_appended_to_their_column() {
        let mut board = Board::new();
        let first = board.create(now(), fields("First")).unwrap();
        let second = board.create(now(), fields("Second")).unwrap();
        assert_eq!(board.task(&first).unwrap().order, 0);
        assert_eq!(board.task(&second).unwrap().order, 1);
        assert_eq!(orders(&board, Status::Todo), vec![(first, 0), (second, 1)]);
    }

    #[test]
    fn a_move_places_a_card_before_another_and_renumbers_the_column() {
        let mut board = Board::new();
        let a = board.create(now(), fields("A")).unwrap();
        let b = board.create(now(), fields("B")).unwrap();
        let c = board.create(now(), fields("C")).unwrap();

        board.move_task(now() + 1, &c, Status::Todo, Some(&a)).unwrap();
        assert_eq!(orders(&board, Status::Todo), vec![(c.clone(), 0), (a.clone(), 1), (b.clone(), 2)]);

        board.move_task(now() + 2, &a, Status::Doing, None).unwrap();
        assert_eq!(board.task(&a).unwrap().status, Status::Doing);
        assert_eq!(orders(&board, Status::Todo), vec![(c, 0), (b, 1)]);
        assert_eq!(orders(&board, Status::Doing), vec![(a, 0)]);
    }

    #[test]
    fn a_status_change_from_the_form_appends_to_the_new_column() {
        let mut board = Board::new();
        let first = board.create(now(), fields("First")).unwrap();
        let second = board.create(now(), fields("Second")).unwrap();
        let mut patch = fields("First");
        patch.status = Some(Status::Doing);
        board.update(now() + 1, &first, patch).unwrap();
        assert_eq!(board.task(&first).unwrap().status, Status::Doing);
        assert_eq!(orders(&board, Status::Doing), vec![(first.clone(), 0)]);
        assert_eq!(orders(&board, Status::Todo), vec![(second.clone(), 0)]);

        let mut patch = fields("Second");
        patch.status = Some(Status::Doing);
        board.update(now() + 2, &second, patch).unwrap();
        assert_eq!(orders(&board, Status::Doing), vec![(first, 0), (second, 1)], "the second goes after the first");
    }

    #[test]
    fn moving_a_card_that_is_not_there_changes_nothing() {
        let mut board = Board::new();
        assert_eq!(board.move_task(now(), "missing", Status::Done, None), Err(Reject::NotFound));
    }

    #[test]
    fn an_old_board_is_given_the_order_the_page_used_to_draw() {
        let stored = r#"{
            "version": 2,
            "nextId": 5,
            "tasks": [
                {"id":"1","title":"no time, 300","status":"todo","createdAt":300,"updatedAt":1},
                {"id":"2","title":"time 500","status":"todo","createdAt":100,"updatedAt":1,"executeAt":500},
                {"id":"3","title":"time 100","status":"todo","createdAt":200,"updatedAt":1,"executeAt":100},
                {"id":"4","title":"no time, 100","status":"todo","createdAt":100,"updatedAt":1}
            ]
        }"#;
        let mut board: Board = serde_json::from_str(stored).unwrap();
        board.repair();
        assert_eq!(board.version, 3);
        assert_eq!(orders(&board, Status::Todo), vec![("3".into(), 0), ("2".into(), 1), ("4".into(), 2), ("1".into(), 3)]);

        // Repairing again keeps the manual order rather than re-sorting it.
        board.move_task(now(), "3", Status::Todo, None).unwrap();
        let moved = orders(&board, Status::Todo);
        board.repair();
        assert_eq!(orders(&board, Status::Todo), moved);
    }

    #[test]
    fn an_unknown_status_is_kept_when_one_was_sent_and_todo_when_read() {
        let mut board = Board::new();
        let id = board.create(now(), fields("T")).unwrap();
        let mut patch = fields("T");
        patch.status = Some(Status::Done);
        board.update(now(), &id, patch).unwrap();
        assert_eq!(board.task(&id).unwrap().status, Status::Done);
        // `None` means "the request did not name a status": keep the current one.
        board.update(now(), &id, fields("T")).unwrap();
        assert_eq!(board.task(&id).unwrap().status, Status::Done);

        let stored = r#"{"version":1,"nextId":2,"tasks":[{"id":"1","title":"T","details":"","status":"something-else","createdAt":1,"updatedAt":1}]}"#;
        let board: Board = serde_json::from_str(stored).unwrap();
        assert_eq!(board.tasks[0].status, Status::Todo);
    }

    #[test]
    fn due_is_overdue_and_unreminded_and_never_done() {
        let mut board = Board::new();
        let id = board.create(now(), fields("T")).unwrap();
        let mut patch = fields("T");
        patch.execute_at = Some(now() + 60_000);
        board.update(now(), &id, patch).unwrap();
        assert!(!board.task(&id).unwrap().overdue(now()));
        assert!(board.task(&id).unwrap().overdue(now() + 60_000), "the exact time counts as due");
        assert_eq!(board.reminders(now() + 60_000).len(), 1);

        board.mark_notified(now() + 61_000, &[id.clone()]);
        assert!(board.task(&id).unwrap().overdue(now() + 61_000), "still visible as due");
        assert!(board.reminders(now() + 61_000).is_empty(), "but not reminded twice");
        assert_eq!(board.overdue_count(now() + 61_000), 1);

        let mut patch = fields("T");
        patch.status = Some(Status::Done);
        patch.execute_at = Some(now());
        board.update(now() + 62_000, &id, patch).unwrap();
        assert!(!board.task(&id).unwrap().overdue(now() + 62_000));
    }

    #[test]
    fn a_new_execution_time_asks_for_a_new_reminder() {
        let mut board = Board::new();
        let id = board.create(now(), fields("T")).unwrap();
        let mut patch = fields("T");
        patch.execute_at = Some(now() - 1_000);
        board.update(now(), &id, patch).unwrap();
        board.mark_notified(now(), &[id.clone()]);
        let mut patch = fields("T");
        patch.execute_at = Some(now() - 1_000);
        board.update(now(), &id, patch).unwrap();
        assert!(board.task(&id).unwrap().notified_at.is_some(), "an unchanged time keeps it quiet");
        let mut patch = fields("T");
        patch.execute_at = Some(now() + 1_000);
        board.update(now(), &id, patch).unwrap();
        assert!(board.task(&id).unwrap().notified_at.is_none(), "a new time asks again");
    }

    #[test]
    fn snoozing_moves_the_time_and_forgets_the_reminder() {
        let mut board = Board::new();
        let id = board.create(now(), fields("T")).unwrap();
        let mut patch = fields("T");
        patch.execute_at = Some(now());
        board.update(now(), &id, patch).unwrap();
        board.mark_notified(now(), &[id.clone()]);
        assert_eq!(board.snooze(now(), &id, 10), Some(now() + 600_000));
        let task = board.task(&id).unwrap();
        assert_eq!(task.execute_at, Some(now() + 600_000));
        assert!(task.notified_at.is_none());
        assert_eq!(board.snooze(now(), "missing", 10), None);

        let mut patch = fields("T");
        patch.execute_at = Some(now());
        board.update(now(), &id, patch).unwrap();
        assert_eq!(board.snooze_due(now(), 10), 1);
        assert!(board.reminders(now()).is_empty());
    }

    #[test]
    fn ids_keep_growing_across_deletes() {
        let mut board = Board::new();
        let first = board.create(now(), fields("One")).unwrap();
        let second = board.create(now(), fields("Two")).unwrap();
        assert_eq!((first.as_str(), second.as_str()), ("1", "2"));
        assert!(board.delete(now(), &first));
        assert!(!board.delete(now(), &first));
        let third = board.create(now(), fields("Three")).unwrap();
        assert_eq!(third, "3");
    }

    #[test]
    fn clearing_done_leaves_the_rest() {
        let mut board = Board::new();
        let keep = board.create(now(), fields("Open")).unwrap();
        let finish = board.create(now(), fields("Finished")).unwrap();
        let mut patch = fields("Finished");
        patch.status = Some(Status::Done);
        board.update(now(), &finish, patch).unwrap();
        assert_eq!(board.clear_done(now()), 1);
        assert!(board.task(&finish).is_none());
        assert!(board.task(&keep).is_some());
    }

    #[test]
    fn a_board_never_holds_more_than_its_limit() {
        let mut board = Board::new();
        for index in 0..MAX_TASKS {
            board.create(now(), fields(&format!("Task {index}"))).unwrap();
        }
        assert_eq!(board.create(now(), fields("One too many")), Err(Reject::TooManyTasks));
    }

    #[test]
    fn the_agent_gets_the_title_and_then_the_details() {
        let mut board = Board::new();
        let id = board.create(now(), fields("Fix the retry")).unwrap();
        assert_eq!(board.task(&id).unwrap().agent_text(), "Fix the retry");
        let mut patch = fields("Fix the retry");
        patch.details = "  three failures  \n".into();
        board.update(now(), &id, patch).unwrap();
        assert_eq!(board.task(&id).unwrap().agent_text(), "Fix the retry\n\nthree failures");
    }

    #[test]
    fn a_damaged_board_is_repaired_rather_than_dropped() {
        let stored = r#"{
            "nextId": 2,
            "tasks": [
                {"id": "", "title": "Blank id", "status": "todo", "createdAt": 1, "updatedAt": 1},
                {"id": "7", "title": "Kept", "status": "done", "createdAt": 1, "updatedAt": 1},
                {"id": "7", "title": "Duplicate", "status": "todo", "createdAt": 1, "updatedAt": 1}
            ]
        }"#;
        let mut board: Board = serde_json::from_str(stored).unwrap();
        board.repair();
        assert_eq!(board.version, 3);
        assert_eq!(board.tasks.len(), 3, "nothing is dropped");
        let ids: Vec<&str> = board.tasks.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids[1], "7");
        assert_ne!(ids[0], "7");
        assert_ne!(ids[2], "7");
        assert_eq!(board.next_id, 8, "past the highest numeric id in the board");
        assert_eq!(board.create(now(), fields("Next")).unwrap(), "8");
    }

    #[test]
    fn json_uses_the_page_names() {
        let mut board = Board::new();
        let mut patch = fields("T");
        patch.execute_at = Some(now());
        board.create(now(), patch).unwrap();
        let json = serde_json::to_string(&board.tasks[0]).unwrap();
        for key in ["\"id\"", "\"title\"", "\"details\"", "\"status\"", "\"createdAt\"", "\"updatedAt\"", "\"executeAt\""] {
            assert!(json.contains(key), "{key} is missing from {json}");
        }
        assert!(!json.contains("created_at"));
        assert!(!json.contains("\"sentAt\""), "absent optional fields stay out of the JSON");
    }
}
