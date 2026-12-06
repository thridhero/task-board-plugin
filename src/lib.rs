//! open-task — a local task board inside OpenIDEA.
//!
//! Cards carry a title, details and a status; each can have one execution time
//! and can be handed to the IDE's coding agent. The board is a tool-window web
//! view and the detail form is a dialog (API 1.18), so the plugin owns the data
//! (storage), the scheduler (`on-schedule`) and the hand-off, and the two pages
//! only draw what the plugin sends.

mod base64;
mod dispatch;
mod github;
mod i18n;
mod model;
mod protocol;
mod shots;
mod store;

use openidea_plugin::host::Project;
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Context, Error, Event, Invocation, LogLevel, NotificationAction, NotificationLevel, Plugin,
    StatusItem, host, register_plugin,
};

use crate::model::{Board, Reject, Status, TaskFields, now_ms};

/// The board's tool window; page messages are addressed to it.
pub const VIEW: &str = "board";
/// The dialog's id and page (`web/detail.html`, `[[contributes.dialogs]]`).
pub const DETAIL: &str = "detail";
/// The status bar item the plugin keeps up to date.
pub const STATUS_ITEM: &str = "due";
/// Storage marker: the one-time hint about where the board lives was shown.
pub const ANNOUNCED: &str = "announced";
/// Every command `plugin.toml` declares (a test checks the manifest against it).
pub const COMMANDS: &[&str] = &[
    "open",
    "new-task",
    "send-task",
    "snooze-task",
    "snooze-all",
    "sync-now",
    "connect-github",
    "disconnect-github",
];
/// How far a snooze moves a task.
pub const SNOOZE_MINUTES: u32 = 10;
/// The setting holding the Projects v2 project (`owner/12` or its URL).
pub const SETTING_PROJECT: &str = "sync.project";
/// The setting holding the repositories a pull takes, comma separated.
pub const SETTING_REPOS: &str = "sync.repos";
/// Titles named in one aggregated due reminder.
const REMINDER_TITLES: usize = 5;
/// How many project paths one `@` completion answer carries: the page filters
/// them locally, so this bounds the message, not the search.
const MENTION_FILES: u32 = 2_000;

/// What the dialog is showing: the empty new-task form, or one task. `edit`
/// says the form was asked for from the card menu, so the details open for
/// typing instead of in their rendered preview.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DialogTarget {
    New,
    Task { id: String, edit: bool },
}

impl DialogTarget {
    /// What the page is told to do with the form it gets.
    fn intent(&self) -> &'static str {
        match self {
            Self::New | Self::Task { edit: true, .. } => "edit",
            Self::Task { edit: false, .. } => "view",
        }
    }
}

#[derive(Default)]
pub struct TaskBoard {
    board: Board,
    /// The invoking window's project: the board is kept in its `.openidea`.
    /// `None` for a window without a project (the board is then global).
    project: Option<Project>,
    /// The project root the board (and the pages showing it) belong to.
    scope: String,
    /// The dialog's subject, kept while it is open: its page asks for the form
    /// on load, and a command may switch it to another task.
    dialog: Option<DialogTarget>,
    /// The language the pages were last given, so a change of the IDE language
    /// reaches them instead of waiting for a reload.
    locale: String,
    /// The grants this instance was started with: a missing `secrets` grant
    /// turns the GitHub button into a permissions hint instead of a token hint.
    grants: Vec<String>,
}

impl TaskBoard {
    /// Whether this instance was started with `capability` granted.
    fn granted(&self, capability: &str) -> bool {
        self.grants.iter().any(|grant| grant == capability)
    }

    /// Every entry point starts from what is stored for the invoking window's
    /// project, so several windows never drift apart even though each has its
    /// own instance. The Settings page is re-read here too: a project typed in
    /// while the board is open is picked up by the next click instead of waiting
    /// for a reload.
    ///
    /// `adopt_legacy` is true only for a board-open action (the `open` /
    /// `new-task` commands and an event from the board view): a project without
    /// a board file then takes over the legacy global board once. Background
    /// checks and page-independent commands pass false and read with
    /// [`store::peek`], so a tick can never move the old board into a project
    /// the user did not open it in.
    fn sync(&mut self, project: Option<Project>, adopt_legacy: bool) -> i64 {
        self.project = project;
        if let Some(project) = &self.project {
            match project.root() {
                Ok(root) => self.scope = root,
                Err(error) => {
                    host::log(LogLevel::Warn, &format!("open-task: could not resolve the project root: {error}"));
                    self.project = None;
                    self.scope.clear();
                }
            }
        } else {
            self.scope.clear();
        }
        self.board = if adopt_legacy {
            store::load(self.project.as_ref())
        } else {
            store::peek(self.project.as_ref())
        };
        self.apply_settings();
        now_ms()
    }

    /// Writes the board into the project (or plugin storage without one); a
    /// refused write falls back to what is stored, so the pages never show a
    /// change the plugin could not keep.
    fn save(&mut self) -> bool {
        match store::save(self.project.as_ref(), &self.board) {
            Ok(()) => true,
            Err(error) => {
                host::log(LogLevel::Warn, &format!("open-task: could not save the board: {error}"));
                self.board = store::peek(self.project.as_ref());
                self.toast("error", &i18n::t("msg.error.storage"));
                self.post_state();
                false
            }
        }
    }

    fn post_state(&self) {
        let sources = self.sync_sources();
        let message = protocol::state(&self.board, now_ms(), github::connected(), &sources, &self.scope);
        let _ = host::post_view_message(VIEW, &message);
    }

    fn post_init(&mut self, nonce: Option<&str>) {
        let tag = host::locale();
        let sources = self.sync_sources();
        let message = protocol::init(
            &tag,
            i18n::page_strings(&tag),
            &self.board,
            now_ms(),
            github::connected(),
            &sources,
            &self.scope,
            nonce,
        );
        let _ = host::post_view_message(VIEW, &message);
        self.locale = tag;
    }

    /// Hands the dialog the form it should show: a fresh one, or the task's.
    /// The screenshots of that task follow, one message each (an image is small
    /// enough for the bridge on its own, a page full of them is not).
    fn post_detail(&self, nonce: Option<&str>) {
        let tag = host::locale();
        let strings = i18n::page_strings(&tag);
        let Some(target) = &self.dialog else { return };
        match target {
            DialogTarget::New => {
                let _ = host::post_view_message(
                    DETAIL,
                    &protocol::detail_init(&tag, strings, None, now_ms(), target.intent(), &self.scope, nonce),
                );
            }
            DialogTarget::Task { id, .. } => match self.board.task(id) {
                Some(task) => {
                    let message = protocol::detail_init(
                        &tag,
                        strings,
                        Some(task),
                        now_ms(),
                        target.intent(),
                        &self.scope,
                        nonce,
                    );
                    let _ = host::post_view_message(DETAIL, &message);
                    for reference in shots::refs(&task.details).into_iter().take(shots::MAX_PER_TASK) {
                        if let Some(data) = shots::data_url(&reference) {
                            let _ = host::post_view_message(
                                DETAIL,
                                &protocol::image(&reference, &data, &self.scope),
                            );
                        }
                    }
                }
                None => {
                    let _ = host::post_view_message(DETAIL, &protocol::detail_deleted(&self.scope));
                }
            },
        }
    }

    fn post_task(&self, id: &str) {
        if let Some(task) = self.board.task(id) {
            let _ = host::post_view_message(DETAIL, &protocol::detail_task(task, &self.scope));
        }
    }

    /// Hands the dialog the project's files for its `@` completion. The paths
    /// are relative to the root, which is what the page inserts and the agent
    /// reads afterwards. A page that asks without a project, or after a refused
    /// read, gets an empty list rather than waiting forever.
    fn post_files(&self, tag: &str) {
        let mut paths = Vec::new();
        let mut truncated = false;
        if let Some(project) = &self.project {
            match project.find_files("**/*", MENTION_FILES) {
                Ok(found) => {
                    truncated = found.len() >= MENTION_FILES as usize;
                    let root = project.root().unwrap_or_default();
                    paths = found.iter().filter_map(|path| project_relative(path, &root)).collect();
                }
                Err(error) => {
                    host::log(LogLevel::Warn, &format!("open-task: could not list the project files: {error}"));
                    self.toast_to(DETAIL, "error", &i18n::t_at(tag, "msg.error.files"));
                }
            }
        }
        let _ = host::post_view_message(DETAIL, &protocol::files(&paths, truncated, &self.scope));
    }

    fn toast(&self, level: &str, message: &str) {
        self.toast_to(VIEW, level, message);
    }

    fn toast_to(&self, view: &str, level: &str, message: &str) {
        let _ = host::post_view_message(view, &protocol::toast(level, message, &self.scope));
    }

    /// Keeps the status bar item in the IDE's language. A board belongs to its
    /// project now, so the item counts every open project's board (and the
    /// global board when no project is open).
    fn publish_status(&self) {
        let tag = host::locale();
        let now = now_ms();
        let (total, due) = match host::projects() {
            Ok(projects) if !projects.is_empty() => projects.iter().fold((0, 0), |(total, due), project| {
                let board = store::peek(Some(project));
                (total + board.total(), due + board.overdue_count(now))
            }),
            _ => {
                let board = store::peek(None);
                (board.total(), board.overdue_count(now))
            }
        };
        let total_text = total.to_string();
        let due_text = due.to_string();
        let text = if due > 0 {
            i18n::fmt_at(&tag, "msg.status.due", &[("total", &total_text), ("due", &due_text)])
        } else {
            i18n::fmt_at(&tag, "msg.status.idle", &[("total", &total_text)])
        };
        host::set_status_item(
            STATUS_ITEM,
            &StatusItem {
                text,
                tooltip: Some(i18n::t_at(&tag, "msg.status.tooltip")),
                command: Some("open".to_owned()),
            },
        );
    }

    fn reject_text(&self, tag: &str, reject: Reject) -> String {
        match reject {
            Reject::EmptyTitle => i18n::t_at(tag, "msg.error.titleRequired"),
            Reject::TitleTooLong => {
                i18n::fmt_at(tag, "msg.error.titleTooLong", &[("n", &model::MAX_TITLE_CHARS.to_string())])
            }
            Reject::DetailsTooLong => {
                i18n::fmt_at(tag, "msg.error.detailsTooLong", &[("n", &model::MAX_DETAILS_CHARS.to_string())])
            }
            Reject::TooManyTasks => i18n::fmt_at(tag, "msg.error.tooMany", &[("n", &model::MAX_TASKS.to_string())]),
            Reject::NotFound => i18n::t_at(tag, "msg.error.noTask"),
        }
    }

    /// One balloon per batch of due tasks, then silence: `notified_at` keeps a
    /// later tick (or another window) from reminding again. Each project's
    /// balloon is targeted at that project's window, so its buttons act on the
    /// board the task belongs to.
    fn remind(now: i64) {
        let tag = host::locale();
        match host::projects() {
            Ok(projects) if !projects.is_empty() => {
                for project in &projects {
                    let board = store::peek(Some(project));
                    Self::remind_board(Some(project), board, now, &tag);
                }
            }
            _ => {
                let board = store::peek(None);
                Self::remind_board(None, board, now, &tag);
            }
        }
    }

