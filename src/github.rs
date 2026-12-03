//! Pulling GitHub Projects v2 items into the board.
//!
//! The button, the `sync-now` command and the board page all end up here. One
//! run scans the project page by page (at most [`MAX_PAGES`]) and merges every
//! Issue into the board; the merge is idempotent, so a crash mid-way, a second
//! click or a closed window can never duplicate or lose a card.
//!
//! The token never enters the plugin: requests carry `{{secret:github_token}}`
//! and the IDE fills it in.

use std::collections::HashSet;

use openidea_plugin::host;
use openidea_plugin::host::Project;
use openidea_plugin::Error;
use serde_json::{json, Value};

use crate::i18n;
use crate::model::{Board, External, RemoteSnapshot, Status, TaskFields, details_of, hash_fields, title_of};
use crate::store;

/// The secret holding the token; the IDE substitutes it into the request header.
pub const TOKEN_SECRET: &str = "github_token";
/// The GraphQL endpoint.
pub const API_URL: &str = "https://api.github.com/graphql";
/// Items per page; GitHub refuses more than 100.
const PAGE_SIZE: u32 = 100;
/// Most pages one click reads: beyond that the user clicks again.
const MAX_PAGES: u32 = 10;
/// A project larger than this is refused instead of flooding a 500-card board.
const MAX_ITEMS: u64 = 1000;
/// One request's ceiling: the plugin runs on the host's scheduling thread.
const TIMEOUT_MS: u32 = 10_000;

const ITEMS_QUERY: &str = r#"query ProjectItems($project: ID!, $first: Int!, $after: String) {
  node(id: $project) {
    ... on ProjectV2 {
      items(first: $first, after: $after, orderBy: {field: POSITION, direction: ASC}) {
        totalCount
        pageInfo { hasNextPage endCursor }
        nodes {
          id
          isArchived
          content {
            __typename
            ... on Issue {
              number
              title
              body
              state
              url
              updatedAt
              repository { nameWithOwner }
            }
          }
          status: fieldValueByName(name: "Status") {
            ... on ProjectV2ItemFieldSingleSelectValue { name }
          }
        }
      }
    }
  }
}"#;

const PROJECT_QUERY: &str = r#"query Project($owner: String!, $number: Int!) {
  organization(login: $owner) { projectV2(number: $number) { id title } }
  user(login: $owner) { projectV2(number: $number) { id title } }
}"#;

const VIEWER_QUERY: &str = "query { viewer { login } }";

/// What one run did, for the page and the toast.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub updated: usize,
    pub detached: usize,
    pub conflicts: usize,
    /// Issues whose Status option the mapping does not know.
    pub unmapped: usize,
    /// Issues the board could not take (full board, oversized body…).
    pub skipped: usize,
    pub pages: u32,
    pub truncated: bool,
}

impl Counts {
    /// Nothing visible changed.
    pub fn quiet(&self) -> bool {
        self.added == 0 && self.updated == 0 && self.detached == 0 && self.conflicts == 0
    }
}

/// Why a run stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No token, or no project configured.
    NotConnected,
    /// The typed project is not a project URL or `owner/number`.
    Config,
    Auth,
    /// The `net:` / `secrets` capability is missing.
    Denied,
    NotFound,
    RateLimit,
    TooLarge,
    Network(String),
}

impl Failure {
    pub fn message(&self, tag: &str) -> String {
        match self {
            Self::NotConnected => i18n::t_at(tag, "msg.sync.noConfig"),
            Self::Config => i18n::t_at(tag, "msg.error.syncConfig"),
            Self::Auth => i18n::t_at(tag, "msg.error.syncAuth"),
            Self::Denied => i18n::t_at(tag, "msg.error.syncDenied"),
            Self::NotFound => i18n::t_at(tag, "msg.error.syncNotFound"),
            Self::RateLimit => i18n::t_at(tag, "msg.error.syncRate"),
            Self::TooLarge => i18n::t_at(tag, "msg.error.syncTooMany"),
            Self::Network(reason) => i18n::fmt_at(tag, "msg.error.syncNetwork", &[("reason", reason)]),
        }
    }
}

/// Whether a token is stored. `false` means the button offers to connect.
pub fn connected() -> bool {
    host::secret_is_set(TOKEN_SECRET)
}

/// One issue as the project shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteIssue {
    item_id: String,
    repo: String,
    number: u64,
    title: String,
    body: String,
    state: String,
    url: String,
    updated_at: i64,
    status: Option<String>,
}

/// The repositories a run takes; empty takes every one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoFilter {
    repos: Vec<String>,
}

impl RepoFilter {
    /// `configured` is the comma-separated list the user gave; `fallback` is the
    /// open project's origin, used only when it belongs to the same owner as the
    /// board (so a GitLab origin cannot silently hide every issue).
    pub fn new(configured: &str, fallback: &str, owner: &str) -> Self {
        let mut repos: Vec<String> = configured
            .split(',')
            .map(|entry| entry.trim().to_ascii_lowercase())
            .filter(|entry| !entry.is_empty())
            .collect();
        if repos.is_empty() {
            let fallback = fallback.trim().to_ascii_lowercase();
            let same_owner = fallback
                .split_once('/')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(owner));
            if same_owner {
                repos.push(fallback);
            }
        }
        Self { repos }
    }

    pub fn accepts(&self, repo: &str) -> bool {
        if self.repos.is_empty() {
            return true;
        }
        let repo = repo.to_ascii_lowercase();
        self.repos.iter().any(|wanted| wanted == &repo)
    }
}

