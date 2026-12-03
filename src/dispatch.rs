//! Handing a task to the IDE's coding agent, and moving a due time.
//!
//! OpenIDEA has no way for a plugin to *start* an agent task: `agents.newTask`
//! is the IDE action that opens the New Task page with the text prefilled, and
//! the user reviews and sends it there. That action needs `ide.commands` and an
//! open project, so the hand-off checks both before it claims success.

use openidea_plugin::host;
use openidea_plugin::Error;

use crate::i18n;
use crate::model::{Board, Task};

/// The IDE action that opens the New Task page with the message prefilled.
pub const AGENT_ACTION: &str = "agents.newTask";

/// What to tell the user after an operation: a line for a toast, a message or
/// a command's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Feedback {
    Info(String),
    Error(String),
}

impl Feedback {
    /// The page's toast level.
    pub fn level(&self) -> &'static str {
        match self {
            Self::Info(_) => "info",
            Self::Error(_) => "error",
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Info(text) | Self::Error(text) => text,
        }
    }
}

/// The result of a hand-off: whether the task now counts as sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandOff {
    pub sent: bool,
    pub feedback: Feedback,
}

/// Sends `id` to the agent. `project_open` is the invoking window's project:
/// without one the action is silently skipped by the IDE, so it is refused here
/// instead of marking a task sent that never reached the agent.
pub fn send_task(board: &mut Board, now: i64, id: &str, project_open: bool, tag: &str) -> HandOff {
    let Some(text) = board.task(id).map(Task::agent_text) else {
        return HandOff { sent: false, feedback: Feedback::Error(i18n::t_at(tag, "msg.error.noTask")) };
    };
    if !project_open {
        return HandOff { sent: false, feedback: Feedback::Error(i18n::t_at(tag, "msg.error.noProject")) };
    }
    match host::execute_command(AGENT_ACTION, Some(&text)) {
        Ok(_) => {
            board.mark_sent(now, id);
            HandOff { sent: true, feedback: Feedback::Info(i18n::t_at(tag, "msg.info.sent")) }
        }
        Err(Error::Denied(_)) => HandOff { sent: false, feedback: Feedback::Error(i18n::t_at(tag, "msg.error.denied")) },
        Err(error) => HandOff {
            sent: false,
            feedback: Feedback::Error(i18n::fmt_at(tag, "msg.error.sendFailed", &[("reason", &error.to_string())])),
        },
    }
}

/// Moves one task's execution time `minutes` ahead and forgets its reminder.
pub fn snooze(board: &mut Board, now: i64, id: &str, minutes: u32, tag: &str) -> Feedback {
    match board.snooze(now, id, minutes) {
        Some(_) => Feedback::Info(i18n::fmt_at(tag, "msg.info.snoozed", &[("n", &minutes.to_string())])),
        None => Feedback::Error(i18n::t_at(tag, "msg.error.noTask")),
    }
}