    fn remind_board(project: Option<&Project>, mut board: Board, now: i64, tag: &str) {
        let pending = board.reminders(now);
        if pending.is_empty() {
            return;
        }
        let ids: Vec<String> = pending.iter().map(|task| task.id.clone()).collect();
        let (title, body, actions) = if let [task] = pending.as_slice() {
            (
                i18n::t_at(tag, "msg.reminder.title"),
                task.title.clone(),
                vec![
                    NotificationAction::new(i18n::t_at(tag, "msg.reminder.send"), "send-task")
                        .argument(task.id.as_str()),
                    NotificationAction::new(i18n::t_at(tag, "msg.reminder.snooze"), "snooze-task")
                        .argument(task.id.as_str()),
                    NotificationAction::new(i18n::t_at(tag, "msg.reminder.open"), "open")
                        .argument(task.id.as_str()),
                ],
            )
        } else {
            (
                i18n::fmt_at(tag, "msg.reminder.titleMany", &[("n", &ids.len().to_string())]),
                pending.iter().take(REMINDER_TITLES).map(|task| task.title.as_str()).collect::<Vec<_>>().join("\n"),
                vec![
                    NotificationAction::new(i18n::t_at(tag, "msg.reminder.openBoard"), "open").argument("due"),
                    NotificationAction::new(i18n::t_at(tag, "msg.reminder.snoozeAll"), "snooze-all"),
                ],
            )
        };
        let shown = match project {
            Some(project) => project.notify(NotificationLevel::Warning, &title, &body, &actions),
            None => host::notify_with_actions(NotificationLevel::Warning, &title, &body, &actions),
        };
        if let Err(error) = shown {
            host::log(LogLevel::Warn, &format!("open-task: could not show the due reminder: {error}"));
        }
        board.mark_notified(now, &ids);
        let _ = store::save(project, &board);
    }

    /// Points the dialog at `target` and brings it up. The message goes first:
    /// an open dialog switches to the new subject instead of staying on the old
    /// one (the host ignores a reveal of an already-open dialog), and a dialog
    /// whose page still has to load asks for the form itself with `ready`.
    fn open_dialog(&mut self, target: DialogTarget) -> Result<(), Error> {
        self.dialog = Some(target);
        self.post_detail(None);
        host::reveal_view(DETAIL)
    }

    fn handle_board(&mut self, text: &str, tag: &str, ctx: &Invocation) {
        use protocol::PageMessage;
        let message = match protocol::parse(text) {
            Ok(message) => message,
            Err(error) => {
                host::log(LogLevel::Warn, &format!("open-task: unreadable board message: {error}"));
                self.toast("error", &i18n::t_at(tag, "msg.error.badRequest"));
                return;
            }
        };
        match message {
            PageMessage::Ready(nonce) => self.post_init(nonce.as_deref()),
            PageMessage::State => self.post_state(),
            PageMessage::ClearDone => {
                let now = now_ms();
                let removed = self.board.clear_done(now);
                if removed > 0 {
                    let saved = self.save();
                    self.post_state();
                    self.publish_status();
                    if saved {
                        self.toast("info", &i18n::fmt_at(tag, "msg.info.cleared", &[("n", &removed.to_string())]));
                    }
                } else {
                    self.post_state();
                }
            }
            PageMessage::Move { id, status, before } => {
                match self.board.move_task(now_ms(), &id, status, before.as_deref()) {
                    Ok(()) => {
                        self.save();
                        self.post_state();
                        self.publish_status();
                        // An open form follows the card's new column.
                        self.post_task(&id);
                    }
                    Err(_) => self.toast("error", &i18n::t_at(tag, "msg.error.noTask")),
                }
            }
            PageMessage::Detail(id) => self.open_card(tag, id, false),
            PageMessage::Edit(id) => self.open_card(tag, id, true),
            PageMessage::Send(id) => self.send_to_agent(VIEW, tag, &id, now_ms(), ctx.project().is_some()),
            PageMessage::Delete(id) => self.delete_card(tag, &id),
            PageMessage::NewTask => {
                if let Err(error) = self.open_dialog(DialogTarget::New) {
                    host::log(LogLevel::Warn, &format!("open-task: could not open the new-task dialog: {error}"));
                }
            }
            PageMessage::SyncNow { repo } => {
                let feedback = self.sync_now(tag, repo);
                self.toast(feedback.level(), feedback.text());
            }
            PageMessage::Connect => {
                let feedback = self.connect(tag);
                self.toast(feedback.level(), feedback.text());
                self.post_state();
            }
            _ => self.toast("error", &i18n::t_at(tag, "msg.error.badRequest")),
        }
    }

    /// A card was activated, by a click on it or by the menu's two entries:
    /// bring the dialog up on that task, in reading or editing intent.
    fn open_card(&mut self, tag: &str, id: String, edit: bool) {
        if self.board.task(&id).is_none() {
            self.toast("error", &i18n::t_at(tag, "msg.error.noTask"));
            return;
        }
        if let Err(error) = self.open_dialog(DialogTarget::Task { id, edit }) {
            host::log(LogLevel::Warn, &format!("open-task: could not open the detail dialog: {error}"));
        }
    }

    /// The card menu's hand-off and the dialog's send button are the same
    /// action; only the page the feedback is reported on differs.
    fn send_to_agent(&mut self, view: &str, tag: &str, id: &str, now: i64, project_open: bool) {
        let outcome = dispatch::send_task(&mut self.board, now, id, project_open, tag);
        if outcome.sent {
            self.save();
        }
        self.post_state();
        self.publish_status();
        self.post_task(id);
        self.toast_to(view, outcome.feedback.level(), outcome.feedback.text());
    }

    /// The card menu's delete: the card goes, and a dialog showing it closes
    /// before it can autosave into a task that no longer exists.
    fn delete_card(&mut self, tag: &str, id: &str) {
        if !self.board.delete(now_ms(), id) {
            self.toast("error", &i18n::t_at(tag, "msg.error.noTask"));
            return;
        }
        let saved = self.save();
        self.post_state();
        self.publish_status();
        if !saved {
            return;
        }
        if matches!(&self.dialog, Some(DialogTarget::Task { id: open, .. }) if open == id) {
            let _ = host::post_view_message(DETAIL, &protocol::detail_deleted(&self.scope));
            self.dialog = None;
        }
        self.toast("info", &i18n::t_at(tag, "msg.info.deleted"));
    }

    fn handle_dialog(&mut self, text: &str, now: i64, project_open: bool, tag: &str) {
        use protocol::PageMessage;
        let message = match protocol::parse(text) {
            Ok(message) => message,
            Err(error) => {
                host::log(LogLevel::Warn, &format!("open-task: unreadable detail message: {error}"));
                self.toast_to(DETAIL, "error", &i18n::t_at(tag, "msg.error.badRequest"));
                return;
            }
        };
        match message {
            PageMessage::Ready(nonce) => self.post_detail(nonce.as_deref()),
            PageMessage::Create(edit) => match self.board.create(now, fields_of(edit)) {
                Ok(id) => {
                    let saved = self.save();
                    self.post_state();
                    self.publish_status();
                    if saved {
                        self.dialog = Some(DialogTarget::Task { id: id.clone(), edit: true });
                        if let Some(task) = self.board.task(&id).cloned() {
                            let _ = host::post_view_message(
                                DETAIL,
                                &protocol::detail_created(&task, &self.scope),
                            );
                        }
                        self.toast_to(DETAIL, "info", &i18n::t_at(tag, "msg.info.created"));
                    }
                }
                Err(reject) => self.toast_to(DETAIL, "error", &self.reject_text(tag, reject)),
            },
            PageMessage::Update { id, edit } => match self.board.update(now, &id, fields_of(edit)) {
                Ok(()) => {
                    // Autosave: a write that failed already said so.
                    self.save();
                    self.post_state();
                    self.publish_status();
                    self.post_task(&id);
                }
                Err(reject) => self.toast_to(DETAIL, "error", &self.reject_text(tag, reject)),
            },
            PageMessage::Delete(id) => {
                if self.board.delete(now, &id) {
                    self.save();
                    self.post_state();
                    self.publish_status();
                    let _ = host::post_view_message(DETAIL, &protocol::detail_deleted(&self.scope));
                    self.dialog = None;
                } else {
                    self.toast_to(DETAIL, "error", &i18n::t_at(tag, "msg.error.noTask"));
                }
            }
            PageMessage::Send(id) => self.send_to_agent(DETAIL, tag, &id, now, project_open),
            PageMessage::Snooze { id, minutes } => {
                let minutes = minutes.unwrap_or(SNOOZE_MINUTES).clamp(1, 24 * 60);
                let feedback = dispatch::snooze(&mut self.board, now, &id, minutes, tag);
                self.save();
                self.post_state();
                self.publish_status();
                self.post_task(&id);
                self.toast_to(DETAIL, feedback.level(), feedback.text());
            }
            PageMessage::OpenUrl(url) => {
                // A link in the rendered details. The page only makes http(s)
                // links, and the host refuses anything else itself; this guard
                // keeps a stray message from asking at all.
                let url = url.trim();
                if url.starts_with("http://") || url.starts_with("https://") {
                    if let Err(error) = host::open_url(url) {
                        host::log(LogLevel::Warn, &format!("open-task: could not open {url}: {error}"));
                    }
                } else {
                    host::log(LogLevel::Warn, &format!("open-task: refusing to open {url}"));
                }
            }
            PageMessage::PasteImage(data_url) => self.paste_image(&data_url, tag),
            PageMessage::Files => self.post_files(tag),
            PageMessage::ResolveConflict { id, take } => {
                let take_remote = take.trim().eq_ignore_ascii_case("remote");
                if github::resolve_conflict(&mut self.board, now, &id, take_remote) {
                    self.save();
                    self.post_state();
                    self.post_task(&id);
                    self.toast_to(DETAIL, "info", &i18n::t_at(tag, "msg.info.conflictResolved"));
                } else {
                    self.toast_to(DETAIL, "error", &i18n::t_at(tag, "msg.error.noConflict"));
                }
            }
            _ => self.toast_to(DETAIL, "error", &i18n::t_at(tag, "msg.error.badRequest")),
        }
    }

    /// Stores a screenshot pasted into the details field and hands the page the
    /// reference to insert. The page also counts its own references; the open
    /// task's stored ones are checked here again, because a page is not the
    /// authority over what the plugin keeps.
    fn paste_image(&mut self, data_url: &str, tag: &str) {
        let target = match &self.dialog {
            Some(DialogTarget::Task { id, .. }) => Some(id.clone()),
            _ => None,
        };
        if let Some(id) = &target
            && self.board.task(id).is_some_and(|task| shots::refs(&task.details).len() >= shots::MAX_PER_TASK)
        {
            self.toast_to(
                DETAIL,
                "error",
                &i18n::fmt_at(tag, "msg.error.imageTooMany", &[("n", &shots::MAX_PER_TASK.to_string())]),
            );
            return;
        }
        let (extension, bytes) = match shots::decode(data_url) {
            Ok((extension, bytes)) => (extension, bytes),
            Err(shots::ImageReject::NotImage) => {
                self.toast_to(DETAIL, "error", &i18n::t_at(tag, "msg.error.imageType"));
                return;
            }
            Err(shots::ImageReject::TooLarge) => {
                let limit = (shots::MAX_BYTES / 1024).to_string();
                self.toast_to(DETAIL, "error", &i18n::fmt_at(tag, "msg.error.imageTooLarge", &[("n", &limit)]));
                return;
            }
        };
        let prefix = target.unwrap_or_else(|| "new".to_owned());
        match shots::save(&prefix, extension, &bytes, now_ms()) {
            Ok((reference, shown)) => {
                let _ = host::post_view_message(
                    DETAIL,
                    &protocol::image_added(&reference, &shown, &self.scope),
                );
            }
            Err(error) => {
                host::log(LogLevel::Warn, &format!("open-task: could not store the screenshot: {error}"));
                self.toast_to(DETAIL, "error", &i18n::t_at(tag, "msg.error.imageStore"));
            }
        }
    }

    /// The repositories the sync menu can offer for this board: the project it
    /// lives in and the folders attached to it. A Projects v2 board is configured
    /// explicitly, so it has no repository choice.
    fn sync_sources(&self) -> Vec<github::SyncSource> {
        if github::parse_project(self.board.sync.config.project.trim()).is_some() {
            return Vec::new();
        }
        github::sources(&self.board, self.project.as_ref())
    }

    /// The board project's own GitHub remote; never another window's.
    fn repo_hint(&self) -> String {
        project_repo(self.project.as_ref())
    }