/// Reads token + project + every page, merging each page as it arrives.
///
/// `progress` is called after every saved page, so the page can show how far
/// the run got.
pub fn run(
    board: &mut Board,
    now: i64,
    default_repo: &str,
    store_project: Option<&Project>,
    progress: &mut dyn FnMut(u32),
) -> Result<Counts, Failure> {
    if !connected() {
        return Err(Failure::NotConnected);
    }
    let project = board.sync.config.project.trim().to_owned();
    if project.is_empty() {
        return Err(Failure::NotConnected);
    }
    let (owner, number) = parse_project(&project).ok_or(Failure::Config)?;

    let project_id = match board.sync.config.project_id.clone() {
        Some(id) => id,
        None => {
            let (id, title) = resolve_project(&owner, number)?;
            board.sync.config.project_id = Some(id.clone());
            board.sync.config.project_title = Some(title);
            id
        }
    };

    let filter = RepoFilter::new(&board.sync.config.repo_filter, default_repo, &owner);
    let mut counts = Counts::default();
    let mut seen: HashSet<(String, u64)> = HashSet::new();
    let mut after: Option<String> = None;

    loop {
        let data = graphql(ITEMS_QUERY, json!({"project": project_id, "first": PAGE_SIZE, "after": after}))?;
        let items = data.pointer("/node/items").ok_or(Failure::NotFound)?;
        if counts.pages == 0 {
            let total = items.get("totalCount").and_then(Value::as_u64).unwrap_or(0);
            if total > MAX_ITEMS {
                return Err(Failure::TooLarge);
            }
        }
        for node in items.get("nodes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            if let Some(issue) = parse_item(node) {
                apply_issue(board, &issue, &mut seen, &mut counts, now, &filter);
            }
        }
        counts.pages += 1;
        progress(counts.pages);
        // Every page is a save point: a crash loses at most the pages not read.
        let _ = store::save(store_project, board);

        let has_next = items.pointer("/pageInfo/hasNextPage").and_then(Value::as_bool).unwrap_or(false);
        if !has_next {
            break;
        }
        if counts.pages >= MAX_PAGES {
            counts.truncated = true;
            break;
        }
        after = items.pointer("/pageInfo/endCursor").and_then(Value::as_str).map(str::to_owned);
        if after.is_none() {
            break;
        }
    }

    detach_missing(board, &seen, &filter, &mut counts);
    board.sync.last_success_at = Some(now);
    board.sync.last_error = None;
    let _ = store::save(store_project, board);
    Ok(counts)
}

/// Merges one issue. Idempotent: a second run over the same data changes
/// nothing, and a card the user edited is never overwritten.
fn apply_issue(
    board: &mut Board,
    issue: &RemoteIssue,
    seen: &mut HashSet<(String, u64)>,
    counts: &mut Counts,
    now: i64,
    filter: &RepoFilter,
) {
    if !filter.accepts(&issue.repo) {
        return;
    }
    if let Some(at) = board.tombstoned_at(&issue.repo, issue.number) {
        if issue.updated_at <= at {
            return;
        }
        // GitHub touched it after the user deleted the card: the user wants it
        // back, so the tombstone goes away with it.
        board.forget_tombstone(&issue.repo, issue.number);
    }
    seen.insert((issue.repo.clone(), issue.number));

    let mapped = map_status(issue.status.as_deref(), &issue.state);
    if issue.status.as_deref().is_some_and(|name| classify(name).is_none()) {
        counts.unmapped += 1;
    }
    let Ok(title) = title_of(&issue.title) else {
        counts.skipped += 1;
        return;
    };
    let Ok(details) = details_of(&issue.body) else {
        counts.skipped += 1;
        return;
    };

    let Some(index) = board.imported_at(&issue.repo, issue.number) else {
        let fields = TaskFields { title, details, status: Some(mapped), execute_at: None };
        let external = External {
            provider: "github".into(),
            repo: issue.repo.clone(),
            number: issue.number,
            url: issue.url.clone(),
            item_id: issue.item_id.clone(),
            remote_updated_at: issue.updated_at,
            remote_status: issue.status.clone().unwrap_or_default(),
            local_hash: String::new(),
            detached: false,
            conflict: false,
            local_wins: false,
            conflict_snapshot: None,
        };
        if board.import(now, fields, external).is_none() {
            counts.skipped += 1;
        } else {
            counts.added += 1;
        }
        return;
    };

    let task = &mut board.tasks[index];
    let Some(external) = task.external.as_mut() else { return };
    let current = hash_fields(&task.title, &task.details, task.status);
    // A card the user chose to keep is theirs from then on: GitHub changing it
    // again asks a new question instead of replacing what they wrote.
    let local_edited = current != external.local_hash || external.local_wins;
    // What the remote said last: a declined snapshot, or the card's own fields
    // (which are the remote's while the user has not touched them). Comparing
    // content, not `updatedAt`, means a new label on an issue cannot invent a
    // conflict out of nothing.
    let last_remote = external.conflict_snapshot.clone().unwrap_or_else(|| RemoteSnapshot {
        title: task.title.clone(),
        details: task.details.clone(),
        status: task.status,
    });
    let content_changed =
        last_remote.title != title || last_remote.details != details || last_remote.status != mapped;

    if content_changed {
        if local_edited {
            if !external.conflict {
                counts.conflicts += 1;
            }
            external.conflict = true;
            external.conflict_snapshot =
                Some(RemoteSnapshot { title: title.clone(), details: details.clone(), status: mapped });
        } else {
            let visible = task.title != title || task.details != details || task.status != mapped;
            task.title = title;
            task.details = details;
            task.status = mapped;
            if visible {
                task.updated_at = now;
                counts.updated += 1;
            }
            external.local_hash = hash_fields(&task.title, &task.details, task.status);
            external.conflict = false;
            external.conflict_snapshot = None;
        }
    }

    external.item_id = issue.item_id.clone();
    external.url = issue.url.clone();
    external.remote_updated_at = issue.updated_at;
    external.remote_status = issue.status.clone().unwrap_or_default();
    external.detached = false;
}

/// Cards whose issue is no longer in the project stay, but stop syncing.
fn detach_missing(board: &mut Board, seen: &HashSet<(String, u64)>, filter: &RepoFilter, counts: &mut Counts) {
    for task in &mut board.tasks {
        let Some(external) = task.external.as_mut() else { continue };
        if !filter.accepts(&external.repo) || external.detached {
            continue;
        }
        if !seen.contains(&(external.repo.clone(), external.number)) {
            external.detached = true;
            counts.detached += 1;
        }
    }
}

/// Resolves a conflict the user picked in the dialog. `true` when the card was
/// there and is now settled.
pub fn resolve_conflict(board: &mut Board, now: i64, id: &str, take_remote: bool) -> bool {
    let Some(index) = board.tasks.iter().position(|task| task.id == id) else { return false };
    let task = &mut board.tasks[index];
    let Some(external) = task.external.as_mut() else { return false };
    if !external.conflict {
        return false;
    }
    if take_remote {
        if let Some(snapshot) = external.conflict_snapshot.clone() {
            task.title = snapshot.title;
            task.details = snapshot.details;
            task.status = snapshot.status;
            task.updated_at = now;
        }
        external.conflict_snapshot = None;
        external.local_wins = false;
        external.local_hash = hash_fields(&task.title, &task.details, task.status);
    } else {
        // The snapshot stays: "use GitHub's version" is still one click away if
        // the issue changes again.
        external.local_wins = true;
        external.local_hash = hash_fields(&task.title, &task.details, task.status);
    }
    external.conflict = false;
    true
}

/// `Todo` / `Backlog` → todo, `In Progress` / `In review` → doing,
/// `Done` → done. An option the table does not know falls back to the issue's
/// own state, so a closed issue never shows up as a fresh to-do.
pub fn map_status(status: Option<&str>, state: &str) -> Status {
    if let Some(status) = status {
        if let Some(mapped) = classify(status) {
            return mapped;
        }
    }
    if state.eq_ignore_ascii_case("closed") { Status::Done } else { Status::Todo }
}

fn classify(status: &str) -> Option<Status> {
    let key = normalize(status);
    match key.as_str() {
        "done" | "complete" | "completed" | "closed" | "shipped" | "released" => Some(Status::Done),
        "in progress" | "in-progress" | "doing" | "in review" | "in-review" | "review" | "started" => {
            Some(Status::Doing)
        }
        "todo" | "to do" | "backlog" | "next" | "planned" | "new" => Some(Status::Todo),
        _ => None,
    }
}fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

/// `https://github.com/orgs/acme/projects/12`, `.../users/me/projects/3` or
/// `acme/12`.
pub fn parse_project(input: &str) -> Option<(String, u32)> {
    let text = input.trim().trim_end_matches('/');
    if text.is_empty() {
        return None;
    }
    if text.split_once("://").is_some() {
        let segments: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
        let at = segments.iter().position(|part| *part == "projects")?;
        let number: u32 = segments.get(at + 1)?.parse().ok()?;
        let owner = segments.get(at.checked_sub(1)?)?;
        if number == 0 || owner.is_empty() {
            return None;
        }
        return Some(((*owner).to_owned(), number));
    }
    let (owner, number) = text.split_once('/')?;
    let number: u32 = number.trim().parse().ok()?;
    if number == 0 || owner.trim().is_empty() {
        return None;
    }
    Some((owner.trim().to_owned(), number))
}

/// `owner/repo` out of an origin remote, in either the URL or the scp form.
pub fn repo_from_remotes(remotes: &[(String, String)]) -> String {
    let origin = remotes.iter().find(|(name, _)| name == "origin").map(|(_, url)| url);
    let candidates = origin.into_iter().chain(remotes.iter().map(|(_, url)| url));
    for url in candidates {
        if let Some(repo) = parse_remote(url) {
            return repo;
        }
    }
    String::new()
}

fn parse_remote(url: &str) -> Option<String> {
    let text = url.trim().trim_end_matches('/');
    let text = text.strip_suffix(".git").unwrap_or(text);
    let path = if let Some((_, rest)) = text.split_once("://") {
        rest.split_once('/').map(|(_, path)| path)?
    } else {
        text.split_once(':').map(|(_, path)| path)?
    };
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if segments.len() != 2 {
        return None;
    }
    Some(format!("{}/{}", segments[0], segments[1]))
}

/// Confirms a token and returns the login it belongs to.
pub fn viewer_login() -> Result<String, Failure> {
    let data = graphql(VIEWER_QUERY, json!({}))?;
    data.pointer("/viewer/login")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(Failure::Auth)
}

fn resolve_project(owner: &str, number: u32) -> Result<(String, String), Failure> {
    let data = graphql(PROJECT_QUERY, json!({"owner": owner, "number": number}))?;
    for key in ["organization", "user"] {
        if let Some(project) = data.pointer(&format!("/{key}/projectV2")) {
            if let (Some(id), Some(title)) = (project.get("id").and_then(Value::as_str), project.get("title").and_then(Value::as_str)) {
                return Ok((id.to_owned(), title.to_owned()));
            }
        }
    }
    Err(Failure::NotFound)
}