    /// The GitHub button: pull the issues of the project the board lives in.
    /// When folders are attached to it (or it has no GitHub remote of its own
    /// but the attached ones do), the page offers them and the user picks.
    /// `picked` is the `owner/repo` (or repository URL) the page's sync-source
    /// menu sent; it is remembered on the board, so the next click does not ask
    /// again and never falls back to another project.
    fn sync_now(&mut self, tag: &str, picked: Option<String>) -> dispatch::Feedback {
        if let Some(raw) = picked.as_deref() {
            let Some(repo) = github::parse_repo_input(raw) else {
                return dispatch::Feedback::Error(i18n::t_at(tag, "msg.error.syncSource"));
            };
            if repo != self.board.sync.config.repo {
                self.board.sync.config.repo = repo;
                let _ = store::save(self.project.as_ref(), &self.board);
            }
        }
        if !self.granted("secrets") {
            return dispatch::Feedback::Error(i18n::t_at(tag, "msg.error.syncDenied"));
        }
        if !github::connected() {
            return dispatch::Feedback::Info(i18n::t_at(tag, "msg.sync.needToken"));
        }

        // A Projects v2 board is configured explicitly and is what it is: pull
        // it, narrowed to the open project (or to the repository picked earlier).
        let configured = self.board.sync.config.project.trim().to_owned();
        let chosen = self.board.sync.config.repo.trim().to_owned();
        if github::parse_project(&configured).is_some() {
            let filter = if chosen.is_empty() { self.repo_hint() } else { chosen };
            return self.run_sync(now_ms(), tag, &filter);
        }
        // A repository already picked for this board: follow it without asking.
        if !chosen.is_empty() {
            return self.run_sync(now_ms(), tag, &chosen);
        }
        // A repository URL in the project field names its own source.
        if let Some(repo) = github::parse_repo_input(&configured) {
            return self.run_sync(now_ms(), tag, &repo);
        }

        // No choice on record yet. The board follows the checkout it lives in;
        // the settings are not a source while a checkout exists, so a list meant
        // for one project can never pull another project's issues here.
        let sources = self.sync_sources();
        let checkouts = sources.iter().filter(|source| source.checkout).count();
        if checkouts > 1 {
            let _ = host::post_view_message(VIEW, &protocol::sync_choose(&sources, &self.scope));
            return dispatch::Feedback::Info(i18n::t_at(tag, "msg.sync.choose"));
        }
        if let Some(source) = sources.iter().find(|source| source.checkout) {
            let repo = source.repo.clone();
            self.board.sync.config.repo = repo.clone();
            let _ = store::save(self.project.as_ref(), &self.board);
            self.post_state();
            return self.run_sync(now_ms(), tag, &repo);
        }
        // No checkout anywhere: the `sync.repos` list decides, and when that is
        // empty too the pull itself names the settings to fill in.
        self.run_sync(now_ms(), tag, "")
    }

    /// One pull: read the project page by page, tell the page how far it got,
    /// and answer with the line the toast shows. Nothing is reported as an
    /// error the board cannot recover from: the next click simply tries again.
    fn run_sync(&mut self, now: i64, tag: &str, repo_hint: &str) -> dispatch::Feedback {
        if !self.granted("secrets") {
            return dispatch::Feedback::Error(i18n::t_at(tag, "msg.error.syncDenied"));
        }
        if !github::connected() {
            return dispatch::Feedback::Info(i18n::t_at(tag, "msg.sync.needToken"));
        }
        let _ = host::post_view_message(VIEW, &protocol::sync_start(&self.scope));
        let mut failure = None;
        let scope = self.scope.clone();
        let counts = {
            let project = self.project.as_ref();
            let board = &mut self.board;
            let mut progress = |page: u32| {
                let _ = host::post_view_message(VIEW, &protocol::sync_progress(page, &scope));
            };
            match github::run(board, now, repo_hint, project, &mut progress) {
                Ok(counts) => counts,
                Err(error) => {
                    board.sync.last_error = Some(error.message(tag));
                    let _ = store::save(project, board);
                    failure = Some(error);
                    github::Counts::default()
                }
            }
        };
        self.post_state();
        self.publish_status();

        let Some(error) = failure else {
            let _ = host::post_view_message(VIEW, &protocol::sync_done(&counts, &self.scope));
            let text = if counts.quiet() {
                i18n::t_at(tag, "msg.sync.quiet")
            } else {
                i18n::fmt_at(
                    tag,
                    "msg.sync.done",
                    &[
                        ("added", &counts.added.to_string()),
                        ("updated", &counts.updated.to_string()),
                        ("conflicts", &counts.conflicts.to_string()),
                    ],
                )
            };
            return dispatch::Feedback::Info(text);
        };

        let message = error.message(tag);
        let _ = host::post_view_message(VIEW, &protocol::sync_failed(&message, &self.scope));
        // A missing project setting is a prompt, not a failure worth a warning.
        let level = if matches!(error, github::Failure::NotConnected | github::Failure::Config) {
            LogLevel::Info
        } else {
            LogLevel::Warn
        };
        host::log(level, &format!("open-task: sync stopped: {message}"));
        dispatch::Feedback::Error(message)
    }

    /// Checks the token the user stored under Settings › Plugins › Task Board ›
    /// Secrets and remembers whose it is, so the button switches to Pull. The
    /// token itself never passes through the plugin. Without one this says where
    /// to put it instead of asking for it.
    fn connect(&mut self, tag: &str) -> dispatch::Feedback {
        if !self.granted("secrets") {
            return dispatch::Feedback::Error(i18n::t_at(tag, "msg.error.syncDenied"));
        }
        if !github::connected() {
            return dispatch::Feedback::Info(i18n::t_at(tag, "msg.sync.needToken"));
        }
        let login = match github::viewer_login() {
            Ok(login) => login,
            Err(error) => return dispatch::Feedback::Error(error.message(tag)),
        };
        // A new token can belong to another account: resolve the project again
        // on the next pull instead of reusing the cached node id. The token is
        // left in place even when GitHub refuses it, so the user can replace it
        // under Settings instead of typing it again.
        self.board.sync.config.login = Some(login.clone());
        self.board.sync.config.project_id = None;
        self.board.sync.config.project_title = None;
        let _ = store::save(self.project.as_ref(), &self.board);
        dispatch::Feedback::Info(i18n::fmt_at(tag, "msg.sync.connected", &[("login", &login)]))
    }

    /// Forgets the token; the cards stay, they just stop following GitHub.
    fn disconnect(&mut self, tag: &str) -> dispatch::Feedback {
        let _ = host::secret_delete(github::TOKEN_SECRET);
        self.board.sync.config.login = None;
        self.post_state();
        dispatch::Feedback::Info(i18n::t_at(tag, "msg.sync.disconnected"))
    }

    /// Reads the two source settings on every entry point. A value the user
    /// typed wins over what the board stored, and clearing a field clears the
    /// stored value too, so the empty Projects v2 board setting really switches
    /// to repository issues. A repository picked in the toolbar menu is a board
    /// choice; changing either setting clears it so the new setting is visible.
    fn apply_settings(&mut self) {
        let project = host::setting_string(SETTING_PROJECT).unwrap_or_default().trim().to_owned();
        let filter = host::setting_string(SETTING_REPOS).unwrap_or_default().trim().to_owned();
        let mut changed = false;
        if project != self.board.sync.config.project.trim() {
            self.board.sync.config.project = project;
            // A different project invalidates the resolved node id.
            self.board.sync.config.project_id = None;
            self.board.sync.config.project_title = None;
            self.board.sync.config.repo.clear();
            changed = true;
        }
        if filter != self.board.sync.config.repo_filter.trim() {
            self.board.sync.config.repo_filter = filter;
            self.board.sync.config.repo.clear();
            changed = true;
        }
        if changed {
            let _ = store::save(self.project.as_ref(), &self.board);
        }
    }

    /// Since the last message: a tick reaches them within a minute.
    fn refresh_locale(&mut self) {
        if host::locale() != self.locale {
            self.post_init(None);
            self.post_detail(None);
        }
    }

    /// OpenIDEA decides whether a tool window is open, and a plugin cannot open
    /// one from activation (there is no window there). So the board is docked
    /// where it belongs and introduced once: a balloon with a button that runs
    /// `open`, the same command the lower-left tool window button and the status
    /// item use.
    fn announce_once(&self) {
        if matches!(host::storage::get(ANNOUNCED), Ok(Some(_))) {
            return;
        }
        let tag = host::locale();
        let action = NotificationAction::new(i18n::t_at(&tag, "msg.welcome.open"), "open");
        let shown = host::notify_with_actions(
            NotificationLevel::Info,
            &i18n::t_at(&tag, "msg.welcome.title"),
            &i18n::t_at(&tag, "msg.welcome.body"),
            &[action],
        );
        // Mark it only when the balloon was accepted, so a refused one gets
        // another chance the next time the plugin starts.
        if shown.is_ok() {
            let _ = host::storage::set(ANNOUNCED, "1");
        }
    }
}

fn fields_of(edit: protocol::EditRequest) -> TaskFields {
    TaskFields {
        title: edit.title,
        details: edit.details,
        status: edit.status.as_deref().and_then(Status::parse),
        execute_at: edit.execute_at,
    }
}

/// `path` relative to `root`, `/`-separated; `None` when it is not below it.
/// The host hands both as `/` paths, but a Windows root may carry a trailing
/// separator, and the page must never see one.
fn project_relative(path: &str, root: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return None;
    }
    let rest = path.strip_prefix(root)?.strip_prefix('/')?;
    (!rest.is_empty()).then(|| rest.to_owned())
}

/// The open project's GitHub `owner/repo`, used as the default repository
/// filter and as the source of the linked-project lookup when no repository has
/// been picked. A non-GitHub remote yields nothing: it cannot stand for GitHub.
fn project_repo(project: Option<&Project>) -> String {
    let Some(project) = project else { return String::new() };
    match project.vcs_remotes() {
        Ok(remotes) => github::repo_from_remotes(&remotes),
        Err(error) => {
            host::log(LogLevel::Debug, &format!("open-task: no repository remotes to suggest: {error}"));
            String::new()
        }
    }
}

impl Plugin for TaskBoard {
    fn activate(&mut self, ctx: &Context) -> Result<(), Error> {
        self.grants = ctx.capabilities.clone();
        self.sync(None, false);
        self.locale = host::locale();
        self.publish_status();
        self.announce_once();
        Ok(())
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        // Only the two commands that bring the board up adopt the legacy
        // board; the others read what is stored and never move it.
        let adopt_legacy = matches!(id, "open" | "new-task");
        let now = self.sync(ctx.project(), adopt_legacy);
        let tag = host::locale();
        self.refresh_locale();
        match id {
            "open" => {
                host::reveal_view(VIEW)?;
                if let Some(task) = arg.filter(|arg| !arg.is_empty() && *arg != "due") {
                    if self.board.task(task).is_some()
                        && let Err(error) = self.open_dialog(DialogTarget::Task { id: task.to_owned(), edit: false })
                    {
                        host::log(LogLevel::Warn, &format!("open-task: could not open the detail dialog: {error}"));
                    }
                }
                Ok(None)
            }
            "new-task" => {
                host::reveal_view(VIEW)?;
                if let Err(error) = self.open_dialog(DialogTarget::New) {
                    host::log(LogLevel::Warn, &format!("open-task: could not open the new-task dialog: {error}"));
                }
                Ok(None)
            }
            "send-task" => {
                let Some(task) = arg.filter(|arg| !arg.is_empty()) else {
                    return Ok(Some(i18n::t_at(&tag, "msg.error.noTask")));
                };
                let outcome = dispatch::send_task(&mut self.board, now, task, ctx.project().is_some(), &tag);
                if outcome.sent {
                    self.save();
                }
                self.post_state();
                self.publish_status();
                self.post_task(task);
                Ok(Some(outcome.feedback.text().to_owned()))
            }
            "snooze-task" => {
                let Some(task) = arg.filter(|arg| !arg.is_empty()) else {
                    return Ok(Some(i18n::t_at(&tag, "msg.error.noTask")));
                };
                let feedback = dispatch::snooze(&mut self.board, now, task, SNOOZE_MINUTES, &tag);
                self.save();
                self.post_state();
                self.publish_status();
                self.post_task(task);
                Ok(Some(feedback.text().to_owned()))
            }
            "snooze-all" => {
                let moved = self.board.snooze_due(now, SNOOZE_MINUTES);
                if moved > 0 {
                    self.save();
                    self.post_state();
                    self.publish_status();
                    return Ok(Some(i18n::fmt_at(
                        &tag,
                        "msg.info.snoozedAll",
                        &[("n", &moved.to_string()), ("minutes", &SNOOZE_MINUTES.to_string())],
                    )));
                }
                Ok(Some(i18n::t_at(&tag, "msg.info.nothingDue")))
            }
            "sync-now" => {
                let feedback = self.sync_now(&tag, None);
                self.toast(feedback.level(), feedback.text());
                Ok(Some(feedback.text().to_owned()))
            }
            "connect-github" => {
                let feedback = self.connect(&tag);
                self.toast(feedback.level(), feedback.text());
                self.post_state();
                Ok(Some(feedback.text().to_owned()))
            }
            "disconnect-github" => {
                let feedback = self.disconnect(&tag);
                self.toast(feedback.level(), feedback.text());
                Ok(Some(feedback.text().to_owned()))
            }
            _ => Err(Error::NotFound(format!("command {id}"))),
        }
    }

    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        if !events.iter().any(|event| matches!(event, Event::Scheduled)) {
            return;
        }
        let now = now_ms();
        self.refresh_locale();
        self.publish_status();
        Self::remind(now);
    }
}