fn graphql(query: &str, variables: Value) -> Result<Value, Failure> {
    let body = json!({"query": query, "variables": variables}).to_string();
    let request = openidea_plugin::HttpRequest {
        method: "POST".into(),
        url: API_URL.into(),
        headers: vec![
            ("Authorization".into(), format!("Bearer {{{{secret:{TOKEN_SECRET}}}}}")),
            ("Accept".into(), "application/vnd.github+json".into()),
            ("Content-Type".into(), "application/json".into()),
            ("User-Agent".into(), "open-task".into()),
        ],
        body: Some(body.into_bytes()),
        timeout_ms: Some(TIMEOUT_MS),
    };
    let response = host::fetch(&request).map_err(|error| match error {
        Error::Denied(_) => Failure::Denied,
        Error::NotFound(_) => Failure::Auth,
        Error::Cancelled => Failure::Network("cancelled".into()),
        other => Failure::Network(other.to_string()),
    })?;

    match response.status {
        200..=299 => {}
        401 => return Err(Failure::Auth),
        403 => {
            let exhausted = header(&response.headers, "x-ratelimit-remaining").is_some_and(|left| left.trim() == "0");
            return Err(if exhausted { Failure::RateLimit } else { Failure::Auth });
        }
        404 => return Err(Failure::NotFound),
        429 => return Err(Failure::RateLimit),
        status => return Err(Failure::Network(format!("HTTP {status}"))),
    }

    let value: Value = serde_json::from_slice(&response.body).map_err(|error| Failure::Network(error.to_string()))?;
    let data = value.get("data").filter(|data| !data.is_null());
    let Some(data) = data else {
        let message = value
            .pointer("/errors/0/message")
            .and_then(Value::as_str)
            .unwrap_or("no data")
            .to_owned();
        return Err(if message.contains("Could not resolve") { Failure::NotFound } else { Failure::Network(message) });
    };
    Ok(data.clone())
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn parse_item(node: &Value) -> Option<RemoteIssue> {
    if node.get("isArchived").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let content = node.get("content")?;
    if content.get("__typename").and_then(Value::as_str) != Some("Issue") {
        return None;
    }
    Some(RemoteIssue {
        item_id: node.get("id").and_then(Value::as_str)?.to_owned(),
        repo: content.pointer("/repository/nameWithOwner").and_then(Value::as_str)?.to_owned(),
        number: content.get("number").and_then(Value::as_u64)?,
        title: content.get("title").and_then(Value::as_str).unwrap_or("").to_owned(),
        body: content.get("body").and_then(Value::as_str).unwrap_or("").to_owned(),
        state: content.get("state").and_then(Value::as_str).unwrap_or("OPEN").to_owned(),
        url: content.get("url").and_then(Value::as_str).unwrap_or("").to_owned(),
        updated_at: content.get("updatedAt").and_then(Value::as_str).and_then(parse_time).unwrap_or(0),
        status: node.pointer("/status/name").and_then(Value::as_str).map(str::to_owned),
    })
}

/// GitHub's `2024-01-01T12:00:00Z` as UTC milliseconds. No time zone database
/// is needed: only UTC and explicit offsets appear in these fields.
pub fn parse_time(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' || bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    let hour: i64 = text.get(11..13)?.parse().ok()?;
    let minute: i64 = text.get(14..16)?.parse().ok()?;
    let second: i64 = text.get(17..19)?.parse().ok()?;

    let mut rest = text.get(19..)?;
    let mut millis = 0i64;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits: String = fraction.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return None;
        }
        let taken = digits.len().min(3);
        for byte in digits.bytes().take(taken) {
            millis = millis * 10 + i64::from(byte - b'0');
        }
        millis *= 10i64.pow((3 - taken) as u32);
        rest = fraction.get(digits.len()..)?;
    }
    let offset = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hours: i64 = rest.get(1..3)?.parse().ok()?;
            let minutes: i64 = rest.get(4..6)?.parse().ok()?;
            sign * (hours * 3600 + minutes * 60)
        }
    };

    let days = days_from_civil(year, month, day)?;
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - offset) * 1000 + millis)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Board;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::HttpResponse;

    fn now() -> i64 {
        1_760_000_000_000
    }

    /// A page of items as GitHub answers it.
    fn page(items: &str, has_next: bool, cursor: &str) -> String {
        format!(
            r#"{{"data":{{"node":{{"items":{{"totalCount":{},
              "pageInfo":{{"hasNextPage":{},"endCursor":{}}},
              "nodes":[{items}]}}}}}}}}"#,
            items_len(items),
            has_next,
            serde_json::json!(cursor)
        )
    }

    fn items_len(items: &str) -> usize {
        if items.trim().is_empty() { 0 } else { items.matches("\"id\":\"PVTI").count() }
    }

    fn issue(item: &str, repo: &str, number: u64, status: Option<&str>, state: &str, updated: &str) -> String {
        let status = match status {
            Some(name) => format!(r#","status":{{"name":{}}}"#, serde_json::json!(name)),
            None => String::new(),
        };
        format!(
            r#"{{"id":"{item}","isArchived":false,
               "content":{{"__typename":"Issue","number":{number},"title":"Issue {number}",
                 "body":"body {number}","state":"{state}","url":"https://github.com/{repo}/issues/{number}",
                 "updatedAt":"{updated}","repository":{{"nameWithOwner":"{repo}"}}}}{status}}}"#
        )
    }

    fn board_with_project(project: &str) -> Board {
        let mut board = Board::new();
        board.sync.config.project = project.into();
        // The node id is what a pull after the first one reuses; resolving it
        // costs a request, so the tests that do not exercise resolution set it.
        board.sync.config.project_id = Some("PVT_1".into());
        board
    }

    /// Installs a host that answers GraphQL from `pages` (in order), with the
    /// capabilities and token the sync needs.
    fn host_with(pages: Vec<String>) -> MockHost {
        let host = MockHost::install().with_capabilities(&["storage", "secrets", "net:api.github.com", "vcs.read"]);
        host.set_secret(TOKEN_SECRET, "t0ken");
        let remaining = std::cell::RefCell::new(pages);
        host.on_fetch(move |_request| {
            let mut pages = remaining.borrow_mut();
            Ok(HttpResponse { status: 200, headers: Vec::new(), body: pages.remove(0).into_bytes() })
        });
        host
    }

    fn run_once(host: &MockHost, board: &mut Board) -> Result<Counts, Failure> {
        let _ = host;
        run(board, now(), "", None, &mut |_| {})
    }

    #[test]
    fn a_project_is_a_url_or_owner_over_number() {
        assert_eq!(parse_project("https://github.com/orgs/acme/projects/12"), Some(("acme".into(), 12)));
        assert_eq!(parse_project("https://github.com/users/me/projects/3/"), Some(("me".into(), 3)));
        assert_eq!(parse_project("acme/12"), Some(("acme".into(), 12)));
        assert_eq!(parse_project("  acme / 7 "), Some(("acme".into(), 7)));
        assert_eq!(parse_project("acme"), None);
        assert_eq!(parse_project("https://github.com/orgs/acme"), None);
        assert_eq!(parse_project("acme/0"), None);
        assert_eq!(parse_project(""), None);
    }

    #[test]
    fn the_origin_remote_names_the_repository() {
        let remotes = vec![
            ("upstream".to_owned(), "https://github.com/acme/upstream.git".to_owned()),
            ("origin".to_owned(), "git@github.com:acme/api.git".to_owned()),
        ];
        assert_eq!(repo_from_remotes(&remotes), "acme/api");
        assert_eq!(repo_from_remotes(&[]), "");
        // No origin: the first usable remote still names the repository.
        let mirror = vec![("upstream".to_owned(), "https://gitlab.com/x/y.git".to_owned())];
        assert_eq!(repo_from_remotes(&mirror), "x/y");
    }

    #[test]
    fn statuses_map_to_the_three_columns_and_fall_back_to_the_issue_state() {
        assert_eq!(map_status(Some("Todo"), "OPEN"), Status::Todo);
        assert_eq!(map_status(Some("Backlog"), "OPEN"), Status::Todo);
        assert_eq!(map_status(Some("In Progress"), "OPEN"), Status::Doing);
        assert_eq!(map_status(Some("in  review"), "OPEN"), Status::Doing);
        assert_eq!(map_status(Some("Done"), "OPEN"), Status::Done, "Status wins over state");
        assert_eq!(map_status(Some("Done"), "CLOSED"), Status::Done);
        assert_eq!(map_status(None, "CLOSED"), Status::Done);
        assert_eq!(map_status(None, "OPEN"), Status::Todo);
        assert_eq!(map_status(Some("Shipped"), "OPEN"), Status::Done);
        assert_eq!(map_status(Some("Icebox"), "OPEN"), Status::Todo, "unknown option, open issue");
    }

    #[test]
    fn github_timestamps_become_utc_milliseconds() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2024-01-01T12:00:00Z"), Some(1_704_110_400_000));
        assert_eq!(parse_time("2024-01-01T12:00:00.123Z"), Some(1_704_110_400_123));
        assert_eq!(parse_time("2024-01-01T13:00:00+01:00"), Some(1_704_110_400_000));
        assert_eq!(parse_time("not a time"), None);
        assert_eq!(parse_time("2024-13-01T00:00:00Z"), None);
    }

    #[test]
    fn the_repository_filter_is_case_insensitive_and_falls_back_to_the_origin() {
        assert!(RepoFilter::new("", "", "acme").accepts("anything/at-all"), "no filter takes everything");
        assert_eq!(RepoFilter::new("ACME/api, acme/web", "", "acme").accepts("acme/Api"), true);
        assert!(!RepoFilter::new("acme/api", "", "acme").accepts("acme/web"));
        // No configured filter, but the open project's origin belongs to the same owner.
        let fallback = RepoFilter::new("", "acme/api", "acme");
        assert!(fallback.accepts("acme/api"));
        assert!(!fallback.accepts("other/thing"));
        // A foreign origin (GitLab, another owner) is not a filter: it would hide everything.
        assert!(RepoFilter::new("", "x/y", "acme").accepts("acme/api"), "a foreign origin filters nothing");
    }

    #[test]
    fn a_page_of_issues_becomes_cards_and_a_second_pull_changes_nothing() {
        let pages = vec![page(
            &[
                issue("PVTI_1", "acme/api", 1, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z"),
                issue("PVTI_2", "acme/api", 2, Some("In Progress"), "OPEN", "2024-01-02T12:00:00Z"),
                issue("PVTI_3", "acme/api", 3, Some("Done"), "CLOSED", "2024-01-03T12:00:00Z"),
            ]
            .join(","),
            false,
            "",
        )];
        let host = host_with(pages);
        let mut board = board_with_project("acme/7");
        let counts = run_once(&host, &mut board).unwrap();
        assert_eq!(counts.added, 3);
        assert_eq!(counts.updated, 0);
        let statuses: Vec<Status> = board.tasks.iter().map(|task| task.status).collect();
        assert_eq!(statuses, [Status::Todo, Status::Doing, Status::Done]);
        let external = board.tasks[1].external.as_ref().unwrap();
        assert_eq!((external.repo.as_str(), external.number), ("acme/api", 2));
        assert_eq!(external.remote_status, "In Progress");
        assert_eq!(board.tasks[0].title, "Issue 1");
        assert_eq!(board.tasks[0].details, "body 1");
        assert!(board.sync.last_success_at.is_some());

        // The host answered one page; a second pull cannot start. The
        // idempotence is checked by applying the same page twice instead.
        let before = board.clone();
        let mut again = before.clone();
        let mut seen = HashSet::new();
        let mut counts = Counts::default();
        let node: Value = serde_json::from_str(
            &format!("[{}]", issue("PVTI_1", "acme/api", 1, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")),
        )
        .unwrap();
        let issue_value = parse_item(&node[0]).unwrap();
        apply_issue(&mut again, &issue_value, &mut seen, &mut counts, now(), &RepoFilter::default());
        assert_eq!(again, before, "the same issue applied twice changes nothing");
        assert_eq!(counts, Counts::default());
    }

    #[test]
    fn a_pull_follows_the_pages_until_the_last_one() {
        let first = page(
            &[issue("PVTI_1", "acme/api", 1, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")].join(","),
            true,
            "cursor-1",
        );
        let second = page(&[issue("PVTI_2", "acme/api", 2, Some("Todo"), "OPEN", "2024-01-02T12:00:00Z")].join(","), false, "");
        let host = host_with(vec![first, second]);
        let mut board = board_with_project("acme/7");
        let counts = run_once(&host, &mut board).unwrap();
        assert_eq!(counts.pages, 2);
        assert_eq!(counts.added, 2);
        // The second request carried the cursor the first page named.
        let requests = host.requests();
        assert_eq!(requests.len(), 2);
        assert!(String::from_utf8_lossy(requests[1].body.as_ref().unwrap()).contains("cursor-1"));
        assert!(requests[0].headers.iter().any(|(name, value)| name == "Authorization" && value == "Bearer t0ken"));
    }

    #[test]
    fn an_issue_the_board_already_imported_is_updated_in_place() {
        let mut board = board_with_project("acme/7");
        let mut counts = Counts::default();
        let mut seen = HashSet::new();
        let first: Value =
            serde_json::from_str(&format!("[{}]", issue("PVTI_9", "acme/api", 9, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")))
                .unwrap();
        apply_issue(&mut board, &parse_item(&first[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        assert_eq!(counts.added, 1);

        let later: Value = serde_json::from_str(&format!(
            "[{}]",
            r#"{"id":"PVTI_9","isArchived":false,"content":{"__typename":"Issue","number":9,"title":"Renamed","body":"new body","state":"OPEN","url":"https://github.com/acme/api/issues/9","updatedAt":"2024-02-01T00:00:00Z","repository":{"nameWithOwner":"acme/api"}},"status":{"name":"In Progress"}}"#
        ))
        .unwrap();
        apply_issue(&mut board, &parse_item(&later[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        let task = board.task("1").unwrap();
        assert_eq!(task.title, "Renamed");
        assert_eq!(task.status, Status::Doing);
        assert_eq!(counts.updated, 1);
    }

    #[test]
    fn a_card_the_user_edited_is_never_overwritten_it_becomes_a_conflict() {
        let mut board = board_with_project("acme/7");
        let mut counts = Counts::default();
        let mut seen = HashSet::new();
        let node: Value =
            serde_json::from_str(&format!("[{}]", issue("PVTI_5", "acme/api", 5, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")))
                .unwrap();
        apply_issue(&mut board, &parse_item(&node[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());

        // The user rewrites the title locally.
        let mut fields = TaskFields { title: "Mine now".into(), ..TaskFields::default() };
        fields.details = "body 5".into();
        board.update(now(), "1", fields).unwrap();

        let remote: Value = serde_json::from_str(&format!(
            "[{}]",
            r#"{"id":"PVTI_5","isArchived":false,"content":{"__typename":"Issue","number":5,"title":"GitHub renamed it","body":"new","state":"OPEN","url":"https://github.com/acme/api/issues/5","updatedAt":"2024-03-01T00:00:00Z","repository":{"nameWithOwner":"acme/api"}},"status":{"name":"Done"}}"#
        ))
        .unwrap();
        apply_issue(&mut board, &parse_item(&remote[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        let task = board.task("1").unwrap();
        assert_eq!(task.title, "Mine now", "the local edit stands");
        assert_eq!(task.status, Status::Todo, "and so does the local column");
        let external = task.external.as_ref().unwrap();
        assert!(external.conflict);
        let snapshot = external.conflict_snapshot.as_ref().unwrap();
        assert_eq!(snapshot.title, "GitHub renamed it");
        assert_eq!(snapshot.status, Status::Done);
        assert_eq!(counts.conflicts, 1);

        // Taking GitHub's version settles it and the next pull is quiet.
        assert!(resolve_conflict(&mut board, now(), "1", true));
        let task = board.task("1").unwrap();
        assert_eq!(task.title, "GitHub renamed it");
        assert!(!task.external.as_ref().unwrap().conflict);
        assert_eq!(board.conflict_count(), 0);
    }

    #[test]
    fn a_card_kept_through_a_conflict_is_asked_again_not_overwritten() {
        let mut board = board_with_project("acme/7");
        let mut counts = Counts::default();
        let mut seen = HashSet::new();
        let node: Value =
            serde_json::from_str(&format!("[{}]", issue("PVTI_7", "acme/api", 7, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")))
                .unwrap();
        apply_issue(&mut board, &parse_item(&node[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());

        // The user rewrites it; GitHub rewrites it too, so they pick "keep mine".
        let mut fields = TaskFields { title: "Mine".into(), ..TaskFields::default() };
        fields.details = "body 7".into();
        board.update(now(), "1", fields).unwrap();
        let theirs = r#"{"id":"PVTI_7","isArchived":false,"content":{"__typename":"Issue","number":7,"title":"Theirs","body":"their body","state":"OPEN","url":"https://github.com/acme/api/issues/7","updatedAt":"2024-04-01T00:00:00Z","repository":{"nameWithOwner":"acme/api"}}}"#;
        let remote: Value = serde_json::from_str(&format!("[{theirs}]")).unwrap();
        apply_issue(&mut board, &parse_item(&remote[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        assert!(board.task("1").unwrap().external.as_ref().unwrap().conflict);
        assert!(resolve_conflict(&mut board, now(), "1", false));

        // GitHub changes the issue again after the user said "keep mine": the
        // user's text stands and the question comes back.
        let later: Value = serde_json::from_str(&format!(
            "[{}]",
            r#"{"id":"PVTI_7","isArchived":false,"content":{"__typename":"Issue","number":7,"title":"Theirs again","body":"their body","state":"OPEN","url":"https://github.com/acme/api/issues/7","updatedAt":"2025-01-01T00:00:00Z","repository":{"nameWithOwner":"acme/api"}}}"#
        ))
        .unwrap();
        let mut counts = Counts::default();
        apply_issue(&mut board, &parse_item(&later[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        let task = board.task("1").unwrap();
        assert_eq!(task.title, "Mine", "the text the user kept is still there");
        let external = task.external.as_ref().unwrap();
        assert!(external.conflict, "a new remote change is a new question");
        assert!(external.local_wins);
        assert_eq!(external.conflict_snapshot.as_ref().unwrap().title, "Theirs again");
        assert_eq!(counts.conflicts, 1);

        // Only metadata moved (a label, say): no new question about it.
        let mut counts = Counts::default();
        apply_issue(&mut board, &parse_item(&later[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        assert_eq!(counts.conflicts, 0);
    }

    #[test]
    fn keeping_the_local_version_also_settles_the_conflict() {
        let mut board = board_with_project("acme/7");
        let mut counts = Counts::default();
        let mut seen = HashSet::new();
        let node: Value =
            serde_json::from_str(&format!("[{}]", issue("PVTI_6", "acme/api", 6, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")))
                .unwrap();
        apply_issue(&mut board, &parse_item(&node[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        let mut fields = TaskFields { title: "Mine".into(), ..TaskFields::default() };
        fields.details = "body 6".into();
        board.update(now(), "1", fields).unwrap();
        let remote: Value = serde_json::from_str(&format!(
            "[{}]",
            r#"{"id":"PVTI_6","isArchived":false,"content":{"__typename":"Issue","number":6,"title":"Theirs","body":"their body","state":"OPEN","url":"https://github.com/acme/api/issues/6","updatedAt":"2024-04-01T00:00:00Z","repository":{"nameWithOwner":"acme/api"}}}"#
        ))
        .unwrap();
        apply_issue(&mut board, &parse_item(&remote[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        assert!(board.task("1").unwrap().external.as_ref().unwrap().conflict);

        assert!(resolve_conflict(&mut board, now(), "1", false));
        let task = board.task("1").unwrap();
        assert_eq!(task.title, "Mine");
        assert!(!task.external.as_ref().unwrap().conflict);
        // The fingerprint now matches, so the same remote change no longer
        // counts as a conflict.
        let mut counts = Counts::default();
        apply_issue(&mut board, &parse_item(&remote[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        assert_eq!(counts.conflicts, 0);
        assert_eq!(counts.updated, 0, "settled means settled");
    }

    #[test]
    fn a_card_the_user_deleted_is_not_pulled_back() {
        let mut board = board_with_project("acme/7");
        let mut counts = Counts::default();
        let mut seen = HashSet::new();
        let node: Value =
            serde_json::from_str(&format!("[{}]", issue("PVTI_8", "acme/api", 8, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")))
                .unwrap();
        apply_issue(&mut board, &parse_item(&node[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        let deleted_at = now() + 5_000;
        assert!(board.delete(deleted_at, "1"));

        apply_issue(&mut board, &parse_item(&node[0]).unwrap(), &mut seen, &mut counts, deleted_at, &RepoFilter::default());
        assert!(board.tasks.is_empty(), "the tombstone holds");

        // GitHub touched the issue after the delete: the user wants it back.
        let touched: Value = serde_json::from_str(&format!(
            "[{}]",
            r#"{"id":"PVTI_8","isArchived":false,"content":{"__typename":"Issue","number":8,"title":"Issue 8","body":"body 8","state":"OPEN","url":"https://github.com/acme/api/issues/8","updatedAt":"2026-01-01T00:00:00Z","repository":{"nameWithOwner":"acme/api"}}}"#
        ))
        .unwrap();
        let mut counts = Counts::default();
        apply_issue(&mut board, &parse_item(&touched[0]).unwrap(), &mut seen, &mut counts, deleted_at + 1, &RepoFilter::default());
        assert_eq!(counts.added, 1);
        assert!(board.tombstoned_at("acme/api", 8).is_none());
    }

    #[test]
    fn an_item_that_left_the_project_is_marked_not_deleted() {
        let mut board = board_with_project("acme/7");
        let mut counts = Counts::default();
        let mut seen = HashSet::new();
        let node: Value =
            serde_json::from_str(&format!("[{}]", issue("PVTI_4", "acme/api", 4, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z")))
                .unwrap();
        apply_issue(&mut board, &parse_item(&node[0]).unwrap(), &mut seen, &mut counts, now(), &RepoFilter::default());
        assert_eq!(counts.added, 1);

        // The next page does not contain it.
        let mut counts = Counts::default();
        detach_missing(&mut board, &HashSet::new(), &RepoFilter::default(), &mut counts);
        assert_eq!(counts.detached, 1);
        let external = board.task("1").unwrap().external.as_ref().unwrap();
        assert!(external.detached);
        assert_eq!(board.tasks.len(), 1, "the card stays");
    }

    #[test]
    fn archived_items_pull_requests_and_drafts_are_skipped() {
        let items = [
            r#"{"id":"PVTI_1","isArchived":true,"content":{"__typename":"Issue","number":1,"repository":{"nameWithOwner":"acme/api"}}}"#,
            r#"{"id":"PVTI_2","isArchived":false,"content":{"__typename":"PullRequest","number":2,"repository":{"nameWithOwner":"acme/api"}}}"#,
            r#"{"id":"PVTI_3","isArchived":false,"content":{"__typename":"DraftIssue","title":"draft"}}"#,
            r#"{"id":"PVTI_4","isArchived":false,"content":{"__typename":"Issue","number":4,"title":"Real","body":"","state":"OPEN","url":"https://github.com/acme/api/issues/4","updatedAt":"2024-01-01T12:00:00Z","repository":{"nameWithOwner":"acme/api"}}}"#,
        ]
        .join(",");
        let host = host_with(vec![page(&items, false, "")]);
        let mut board = board_with_project("acme/7");
        let counts = run_once(&host, &mut board).unwrap();
        assert_eq!(counts.added, 1, "only the issue became a card");
        assert_eq!(board.tasks[0].title, "Real");
    }

    #[test]
    fn a_repository_filter_keeps_the_cards_the_other_repos_do_not_reach() {
        let items = [
            issue("PVTI_1", "acme/api", 1, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z"),
            issue("PVTI_2", "acme/web", 2, Some("Todo"), "OPEN", "2024-01-01T12:00:00Z"),
        ]
        .join(",");
        let host = host_with(vec![page(&items, false, "")]);
        let mut board = board_with_project("acme/7");
        board.sync.config.repo_filter = "acme/api".into();
        let counts = run_once(&host, &mut board).unwrap();
        assert_eq!(counts.added, 1);
        assert_eq!(board.tasks[0].external.as_ref().unwrap().repo, "acme/api");
    }

    #[test]
    fn a_refused_token_stops_the_pull_with_a_readable_reason() {
        let host = MockHost::install().with_capabilities(&["storage", "secrets", "net:api.github.com"]);
        host.set_secret(TOKEN_SECRET, "bad");
        host.on_fetch(|_| Ok(HttpResponse { status: 401, headers: Vec::new(), body: Vec::new() }));
        let mut board = board_with_project("acme/7");
        let error = run_once(&host, &mut board).unwrap_err();
        assert_eq!(error, Failure::Auth);
        assert_eq!(error.message("en"), i18n::t_at("en", "msg.error.syncAuth"));
        assert!(board.tasks.is_empty(), "nothing is written on a refused request");
    }

    #[test]
    fn an_exhausted_rate_limit_is_not_mistaken_for_a_bad_token() {
        let host = MockHost::install().with_capabilities(&["storage", "secrets", "net:api.github.com"]);
        host.set_secret(TOKEN_SECRET, "t0ken");
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 403,
                headers: vec![("x-ratelimit-remaining".into(), "0".into())],
                body: Vec::new(),
            })
        });
        let mut board = board_with_project("acme/7");
        assert_eq!(run_once(&host, &mut board).unwrap_err(), Failure::RateLimit);
    }

    #[test]
    fn without_a_token_the_pull_asks_for_one_instead_of_requesting() {
        let host = MockHost::install().with_capabilities(&["storage", "net:api.github.com"]);
        let mut board = board_with_project("acme/7");
        assert_eq!(run_once(&host, &mut board).unwrap_err(), Failure::NotConnected);
        assert!(host.requests().is_empty());
    }

    #[test]
    fn a_missing_project_is_a_setup_prompt_not_a_network_error() {
        let host = host_with(vec![page("", false, "")]);
        let mut board = Board::new();
        assert_eq!(run_once(&host, &mut board).unwrap_err(), Failure::NotConnected);
    }

    #[test]
    fn a_project_is_resolved_once_and_its_title_kept() {
        let resolve = r#"{"data":{"organization":{"projectV2":{"id":"PVT_1","title":"Acme Roadmap"}},"user":null}}"#;
        let items = page("", false, "");
        let host = host_with(vec![resolve.to_owned(), items]);
        let mut board = Board::new();
        board.sync.config.project = "acme/7".into();
        let counts = run_once(&host, &mut board).unwrap();
        assert_eq!(counts.pages, 1);
        assert_eq!(board.sync.config.project_id.as_deref(), Some("PVT_1"));
        assert_eq!(board.sync.config.project_title.as_deref(), Some("Acme Roadmap"));
    }

    #[test]
    fn a_project_that_is_not_there_is_not_found() {
        let resolve = r#"{"data":{"organization":null,"user":null}}"#;
        let host = host_with(vec![resolve.to_owned()]);
        let mut board = Board::new();
        board.sync.config.project = "acme/7".into();
        assert_eq!(run_once(&host, &mut board).unwrap_err(), Failure::NotFound);
    }

    #[test]
    fn a_project_over_the_item_cap_is_refused_before_any_card_is_written() {
        let host = host_with(vec![r#"{"data":{"node":{"items":{"totalCount":1200,"pageInfo":{"hasNextPage":false,"endCursor":""},"nodes":[]}}}}"#.to_owned()]);
        let mut board = board_with_project("acme/7");
        assert_eq!(run_once(&host, &mut board).unwrap_err(), Failure::TooLarge);
        assert!(board.tasks.is_empty());
    }
}