impl Views for TaskBoard {
    fn render(&mut self, _view: &str, _viewport: Option<Viewport>, _ctx: &Invocation) -> Result<View, Error> {
        // Both surfaces are web pages: the host never asks for a declarative
        // body, and this answer only covers a host that asks anyway.
        Ok(View::message("Task Board"))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        if view != VIEW && view != DETAIL {
            return Ok(());
        }
        let closed = event.closed();
        // A live board page is the board being open: this is where a project
        // without a board file takes over the legacy global board. The dialog
        // only reads.
        let adopt_legacy = view == VIEW && !closed;
        let now = self.sync(ctx.project(), adopt_legacy);
        let tag = host::locale();
        self.refresh_locale();
        if view == DETAIL && closed {
            // The dialog was closed: forget its subject, so the next `ready`
            // does not reopen something stale.
            self.dialog = None;
            return Ok(());
        }
        let ViewEvent::Message(text) = event else {
            return Ok(());
        };
        if view == DETAIL {
            self.handle_dialog(&text, now, ctx.project().is_some(), &tag);
        } else {
            self.handle_board(&text, &tag, ctx);
        }
        Ok(())
    }
}

register_plugin!(TaskBoard, views);

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use openidea_plugin::mock::MockHost;
    use serde_json::Value;

    /// The capabilities the board now needs: project storage plus the optional
    /// GitHub and Agent grants most tests use.
    fn test_host() -> MockHost {
        MockHost::install().with_capabilities(&[
            "storage",
            "project.read",
            "project.write",
            "ide.commands",
            "secrets",
            "vcs.read",
            "net:api.github.com",
        ])
    }

    fn activate(host: &MockHost) -> TaskBoard {
        // Most tests count balloons; the first-run hint would add one.
        let _ = openidea_plugin::host::storage::set(ANNOUNCED, "1");
        let mut plugin = TaskBoard::default();
        Plugin::activate(&mut plugin, &host.context("open-task")).unwrap();
        plugin
    }

    fn page(host: &MockHost, plugin: &mut TaskBoard, view: &str, message: &str) {
        Views::handle(plugin, view, ViewEvent::Message(message.to_owned()), &host.invocation()).unwrap();
    }

    fn board(host: &MockHost, plugin: &mut TaskBoard, message: &str) {
        page(host, plugin, VIEW, message);
    }

    fn dialog(host: &MockHost, plugin: &mut TaskBoard, message: &str) {
        page(host, plugin, DETAIL, message);
    }

    fn close_dialog(host: &MockHost, plugin: &mut TaskBoard) {
        Views::handle(
            plugin,
            DETAIL,
            ViewEvent::Other { kind: "closed".into(), data: "{}".into() },
            &host.invocation(),
        )
        .unwrap();
    }

    fn messages_of(host: &MockHost, view: &str) -> Vec<Value> {
        host.view_messages()
            .into_iter()
            .filter(|(target, _)| target == view)
            .map(|(_, message)| serde_json::from_str(&message).expect("pages receive JSON"))
            .collect()
    }

    fn latest_of(host: &MockHost, view: &str, op: &str) -> Option<Value> {
        messages_of(host, view).into_iter().rev().find(|message| message["op"].as_str() == Some(op))
    }

    fn stored_board(host: &MockHost) -> Value {
        if let Some(project) = host.invocation().project()
            && let Ok(json) = project.read_file(store::PROJECT_FILE)
        {
            return serde_json::from_str(&json).unwrap();
        }
        let json = host.storage().get(store::KEY).cloned().expect("the board is saved");
        serde_json::from_str(&json).unwrap()
    }

    fn send_calls(host: &MockHost) -> Rc<RefCell<Vec<Option<String>>>> {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&calls);
        host.on_command(dispatch::AGENT_ACTION, move |argument| {
            recorded.borrow_mut().push(argument.map(str::to_owned));
            Ok(None)
        });
        calls
    }

    /* --------------------------------------------------------- GitHub pull */

    /// A host that can talk to GitHub: the first request resolves the project
    /// (the plugin caches its node id), the second answers the issues.
    fn github_host(items: &str) -> MockHost {
        let host =
            test_host().with_capabilities(&[
                "storage",
                "project.read",
                "project.write",
                "secrets",
                "vcs.read",
                "net:api.github.com",
            ]);
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        host.set_setting(SETTING_PROJECT, "\"acme/7\"");
        let resolve = r#"{"data":{"organization":{"projectV2":{"id":"PVT_1","title":"Acme Roadmap"}},"user":null}}"#.to_owned();
        let page = format!(
            r#"{{"data":{{"node":{{"items":{{"totalCount":1,"pageInfo":{{"hasNextPage":false,"endCursor":""}},
              "nodes":[{items}]}}}}}}}}"#
        );
        let pages = Rc::new(RefCell::new(vec![resolve, page]));
        let queue = Rc::clone(&pages);
        host.on_fetch(move |_| {
            let mut pages = queue.borrow_mut();
            let body = if pages.len() > 1 { pages.remove(0) } else { pages[0].clone() };
            Ok(openidea_plugin::HttpResponse { status: 200, headers: Vec::new(), body: body.into_bytes() })
        });
        host
    }

    fn an_issue() -> String {
        r#"{"id":"PVTI_1","isArchived":false,"content":{"__typename":"Issue","number":1,"title":"Pulled from GitHub","body":"details from the issue","state":"OPEN","url":"https://github.com/acme/api/issues/1","updatedAt":"2024-01-01T12:00:00Z","repository":{"nameWithOwner":"acme/api"}},"status":{"name":"In Progress"}}"#.to_owned()
    }

    /// The button asks once and the board shows the cards it pulled.
    #[test]
    fn the_button_pulls_the_project_into_the_board() {
        let host = github_host(&an_issue());
        let mut plugin = activate(&host);

        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);

        let tasks = latest_of(&host, VIEW, "state").unwrap()["tasks"].as_array().unwrap().clone();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["title"].as_str(), Some("Pulled from GitHub"));
        assert_eq!(tasks[0]["status"].as_str(), Some("doing"), "In Progress lands in the middle column");
        assert_eq!(tasks[0]["external"]["repo"].as_str(), Some("acme/api"));
        assert_eq!(tasks[0]["external"]["number"].as_u64(), Some(1));
        assert!(latest_of(&host, VIEW, "sync-start").is_some(), "the page is told a pull started");
        let done = latest_of(&host, VIEW, "sync-done").expect("a finished pull says what it changed");
        assert_eq!(done["added"].as_u64(), Some(1));
        let toast = latest_of(&host, VIEW, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("info"));
        assert!(toast["message"].as_str().unwrap().contains('1'));
        // The board keeps the token out of its own storage.
        assert!(!stored_board(&host).to_string().contains("t0ken"));
    }

    /// With no Projects v2 board set, the button follows the open repository's
    /// issues; the origin supplies owner/repo, not a project number.
    #[test]
    fn the_button_pulls_the_repository_issues_when_no_project_is_set() {
        let host = test_host();
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        host.set_vcs_remotes(&[("origin", "git@github.com:acme/api.git")]);
        host.set_setting(SETTING_PROJECT, "\"\"");
        host.on_fetch(|_| {
            Ok(openidea_plugin::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"data":{"repository":{"issues":{"totalCount":1,"pageInfo":{"hasNextPage":false,"endCursor":""},"nodes":[{"id":"I_1","number":41,"title":"From the issues page","body":"repo issue","state":"OPEN","url":"https://github.com/acme/api/issues/41","updatedAt":"2024-01-01T12:00:00Z","labels":{"nodes":[{"name":"in progress"}]}}]}}}}"#.to_vec(),
            })
        });
        let mut plugin = activate(&host);

        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);

        let tasks = latest_of(&host, VIEW, "state").unwrap()["tasks"].as_array().unwrap().clone();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["title"].as_str(), Some("From the issues page"));
        assert_eq!(tasks[0]["status"].as_str(), Some("doing"), "the in-progress label lands in the middle column");
        assert_eq!(tasks[0]["external"]["repo"].as_str(), Some("acme/api"));
        assert_eq!(tasks[0]["external"]["number"].as_u64(), Some(41));
        assert_eq!(latest_of(&host, VIEW, "sync-done").unwrap()["added"].as_u64(), Some(1));
        assert_eq!(latest_of(&host, VIEW, "state").unwrap()["sync"]["project"].as_str(), Some("acme/api"));
    }


    /// The token lives in Settings › Plugins › Task Board › Secrets; the
    /// Connect command only asks GitHub whose token it is.
    /// A repository URL pasted into the project field is a repository source,
    /// not a reason to refuse the pull.
    #[test]
    fn a_repository_url_in_the_project_setting_pulls_its_issues() {
        let host = test_host();
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        host.set_setting(SETTING_PROJECT, "\"https://github.com/thridhero/task-board-plugin\"");
        host.on_fetch(|_| {
            Ok(openidea_plugin::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"data":{"repository":{"issues":{"totalCount":1,"pageInfo":{"hasNextPage":false,"endCursor":""},"nodes":[{"id":"I_1","number":1,"title":"From a pasted URL","body":"repo issue","state":"OPEN","url":"https://github.com/thridhero/task-board-plugin/issues/1","updatedAt":"2024-01-01T12:00:00Z","labels":{"nodes":[]}}]}}}}"#.to_vec(),
            })
        });
        let mut plugin = activate(&host);

        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);

        let tasks = latest_of(&host, VIEW, "state").unwrap()["tasks"].as_array().unwrap().clone();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["title"].as_str(), Some("From a pasted URL"));
        assert_eq!(latest_of(&host, VIEW, "sync-done").unwrap()["added"].as_u64(), Some(1));
        assert_eq!(
            latest_of(&host, VIEW, "state").unwrap()["sync"]["project"].as_str(),
            Some("thridhero/task-board-plugin")
        );
    }

    /// One repository's issues, as the page asks for them: an empty connection.
    fn empty_issues_page() -> openidea_plugin::HttpResponse {
        openidea_plugin::HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"data":{"repository":{"issues":{"totalCount":0,"pageInfo":{"hasNextPage":false,"endCursor":""},"nodes":[]}}}}"#.to_vec(),
        }
    }

    /// The repository the request is for, read from the GraphQL body.
    fn pulled_repository(request: &openidea_plugin::HttpRequest) -> String {
        let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or(b"")).to_owned();
        body.match_indices(r#""name":""#)
            .map(|(at, tag)| &body[at + tag.len()..])
            .find_map(|rest| rest.split('"').next())
            .unwrap_or_default()
            .to_owned()
    }

    /// The board follows the project it lives in: a repository list in the
    /// settings, meant for another project, cannot pull that project's issues.
    #[test]
    fn a_settings_repository_does_not_replace_the_open_project() {
        let host = test_host();
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        host.set_vcs_remotes(&[("origin", "git@github.com:acme/api.git")]);
        host.set_setting(SETTING_REPOS, "\"acme/other\"");
        let pulled = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&pulled);
        host.on_fetch(move |request| {
            recorded.borrow_mut().push(pulled_repository(request));
            Ok(empty_issues_page())
        });
        let mut plugin = activate(&host);

        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);

        assert_eq!(pulled.borrow().as_slice(), ["api"], "the open project is what is pulled");
        assert!(latest_of(&host, VIEW, "sync-choose").is_none(), "one checkout needs no menu");
        assert_eq!(plugin.board.sync.config.repo, "acme/api");
        assert_eq!(plugin.board.sync.config.project_title.as_deref(), Some("acme/api"));
    }

    /// Folders attached to the project are offered before anything is pulled, so
    /// the board never silently adopts another project's issues; the pick is what
    /// the pull follows.
    #[test]
    fn attached_folders_are_offered_and_the_pick_limits_the_pull() {
        let host = test_host();
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        // The IDE names no remote: each checkout is read from `.git/config`, as an
        // attached folder is in the real host.
        host.set_vcs_remotes(&[]);
        host.add_file(".git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/api.git\n");
        host.add_file(
            ".openidea/workspace.json",
            r#"{"version":1,"name":"Acme","projects":["/project","/project/apps/web"]}"#,
        );
        host.add_file("apps/web/.git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/web.git\n");
        let pulled = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&pulled);
        host.on_fetch(move |request| {
            recorded.borrow_mut().push(pulled_repository(request));
            Ok(empty_issues_page())
        });
        let mut plugin = activate(&host);

        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);

        let choose = latest_of(&host, VIEW, "sync-choose").expect("the menu offers the projects");
        let sources = choose["sources"].as_array().unwrap().clone();
        assert_eq!(sources.len(), 2, "the project and the folder attached to it: {choose}");
        assert_eq!(sources[0]["repo"].as_str(), Some("acme/api"));
        assert_eq!(sources[0]["current"].as_bool(), Some(true));
        assert_eq!(sources[1]["repo"].as_str(), Some("acme/web"));
        assert_eq!(sources[1]["current"].as_bool(), Some(false));
        assert!(pulled.borrow().is_empty(), "nothing is pulled before the choice");
        // The page's own dialog opens on the message the plugin sent.
        let toast = latest_of(&host, VIEW, "toast").unwrap();
        assert_eq!(toast["level"].as_str(), Some("info"));

        board(&host, &mut plugin, r#"{"op":"sync-now","repo":"acme/web"}"#);

        assert_eq!(pulled.borrow().as_slice(), ["web"], "the pick is what the pull follows");
        assert_eq!(plugin.board.sync.config.repo, "acme/web");
        assert!(latest_of(&host, VIEW, "sync-done").is_some());
        // The remembered pick is offered unchanged on the next snapshot.
        board(&host, &mut plugin, r#"{"op":"state"}"#);
        assert_eq!(latest_of(&host, VIEW, "state").unwrap()["sync"]["repo"].as_str(), Some("acme/web"));
    }

    #[test]
    fn the_connect_command_verifies_the_token_stored_in_settings() {
        let host = test_host().with_capabilities(&[
            "storage",
            "project.read",
            "project.write",
            "secrets",
            "net:api.github.com",
        ]);
        host.set_setting(SETTING_PROJECT, "\"acme/7\"");
        host.on_fetch(|request| {
            let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or(b""));
            assert!(body.contains("viewer"), "connecting asks who the token belongs to: {body}");
            let auth = request
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .map(|(_, value)| value.as_str());
            assert_eq!(auth, Some("Bearer t0ken"), "the host filled the secret placeholder in");
            Ok(openidea_plugin::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"data":{"viewer":{"login":"octocat"}}}"#.to_vec(),
            })
        });
        let mut plugin = activate(&host);
        // What the settings secret field does: the value reaches the secret store
        // without the plugin ever seeing it.
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        board(&host, &mut plugin, r#"{"op":"connect"}"#);

        let toast = latest_of(&host, VIEW, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("info"), "{toast}");
        assert!(toast["message"].as_str().unwrap().contains("octocat"), "{toast}");
        assert!(github::connected(), "the token is set");
        assert_eq!(plugin.board.sync.config.login.as_deref(), Some("octocat"));

        // The page's next snapshot says the button now pulls.
        board(&host, &mut plugin, r#"{"op":"state"}"#);
        assert_eq!(latest_of(&host, VIEW, "state").unwrap()["sync"]["connected"].as_bool(), Some(true));
    }

    /// No token: the button says where to put it, and nothing is requested.
    #[test]
    fn without_a_token_the_connect_button_points_at_the_settings_secret() {
        let host = test_host().with_capabilities(&[
            "storage",
            "project.read",
            "project.write",
            "secrets",
            "net:api.github.com",
        ]);
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"connect"}"#);
        let toast = latest_of(&host, VIEW, "toast").unwrap();
        assert_eq!(toast["level"].as_str(), Some("info"), "a setup hint, not a failure");
        let text = toast["message"].as_str().unwrap();
        assert!(text.contains("Settings"), "it names where the token goes: {text}");
        assert!(!github::connected());
        assert!(host.requests().is_empty(), "without a token there is nothing to ask GitHub");
    }

    /// Without the secrets grant the field can still hold a token, but the
    /// plugin cannot read it: the button names the grant, not the token.
    #[test]
    fn a_missing_secrets_grant_is_named_before_the_token() {
        let host = test_host().with_capabilities(&[
            "storage",
            "project.read",
            "project.write",
            "ide.commands",
            "net:api.github.com",
        ]);
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"connect"}"#);
        let toast = latest_of(&host, VIEW, "toast").unwrap();
        assert_eq!(toast["level"].as_str(), Some("error"));
        let text = toast["message"].as_str().unwrap();
        assert!(text.contains("Grant"), "it names the missing permission: {text}");
        assert!(!github::connected(), "without the grant the token is invisible");
        assert!(host.requests().is_empty());
    }

    /// A pull without a token is the same setup hint, before any request.
    #[test]
    fn a_pull_without_a_token_points_at_the_settings_secret() {
        let host = test_host().with_capabilities(&[
            "storage",
            "project.read",
            "project.write",
            "secrets",
            "net:api.github.com",
        ]);
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);
        let toast = latest_of(&host, VIEW, "toast").unwrap();
        assert_eq!(toast["level"].as_str(), Some("info"));
        assert!(toast["message"].as_str().unwrap().contains("Settings"));
        assert!(host.requests().is_empty());
        assert!(latest_of(&host, VIEW, "sync-start").is_none(), "a pull does not pretend to start");
    }

    /// A refused token stays stored: it is a long-term settings value, so the
    /// user replaces it rather than the plugin deleting it.
    #[test]
    fn a_refused_token_is_kept_for_the_settings_page_to_replace() {
        let host = test_host().with_capabilities(&[
            "storage",
            "project.read",
            "project.write",
            "secrets",
            "net:api.github.com",
        ]);
        host.set_secret(github::TOKEN_SECRET, "bad");
        host.on_fetch(|_| Ok(openidea_plugin::HttpResponse { status: 401, headers: Vec::new(), body: Vec::new() }));
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"connect"}"#);
        let toast = latest_of(&host, VIEW, "toast").unwrap();
        assert_eq!(toast["level"].as_str(), Some("error"));
        assert!(toast["message"].as_str().unwrap().contains("Settings"), "{toast}");
        assert!(github::connected(), "the refused token is not deleted");
        assert!(plugin.board.sync.config.login.is_none());
    }

    /// The pull that cannot reach GitHub says so once and keeps the board.
    #[test]
    fn a_failed_pull_is_reported_and_changes_nothing() {
        let host = test_host().with_capabilities(&[
            "storage",
            "project.read",
            "project.write",
            "secrets",
            "net:api.github.com",
        ]);
        host.set_secret(github::TOKEN_SECRET, "t0ken");
        host.set_setting(SETTING_PROJECT, "\"acme/7\"");
        host.on_fetch(|_| Ok(openidea_plugin::HttpResponse { status: 401, headers: Vec::new(), body: Vec::new() }));
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Still here", None);

        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);
        let failed = latest_of(&host, VIEW, "sync-failed").expect("the page resets its button");
        assert!(failed["message"].as_str().unwrap().contains("token"));
        let toast = latest_of(&host, VIEW, "toast").unwrap();
        assert_eq!(toast["level"].as_str(), Some("error"));
        assert_eq!(stored_board(&host)["tasks"].as_array().map(Vec::len), Some(1), "nothing was dropped");
    }

    /// The dialog settles a conflict without a trip to GitHub.
    #[test]
    fn a_conflict_is_settled_from_the_detail_form() {
        let host = github_host(&an_issue());
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);

        // The user edits the card, then GitHub changes the same issue.
        dialog(&host, &mut plugin, r#"{"op":"update","id":"1","title":"Mine now","details":"details from the issue","status":"doing"}"#);
        plugin.board.task("1").unwrap();
        let remote = r#"{"id":"PVTI_1","isArchived":false,"content":{"__typename":"Issue","number":1,"title":"Renamed on GitHub","body":"new body","state":"OPEN","url":"https://github.com/acme/api/issues/1","updatedAt":"2026-01-01T00:00:00Z","repository":{"nameWithOwner":"acme/api"}},"status":{"name":"Done"}}"#;
        host.on_fetch(move |_| {
            Ok(openidea_plugin::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: format!(
                    r#"{{"data":{{"node":{{"items":{{"totalCount":1,"pageInfo":{{"hasNextPage":false,"endCursor":""}},"nodes":[{remote}]}}}}}}}}"#
                )
                .into_bytes(),
            })
        });
        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);
        let task = stored_board(&host)["tasks"][0].clone();
        assert_eq!(task["title"].as_str(), Some("Mine now"), "the local edit stands");
        assert_eq!(task["external"]["conflict"].as_bool(), Some(true));

        // The form offers GitHub's version; taking it settles the card.
        dialog(&host, &mut plugin, r#"{"op":"resolve-conflict","id":"1","take":"remote"}"#);
        let settled = stored_board(&host)["tasks"][0].clone();
        assert_eq!(settled["title"].as_str(), Some("Renamed on GitHub"));
        assert_eq!(settled["status"].as_str(), Some("done"));
        assert_eq!(settled["external"]["conflict"].as_bool(), Some(false), "a settled card carries no flag");
        assert!(latest_of(&host, DETAIL, "task").is_some(), "the open form is refreshed");
    }

    /// A project typed into Settings while the board is open is used by the next
    /// click: the plugin re-reads its settings on every entry point.
    #[test]
    fn a_project_set_after_activation_is_picked_up_without_a_reload() {
        let host = github_host(&an_issue());
        let mut plugin = activate(&host);
        // The host's queue already holds the project's resolution and its
        // issues; only the setting arrives late.
        host.set_setting(SETTING_PROJECT, "\"\"");
        board(&host, &mut plugin, r#"{"op":"state"}"#);
        assert!(plugin.board.sync.config.project.is_empty(), "clearing the setting switches to repository issues");

        host.set_setting(SETTING_PROJECT, "\"acme/7\"");
        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);
        let tasks = latest_of(&host, VIEW, "state").unwrap()["tasks"].as_array().unwrap().clone();
        assert_eq!(tasks.len(), 1, "the late setting reached the pull");
        assert_eq!(plugin.board.sync.config.project_title.as_deref(), Some("Acme Roadmap"));
    }

    /// The status item and the page dictionary stay in the IDE's language.
    #[test]
    fn the_pull_speaks_the_ide_language() {
        let host = github_host(&an_issue());
        host.set_locale("zh-CN");
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"sync-now"}"#);
        let toast = latest_of(&host, VIEW, "toast").unwrap();
        let text = toast["message"].as_str().unwrap();
        assert!(text.starts_with("已同步"), "{text}");
    }


    fn create(host: &MockHost, plugin: &mut TaskBoard, title: &str, execute_at: Option<i64>) {
        let execute = execute_at.map_or("null".to_owned(), |at| at.to_string());
        dialog(host, plugin, &format!(r#"{{"op":"create","title":"{title}","details":"","executeAt":{execute}}}"#));
    }

    #[test]
    fn the_board_opens_with_the_dictionary_the_tasks_and_the_plugins_clock() {
        let host = test_host();
        host.set_locale("zh-CN");
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"ready"}"#);
        let init = latest_of(&host, VIEW, "init").expect("an init message");
        assert_eq!(init["locale"].as_str(), Some("zh-CN"));
        assert_eq!(init["strings"]["ui.new"].as_str(), Some("新建任务"));
        assert_eq!(init["tasks"].as_array().map(Vec::len), Some(0));
        assert!(init["now"].as_i64().unwrap() > 0, "the page compares against this clock");
    }

    #[test]
    fn a_card_opens_the_detail_dialog_on_that_task() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Ship the notes", None);
        board(&host, &mut plugin, r#"{"op":"detail","id":"1"}"#);
        assert_eq!(host.revealed_views(), [DETAIL.to_owned()]);
        let init = latest_of(&host, DETAIL, "init").expect("the dialog gets its form");
        assert_eq!(init["task"]["id"].as_str(), Some("1"));
        assert_eq!(init["task"]["title"].as_str(), Some("Ship the notes"));
        assert_eq!(init["intent"].as_str(), Some("view"), "a click opens the form for reading");

        // The page may ask again (its frame loads after the reveal).
        dialog(&host, &mut plugin, r#"{"op":"ready"}"#);
        let init = latest_of(&host, DETAIL, "init").expect("the dialog gets its form");
        assert_eq!(init["task"]["id"].as_str(), Some("1"));
    }

    #[test]
    fn the_card_menu_opens_the_form_for_editing() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Ship the notes", None);
        close_dialog(&host, &mut plugin);
        board(&host, &mut plugin, r#"{"op":"edit","id":"1"}"#);
        assert_eq!(host.revealed_views(), [DETAIL.to_owned()]);
        let init = latest_of(&host, DETAIL, "init").expect("the dialog gets its form");
        assert_eq!(init["task"]["id"].as_str(), Some("1"));
        assert_eq!(init["intent"].as_str(), Some("edit"), "the menu opens the fields, not the preview");

        // A dialog already open switches to the new intent as well.
        board(&host, &mut plugin, r#"{"op":"edit","id":"1"}"#);
        assert_eq!(latest_of(&host, DETAIL, "init").unwrap()["intent"].as_str(), Some("edit"));
    }

    #[test]
    fn a_card_can_be_deleted_from_its_menu() {
        let host = test_host();
        host.set_locale("zh-CN");
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "One", None);
        create(&host, &mut plugin, "Two", None);
        board(&host, &mut plugin, r#"{"op":"delete","id":"2"}"#);
        assert_eq!(stored_board(&host)["tasks"].as_array().map(Vec::len), Some(1), "the card is gone");
        assert_eq!(latest_of(&host, VIEW, "state").unwrap()["tasks"].as_array().map(Vec::len), Some(1));
        assert_eq!(host.status_items()[STATUS_ITEM].text, "共 1 个任务", "the status bar follows the board");
        let toast = latest_of(&host, VIEW, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("info"));
        assert_eq!(toast["message"].as_str(), Some("已删除"));

        board(&host, &mut plugin, r#"{"op":"delete","id":"2"}"#);
        assert_eq!(latest_of(&host, VIEW, "toast").unwrap()["message"].as_str(), Some("找不到这个任务"));
        assert!(latest_of(&host, VIEW, "state").is_some(), "the page is put back in step either way");
    }

    #[test]
    fn deleting_from_the_board_closes_the_dialog_showing_that_task() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "One", None);
        board(&host, &mut plugin, r#"{"op":"detail","id":"1"}"#);
        board(&host, &mut plugin, r#"{"op":"delete","id":"1"}"#);
        assert!(latest_of(&host, DETAIL, "deleted").is_some(), "the open form closes itself");
        assert!(plugin.dialog.is_none(), "the plugin forgets the closed subject");
    }

    #[test]
    fn the_new_task_button_opens_the_empty_form() {
        let host = test_host();
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"new-task"}"#);
        assert_eq!(host.revealed_views(), [DETAIL.to_owned()]);
        dialog(&host, &mut plugin, r#"{"op":"ready"}"#);
        let init = latest_of(&host, DETAIL, "init").expect("the dialog gets its form");
        assert!(init["task"].is_null(), "an empty form, not a task");
    }

    #[test]
    fn opening_a_card_that_is_not_there_is_reported() {
        let host = test_host();
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"detail","id":"99"}"#);
        assert!(host.revealed_views().is_empty());
        assert_eq!(latest_of(&host, VIEW, "toast").unwrap()["message"].as_str(), Some("That task is not on the board"));
    }

    #[test]
    fn creating_a_task_from_the_dialog_saves_it_and_switches_the_form_to_it() {
        let host = test_host();
        let mut plugin = activate(&host);
        dialog(&host, &mut plugin, r#"{"op":"create","title":"Fix  the retry ","details":"notes","executeAt":1760000000000}"#);

        let board_json = stored_board(&host);
        assert_eq!(board_json["tasks"][0]["title"].as_str(), Some("Fix the retry"));
        assert_eq!(board_json["tasks"][0]["status"].as_str(), Some("todo"));
        assert_eq!(board_json["tasks"][0]["executeAt"].as_i64(), Some(1_760_000_000_000));
        assert_eq!(board_json["nextId"].as_u64(), Some(2));

        let created = latest_of(&host, DETAIL, "created").expect("the dialog switches to the new task");
        assert_eq!(created["task"]["id"].as_str(), Some("1"));
        assert_eq!(latest_of(&host, VIEW, "state").unwrap()["tasks"].as_array().map(Vec::len), Some(1));

        // The dialog now holds that task: its page gets it again on a reload.
        dialog(&host, &mut plugin, r#"{"op":"ready"}"#);
        assert_eq!(latest_of(&host, DETAIL, "init").unwrap()["task"]["id"].as_str(), Some("1"));
    }

    #[test]
    fn a_task_without_a_title_changes_nothing() {
        let host = test_host();
        let mut plugin = activate(&host);
        dialog(&host, &mut plugin, r#"{"op":"create","title":"   "}"#);
        assert!(host.storage().get(store::KEY).is_none(), "nothing was written");
        let toast = latest_of(&host, DETAIL, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("error"));
        assert_eq!(toast["message"].as_str(), Some("A task needs a title"));
    }

    #[test]
    fn updating_a_task_keeps_it_and_moving_it_into_done_counts() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Write the notes", None);
        dialog(&host, &mut plugin, r#"{"op":"update","id":"1","title":"Write the notes","details":"two paragraphs","status":"doing"}"#);
        let board_json = stored_board(&host);
        assert_eq!(board_json["tasks"][0]["details"].as_str(), Some("two paragraphs"));
        assert_eq!(board_json["tasks"][0]["status"].as_str(), Some("doing"));
        // The dialog keeps its meta line current.
        assert_eq!(latest_of(&host, DETAIL, "task").unwrap()["task"]["status"].as_str(), Some("doing"));

        dialog(&host, &mut plugin, r#"{"op":"update","id":"1","title":"Write the notes","details":"","status":"done","executeAt":null}"#);
        let item = host.status_items().get(STATUS_ITEM).cloned().unwrap();
        assert_eq!(item.text, "1 tasks", "a done task is not due, and the counts follow");
    }

    #[test]
    fn a_drop_keeps_the_place_it_was_given_in_the_saved_board() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "One", None);
        create(&host, &mut plugin, "Two", None);
        create(&host, &mut plugin, "Three", None);

        // Three is dropped before One, inside the same column.
        board(&host, &mut plugin, r#"{"op":"move","id":"3","status":"todo","before":"1"}"#);
        let mut placed: Vec<(i64, String)> = stored_board(&host)["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| (task["order"].as_i64().unwrap(), task["id"].as_str().unwrap().to_owned()))
            .collect();
        placed.sort();
        assert_eq!(placed, vec![(0, "3".to_owned()), (1, "1".to_owned()), (2, "2".to_owned())]);

        // And it can be moved to another column, at its end.
        board(&host, &mut plugin, r#"{"op":"move","id":"1","status":"doing"}"#);
        let board_json = stored_board(&host);
        let moved = board_json["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"].as_str() == Some("1"))
            .unwrap();
        assert_eq!(moved["status"].as_str(), Some("doing"));
        assert_eq!(moved["order"].as_i64(), Some(0));
        assert!(latest_of(&host, VIEW, "state").is_some(), "the board is redrawn");
    }

    #[test]
    fn deleting_closes_the_form_and_clearing_done_removes_what_it_says() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "One", None);
        create(&host, &mut plugin, "Two", None);
        dialog(&host, &mut plugin, r#"{"op":"delete","id":"2"}"#);
        assert_eq!(stored_board(&host)["tasks"].as_array().map(Vec::len), Some(1));
        assert!(latest_of(&host, DETAIL, "deleted").is_some(), "the dialog closes itself");

        dialog(&host, &mut plugin, r#"{"op":"delete","id":"2"}"#);
        assert_eq!(latest_of(&host, DETAIL, "toast").unwrap()["message"].as_str(), Some("That task is not on the board"));

        dialog(&host, &mut plugin, r#"{"op":"update","id":"1","title":"One","status":"done"}"#);
        board(&host, &mut plugin, r#"{"op":"clear-done"}"#);
        assert_eq!(stored_board(&host)["tasks"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn sending_hands_the_title_and_details_to_the_agent_and_marks_the_task() {
        let host = test_host();
        let mut plugin = activate(&host);
        let calls = send_calls(&host);
        create(&host, &mut plugin, "Fix the retry", None);
        dialog(&host, &mut plugin, r#"{"op":"update","id":"1","title":"Fix the retry","details":"three failures"}"#);
        dialog(&host, &mut plugin, r#"{"op":"send","id":"1"}"#);

        assert_eq!(calls.borrow().as_slice(), [Some("Fix the retry\n\nthree failures".to_owned())]);
        let task = &stored_board(&host)["tasks"][0];
        assert!(task["sentAt"].as_i64().is_some(), "the board shows when it went out");
        assert!(latest_of(&host, DETAIL, "task").unwrap()["task"]["sentAt"].as_i64().is_some());
        let toast = latest_of(&host, DETAIL, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("info"));
        assert!(toast["message"].as_str().unwrap().contains("agent"));
    }

    #[test]
    fn the_card_menu_sends_a_task_to_the_agent() {
        let host = test_host();
        let mut plugin = activate(&host);
        let calls = send_calls(&host);
        create(&host, &mut plugin, "Fix the retry", None);
        dialog(&host, &mut plugin, r#"{"op":"update","id":"1","title":"Fix the retry","details":"three failures"}"#);

        board(&host, &mut plugin, r#"{"op":"send","id":"1"}"#);
        assert_eq!(calls.borrow().as_slice(), [Some("Fix the retry\n\nthree failures".to_owned())]);
        assert!(stored_board(&host)["tasks"][0]["sentAt"].as_i64().is_some(), "the board keeps the mark");
        let state = latest_of(&host, VIEW, "state").expect("the board is refreshed");
        assert!(state["tasks"][0]["sentAt"].as_i64().is_some());
        let toast = latest_of(&host, VIEW, "toast").expect("the board reports the hand-off");
        assert_eq!(toast["level"].as_str(), Some("info"));
        assert!(toast["message"].as_str().unwrap().contains("agent"));

        board(&host, &mut plugin, r#"{"op":"send","id":"99"}"#);
        assert_eq!(calls.borrow().len(), 1, "a card that is gone is not sent");
        assert_eq!(latest_of(&host, VIEW, "toast").unwrap()["message"].as_str(), Some("That task is not on the board"));
    }

    #[test]
    fn sending_is_refused_when_the_action_capability_is_missing() {
        let host = test_host().with_capabilities(&["storage", "project.read", "project.write"]);
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Fix the retry", None);
        dialog(&host, &mut plugin, r#"{"op":"send","id":"1"}"#);
        let task = &stored_board(&host)["tasks"][0];
        assert!(task["sentAt"].is_null(), "a refused hand-off is never marked sent");
        let toast = latest_of(&host, DETAIL, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("error"));
        assert_eq!(toast["message"].as_str(), Some("Grant “Run IDE actions” in Settings › Plugins"));
    }

    #[test]
    fn sending_is_refused_without_an_open_project() {
        let host = test_host();
        host.set_project_root(None);
        let mut plugin = activate(&host);
        let calls = send_calls(&host);
        create(&host, &mut plugin, "Fix the retry", None);
        dialog(&host, &mut plugin, r#"{"op":"send","id":"1"}"#);
        assert!(calls.borrow().is_empty(), "the IDE action would be skipped silently, so it is not attempted");
        assert!(stored_board(&host)["tasks"][0]["sentAt"].is_null());
        assert_eq!(
            latest_of(&host, DETAIL, "toast").unwrap()["message"].as_str(),
            Some("Open a project first: agent tasks belong to one")
        );
    }

    #[test]
    fn snoozing_from_the_dialog_moves_the_time_and_asks_again() {
        let host = test_host();
        let mut plugin = activate(&host);
        let past = now_ms() - 60_000;
        create(&host, &mut plugin, "Due", Some(past));
        Plugin::handle_events(&mut plugin, &[Event::Scheduled], &host.invocation());
        dialog(&host, &mut plugin, r#"{"op":"snooze","id":"1","minutes":15}"#);
        let task = &stored_board(&host)["tasks"][0];
        assert!(task["executeAt"].as_i64().unwrap() > now_ms());
        assert!(task["notifiedAt"].is_null(), "a new time deserves a new reminder");
        assert!(latest_of(&host, DETAIL, "toast").unwrap()["message"].as_str().unwrap().contains("15"));
    }

    #[test]
    fn a_markdown_link_opens_in_the_browser_and_nothing_else_does() {
        let host = test_host();
        let mut plugin = activate(&host);
        dialog(&host, &mut plugin, r#"{"op":"open-url","url":"https://example.com/pr/128"}"#);
        assert_eq!(host.opened_urls(), ["https://example.com/pr/128"]);

        dialog(&host, &mut plugin, r#"{"op":"open-url","url":"file:///c:/secret.txt"}"#);
        assert_eq!(host.opened_urls().len(), 1, "only http(s) URLs reach the browser");
    }

    /// A PNG header alone: enough for the magic check, and the same bytes come
    /// back out of the store.
    const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn tiny_png() -> String {
        format!("data:image/png;base64,{}", crate::base64::encode(TINY_PNG))
    }

    #[test]
    fn a_pasted_screenshot_is_stored_next_to_the_plugin_and_shown_in_the_dialog() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Ship the notes", None);
        let data = tiny_png();
        dialog(&host, &mut plugin, &format!(r#"{{"op":"paste-image","dataUrl":"{data}"}}"#));

        let added = latest_of(&host, DETAIL, "image-added").expect("the page is told what to insert");
        let reference = added["ref"].as_str().unwrap().to_owned();
        assert!(reference.starts_with("open-task:shot-1-"), "{reference}");
        assert!(reference.ends_with(".png"), "{reference}");
        let name = reference.trim_start_matches("open-task:");
        let path = format!("{}/{}", host::fs::plugin_dir().unwrap(), name);
        assert_eq!(host::fs::read_bytes(&path).unwrap(), TINY_PNG, "the pixels are on disk");

        // The page inserts the reference and autosaves it into the details.
        let details = serde_json::to_string(&format!("复现步骤\n\n![截图]({reference})")).unwrap();
        dialog(
            &host,
            &mut plugin,
            &format!(r#"{{"op":"update","id":"1","title":"Ship the notes","details":{details}}}"#),
        );
        let stored = stored_board(&host);
        let details = stored["tasks"][0]["details"].as_str().unwrap();
        assert!(details.contains(&reference), "{details}");

        // Opening the form again hands the pixels to the preview.
        dialog(&host, &mut plugin, r#"{"op":"ready"}"#);
        let image = latest_of(&host, DETAIL, "image").expect("the preview gets the pixels");
        assert_eq!(image["ref"].as_str(), Some(reference.as_str()));
        assert!(image["dataUrl"].as_str().unwrap().starts_with("data:image/png;base64,"));
    }

    #[test]
    fn a_paste_that_is_not_a_small_image_is_refused() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "One", None);
        dialog(&host, &mut plugin, r#"{"op":"paste-image","dataUrl":"data:text/plain;base64,aGk="}"#);
        let toast = latest_of(&host, DETAIL, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("error"));
        assert_eq!(toast["message"].as_str(), Some("That paste is not an image the board can keep"));
        assert!(latest_of(&host, DETAIL, "image-added").is_none(), "nothing was stored");

        let big = format!("data:image/png;base64,{}", crate::base64::encode(&{
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.resize(shots::MAX_BYTES + 1, 0);
            bytes
        }));
        dialog(&host, &mut plugin, &format!(r#"{{"op":"paste-image","dataUrl":"{big}"}}"#));
        assert_eq!(
            latest_of(&host, DETAIL, "toast").unwrap()["message"].as_str(),
            Some("An image holds at most 300 KB")
        );
    }

    #[test]
    fn a_task_holds_at_most_four_screenshots() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "One", None);
        let four = "![a](open-task:shot-1.png)\n![b](open-task:shot-2.png)\n![c](open-task:shot-3.png)\n![d](open-task:shot-4.png)";
        let details = serde_json::to_string(four).unwrap();
        dialog(&host, &mut plugin, &format!(r#"{{"op":"update","id":"1","title":"One","details":{details}}}"#));

        let data = tiny_png();
        dialog(&host, &mut plugin, &format!(r#"{{"op":"paste-image","dataUrl":"{data}"}}"#));
        assert!(latest_of(&host, DETAIL, "image-added").is_none(), "the fifth is refused");
        assert_eq!(
            latest_of(&host, DETAIL, "toast").unwrap()["message"].as_str(),
            Some("A task holds at most 4 screenshots")
        );
    }

    #[test]
    fn a_new_form_keeps_the_screenshots_it_pasted() {
        let host = test_host();
        let mut plugin = activate(&host);
        let data = tiny_png();
        board(&host, &mut plugin, r#"{"op":"new-task"}"#);
        dialog(&host, &mut plugin, &format!(r#"{{"op":"paste-image","dataUrl":"{data}"}}"#));
        let reference = latest_of(&host, DETAIL, "image-added").expect("the form gets the reference")["ref"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(reference.starts_with("open-task:shot-new-"), "an unsaved form names the shots after itself: {reference}");
        assert!(host::fs::plugin_dir().is_ok(), "the private directory is there without a task");

        // Creating the task with that reference keeps it, and the dialog shows it.
        let details = serde_json::to_string(&format!("![截图]({reference})")).unwrap();
        dialog(&host, &mut plugin, &format!(r#"{{"op":"create","title":"From a form","details":{details}}}"#));
        let created = latest_of(&host, DETAIL, "created").unwrap();
        assert!(created["task"]["details"].as_str().unwrap().contains(&reference));
        dialog(&host, &mut plugin, r#"{"op":"ready"}"#);
        assert_eq!(latest_of(&host, DETAIL, "image").unwrap()["ref"].as_str(), Some(reference.as_str()));
    }

    #[test]
    fn the_agent_is_given_the_screenshot_path() {
        let host = test_host();
        let mut plugin = activate(&host);
        let calls = send_calls(&host);
        create(&host, &mut plugin, "Bug", None);
        let data = tiny_png();
        dialog(&host, &mut plugin, &format!(r#"{{"op":"paste-image","dataUrl":"{data}"}}"#));
        let reference = latest_of(&host, DETAIL, "image-added").unwrap()["ref"].as_str().unwrap().to_owned();
        let details = serde_json::to_string(&format!("步骤\n\n![截图]({reference})")).unwrap();
        dialog(&host, &mut plugin, &format!(r#"{{"op":"update","id":"1","title":"Bug","details":{details}}}"#));
        dialog(&host, &mut plugin, r#"{"op":"send","id":"1"}"#);

        let text = calls.borrow()[0].clone().expect("the hand-off carries the task");
        assert!(text.starts_with("Bug\n\n步骤"), "{text}");
        assert!(text.contains("[screenshot: "), "{text}");
        assert!(text.contains(&reference.trim_start_matches("open-task:").to_owned()), "{text}");
        assert!(!text.contains("open-task:"), "{text}");
    }

    #[test]
    fn the_dialog_lists_project_files_relative_to_the_root() {
        let host = test_host();
        host.add_file("src/detail.js", "//");
        host.add_file("README.md", "#");
        host.add_file("src/deep/nested.rs", "fn main() {}");
        let mut plugin = activate(&host);
        dialog(&host, &mut plugin, r#"{"op":"files"}"#);

        let answer = latest_of(&host, DETAIL, "files").expect("the page gets the files");
        let listed: Vec<&str> =
            answer["files"].as_array().unwrap().iter().filter_map(serde_json::Value::as_str).collect();
        assert_eq!(listed, ["README.md", "src/deep/nested.rs", "src/detail.js"]);
        assert_eq!(answer["truncated"].as_bool(), Some(false));
        assert_eq!(answer["scope"].as_str(), Some("/project"));
    }

    #[test]
    fn only_paths_below_the_root_become_references() {
        assert_eq!(project_relative("/project/src/a.rs", "/project"), Some("src/a.rs".to_owned()));
        assert_eq!(project_relative("/project/README.md", "/project/"), Some("README.md".to_owned()));
        assert_eq!(project_relative(r"C:\project\src\a.rs", r"C:\project"), Some("src/a.rs".to_owned()));
        assert_eq!(project_relative("/other/src/a.rs", "/project"), None);
        assert_eq!(project_relative("/project", "/project"), None);
    }

    #[test]
    fn a_completion_without_a_project_answers_with_no_files() {
        let host = test_host();
        host.set_project_root(None);
        let mut plugin = activate(&host);
        dialog(&host, &mut plugin, r#"{"op":"files"}"#);

        let answer = latest_of(&host, DETAIL, "files").expect("the page gets an answer");
        assert_eq!(answer["files"].as_array().map(Vec::len), Some(0));
        assert_eq!(answer["truncated"].as_bool(), Some(false));
    }

    #[test]
    fn a_closed_dialog_forgets_its_task() {
        let host = test_host();
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Ship the notes", None);
        board(&host, &mut plugin, r#"{"op":"detail","id":"1"}"#);
        close_dialog(&host, &mut plugin);
        // The next dialog starts from an empty form, not from the closed task.
        board(&host, &mut plugin, r#"{"op":"new-task"}"#);
        let init = latest_of(&host, DETAIL, "init").expect("the dialog gets its form");
        assert!(init["task"].is_null(), "the closed task is not carried over");
    }

    #[test]
    fn a_message_the_plugin_does_not_understand_is_reported_and_harmless() {
        let host = test_host();
        let mut plugin = activate(&host);
        dialog(&host, &mut plugin, r#"{"op":"explode"}"#);
        let toast = latest_of(&host, DETAIL, "toast").expect("a toast");
        assert_eq!(toast["level"].as_str(), Some("error"));
        assert_eq!(toast["message"].as_str(), Some("The board sent a request the plugin does not know"));
        assert!(host.storage().get(store::KEY).is_none());
    }

    #[test]
    fn a_due_task_is_announced_once_with_three_buttons() {
        let host = test_host();
        host.set_locale("en");
        let mut plugin = activate(&host);
        create(&host, &mut plugin, "Ship the notes", Some(now_ms() - 1_000));
        Plugin::handle_events(&mut plugin, &[Event::Scheduled], &host.invocation());

        let balloons = host.project_notifications();
        assert_eq!(balloons.len(), 1);
        assert_eq!(balloons[0].0, "/project");
        assert_eq!(balloons[0].1.notification.title, "A task is due");
        assert_eq!(balloons[0].1.notification.body, "Ship the notes");
        let actions = &balloons[0].1.actions;
        assert_eq!(actions.len(), 3);
        assert_eq!(actions[0].command, "send-task");
        assert_eq!(actions[0].argument.as_deref(), Some("1"));
        assert_eq!(actions[1].command, "snooze-task");
        assert_eq!(actions[2].command, "open");

        Plugin::handle_events(&mut plugin, &[Event::Scheduled], &host.invocation());
        assert_eq!(host.project_notifications().len(), 1, "a second tick stays quiet");
    }

    #[test]
    fn several_due_tasks_share_one_reminder_that_opens_the_board() {
        let host = test_host();
        host.set_locale("zh-CN");
        let mut plugin = activate(&host);
        let past = now_ms() - 60_000;
        create(&host, &mut plugin, "第一条", Some(past));
        create(&host, &mut plugin, "第二条", Some(past));
        Plugin::handle_events(&mut plugin, &[Event::Scheduled], &host.invocation());

        let balloons = host.project_notifications();
        assert_eq!(balloons.len(), 1);
        assert_eq!(balloons[0].0, "/project");
        assert_eq!(balloons[0].1.notification.title, "2 个任务到时间执行");
        assert!(balloons[0].1.notification.body.contains("第一条"));
        assert!(balloons[0].1.notification.body.contains("第二条"));
        let actions = &balloons[0].1.actions;
        assert_eq!(actions.len(), 2);
        assert_eq!((actions[0].command.as_str(), actions[0].argument.as_deref()), ("open", Some("due")));
        assert_eq!(actions[1].command, "snooze-all");
    }

    #[test]
    fn the_commands_that_a_notification_runs_do_their_job() {
        let host = test_host();
        let mut plugin = activate(&host);
        let calls = send_calls(&host);
        create(&host, &mut plugin, "Due one", Some(now_ms() - 1_000));

        let feedback = Plugin::run_command(&mut plugin, "send-task", &host.invocation(), Some("1")).unwrap();
        assert_eq!(calls.borrow().as_slice(), [Some("Due one".to_owned())]);
        assert!(feedback.unwrap().contains("agent"));

        let snoozed = Plugin::run_command(&mut plugin, "snooze-task", &host.invocation(), Some("1")).unwrap();
        assert_eq!(snoozed.as_deref(), Some("Reminder moved 10 minutes ahead"));

        Plugin::run_command(&mut plugin, "open", &host.invocation(), Some("1")).unwrap();
        assert!(host.revealed_views().contains(&VIEW.to_owned()));
        assert!(host.revealed_views().contains(&DETAIL.to_owned()), "a command opens the task's dialog too");

        let missing = Plugin::run_command(&mut plugin, "send-task", &host.invocation(), None).unwrap();
        assert_eq!(missing.as_deref(), Some("That task is not on the board"));
        assert!(matches!(
            Plugin::run_command(&mut plugin, "nope", &host.invocation(), None),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn snoozing_all_moves_every_due_task_and_says_how_many() {
        let host = test_host();
        let mut plugin = activate(&host);
        let past = now_ms() - 60_000;
        create(&host, &mut plugin, "One", Some(past));
        create(&host, &mut plugin, "Two", Some(past));
        create(&host, &mut plugin, "Later", Some(now_ms() + 3_600_000));
        let message = Plugin::run_command(&mut plugin, "snooze-all", &host.invocation(), None).unwrap().unwrap();
        assert_eq!(message, "2 tasks moved 10 minutes ahead");
        let board_json = stored_board(&host);
        let later = board_json["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|task| task["executeAt"].as_i64().unwrap() > now_ms())
            .count();
        assert_eq!(later, 3, "the task that was not due kept its own time, ahead of the past two");
        assert_eq!(
            Plugin::run_command(&mut plugin, "snooze-all", &host.invocation(), None).unwrap().as_deref(),
            Some("No task is due")
        );
    }

    #[test]
    fn the_status_bar_item_speaks_the_ide_language_and_counts_due_tasks() {
        let host = test_host();
        host.set_locale("zh-CN");
        let mut plugin = activate(&host);
        assert_eq!(host.status_items()[STATUS_ITEM].text, "共 0 个任务");
        create(&host, &mut plugin, "到期", Some(now_ms() - 1_000));
        create(&host, &mut plugin, "以后", Some(now_ms() + 3_600_000));
        let item = host.status_items()[STATUS_ITEM].clone();
        assert_eq!(item.text, "共 2 个任务 · 1 个到期");
        assert_eq!(item.command.as_deref(), Some("open"));
    }

    #[test]
    fn a_language_change_reaches_both_pages_within_a_tick() {
        let host = test_host();
        host.set_locale("en");
        let mut plugin = activate(&host);
        board(&host, &mut plugin, r#"{"op":"ready"}"#);
        create(&host, &mut plugin, "One", None);
        board(&host, &mut plugin, r#"{"op":"detail","id":"1"}"#);
        assert_eq!(latest_of(&host, VIEW, "init").unwrap()["locale"].as_str(), Some("en"));

        host.set_locale("zh-CN");
        Plugin::handle_events(&mut plugin, &[Event::Scheduled], &host.invocation());
        assert_eq!(latest_of(&host, VIEW, "init").unwrap()["locale"].as_str(), Some("zh-CN"));
        assert_eq!(latest_of(&host, DETAIL, "init").unwrap()["locale"].as_str(), Some("zh-CN"));
    }

    #[test]
    fn the_first_start_points_at_the_board_once() {
        let host = test_host();
        host.set_locale("en");
        let mut plugin = TaskBoard::default();
        Plugin::activate(&mut plugin, &host.context("open-task")).unwrap();
        let balloons = host.notifications_with_actions();
        assert_eq!(balloons.len(), 1);
        assert_eq!(balloons[0].notification.title, "Task Board is ready");
        assert_eq!(balloons[0].actions.len(), 1);
        assert_eq!(balloons[0].actions[0].command, "open");
        assert!(host.storage().contains_key(ANNOUNCED));

        let mut again = TaskBoard::default();
        Plugin::activate(&mut again, &host.context("open-task")).unwrap();
        assert_eq!(host.notifications_with_actions().len(), 1, "the hint is shown once");
    }

    /// The manifest is the contract with the IDE: a command a notification
    /// names but the manifest does not declare fails at runtime, and a path
    /// that does not exist fails the install.
    #[test]
    fn the_manifest_declares_everything_the_code_uses() {
        let manifest = include_str!("../plugin.toml");
        for command in COMMANDS {
            let entry = format!("[[contributes.commands]]\nid = \"{command}\"");
            assert!(manifest.contains(&entry), "plugin.toml does not declare the command {command}");
        }
        for command in ["send-task", "snooze-task", "open", "snooze-all"] {
            assert!(
                manifest.contains(&format!("\"{command}\"")),
                "the reminder uses {command}, and the manifest must declare it"
            );
        }
        assert!(manifest.contains("command = \"open\""), "the status bar item runs the open command");
        for path in ["web/index.html", "web/detail.html", "icons/plugin.svg", "icons/plugin-dark.svg", "icons/board.svg"] {
            assert!(std::path::Path::new(path).exists(), "{path} is part of the package");
        }
        assert!(manifest.contains("engines.openidea = \"^1.18\""));
        assert!(manifest.contains("wasm = \"dist/plugin.wasm\""));
        assert!(manifest.contains("activation = [\"on-view:board\", \"on-startup-finished\", \"on-schedule:60\"]"));
        assert!(manifest.contains("location = \"bottom\""), "the board docks at the bottom, in the lower-left stripe group");
        assert!(!manifest.contains("menu = \"mainToolbar\""), "the board does not take a main-toolbar button");
        assert!(!manifest.contains("secondary = true"), "the board's bottom dock is primary, not the bottom-right split");
        assert!(manifest.contains("icon = \"icons/board.svg\""), "the view and the command show the board icon");
        // The IDE's icon renderer keeps only the root's viewBox, so presentation
        // attributes on the root SVG would be dropped and the icon would be invisible.
        let board_icon = std::fs::read_to_string("icons/board.svg").unwrap();
        let root = &board_icon[..board_icon.find('>').unwrap()];
        assert!(!root.contains("stroke="), "the board icon's stroke belongs on the shapes, not the root");
        assert!(!root.contains("fill="), "the board icon's fill belongs on the shapes, not the root");
        assert!(manifest.contains("[[contributes.dialogs]]"), "the detail form is a dialog");
        assert!(manifest.contains("web = \"web/detail.html\""), "the dialog's page is declared");
        assert!(manifest.contains("required = [\"storage\", \"project.read\", \"project.write\"]"));
        // The GitHub pull declares exactly the grants it uses: the token store,
        // the network host and the remotes read that fills the project's default.
        for capability in ["ide.commands", "secrets", "vcs.read", "net:api.github.com"] {
            let declared = manifest.contains(&format!("\"{capability}\""));
            assert!(declared, "plugin.toml does not declare {capability}");
            assert!(manifest.contains("optional = ["), "{capability} is an optional grant");
        }
        assert!(manifest.contains("schema = \"settings.json\""), "the sync settings are declared");
        assert!(std::path::Path::new("settings.json").exists(), "settings.json is part of the package");
        // The token is a declared secret, so Settings › Plugins › Task Board
        // shows a password field whose value goes to the OS credential store.
        // It must never become an ordinary settings property (those are plain
        // JSON in settings.toml, and Settings Sync would carry them along).
        assert!(
            manifest.contains(&format!("[[contributes.secrets]]\nname = \"{}\"", github::TOKEN_SECRET)),
            "plugin.toml does not declare the GitHub token secret"
        );
        assert!(manifest.contains("label = \"GitHub token\""), "the secret needs a settings-page label");
        let settings = std::fs::read_to_string("settings.json").unwrap();
        assert!(!settings.to_ascii_lowercase().contains("token"), "the token must not be a settings property");
        // The settings page shows the descriptions from the manifest, translated
        // by the catalog: a description the catalog does not key is shown raw.
        let catalog = i18n::page_strings("en");
        let parsed: Value = serde_json::from_str(&settings).unwrap();
        for (name, property) in parsed["properties"].as_object().unwrap() {
            for field in ["title", "description"] {
                let text = property[field].as_str().unwrap_or_else(|| panic!("{name} has no {field}"));
                assert!(
                    catalog.contains_key(text),
                    "{name}.{field} is not in the catalog, so the settings page cannot translate it: {text}"
                );
            }
        }
    }

    /* -------------------------------------------------- legacy board adoption */

    /// The legacy (no-project) board with one task that is already due.
    fn legacy_board_with_overdue_task() -> Board {
        let mut board = Board::new();
        board
            .create(
                now_ms(),
                TaskFields {
                    title: "Old task".into(),
                    execute_at: Some(now_ms() - 60_000),
                    ..TaskFields::default()
                },
            )
            .unwrap();
        board
    }

    #[test]
    fn a_scheduled_tick_does_not_move_the_legacy_board_into_a_project() {
        let host = test_host();
        host.add_project("/project/b");
        store::save(None, &legacy_board_with_overdue_task()).unwrap();

        let mut plugin = activate(&host);
        Plugin::handle_events(&mut plugin, &[Event::Scheduled], &host.invocation());

        assert!(host.storage().get(store::KEY).is_some(), "the legacy board stays where it is");
        assert!(host.storage().get(store::MIGRATED).is_none(), "no project took it over");
        let project = host.invocation().project().expect("mock project");
        assert!(
            project.read_file(store::PROJECT_FILE).is_err(),
            "no board file was written into a project"
        );
        assert!(host.notifications().is_empty(), "a project without a board has nothing to remind");
    }

    #[test]
    fn opening_the_board_adopts_the_legacy_board_once() {
        let host = test_host();
        store::save(None, &legacy_board_with_overdue_task()).unwrap();

        let mut plugin = activate(&host);
        Plugin::run_command(&mut plugin, "open", &host.invocation(), None).unwrap();

        let project = host.invocation().project().expect("mock project");
        let written: Board = serde_json::from_str(&project.read_file(store::PROJECT_FILE).unwrap()).unwrap();
        assert_eq!(
            written.tasks.len(),
            1,
            "the project the board was opened in takes the legacy tasks"
        );
        assert!(host.storage().get(store::KEY).is_none(), "the global copy is gone");
        assert!(host.storage().get(store::MIGRATED).is_some());
    }
}



