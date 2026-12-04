//! Pulling GitHub Projects v2 items into the board.
//!
//! The button, the `sync-now` command and the board page all end up here. One
//! run scans the project page by page (at most [`MAX_PAGES`]) and merges every
//! Issue into the board; the merge is idempotent, so a crash mid-way, a second
//! click or a closed window can never duplicate or lose a card.
//!
//! The token never enters the plugin: the user stores it under
//! `[[contributes.secrets]]` in Settings › Plugins › Task Board, requests carry
//! `{{secret:github_token}}` and the IDE fills it in.

use std::collections::HashSet;

use openidea_plugin::host;
use openidea_plugin::host::Project;
use openidea_plugin::Error;
use serde_json::{json, Value};

use crate::i18n;
use crate::model::{Board, External, RemoteSnapshot, Status, TaskFields, details_of, hash_fields, title_of};
use crate::store;

/// The secret holding the token, declared under `[[contributes.secrets]]`; the
/// IDE substitutes it into the request header.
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

/// One repository's issues, open and closed, when no Projects v2 project is
/// configured. GraphQL's issue connection excludes pull requests, unlike the
/// REST `/issues` endpoint.
const REPO_ISSUES_QUERY: &str = r#"query RepositoryIssues($owner: String!, $name: String!, $first: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    issues(first: $first, after: $after, states: [OPEN, CLOSED], orderBy: {field: UPDATED_AT, direction: DESC}) {
      totalCount
      pageInfo { hasNextPage endCursor }
      nodes {
        id
        number
        title
        body
        state
        url
        updatedAt
        labels(first: 20) { nodes { name } }
      }
    }
  }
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

/// Whether the user stored a token in Settings. `false` means the button
/// offers to connect and says where the token goes.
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

/// One repository the sync-source menu can pull. `label` is the local project
/// folder's name, so two checkouts of the same repository stay tellable apart.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSource {
    pub repo: String,
    pub label: String,
    /// The checkout the board lives in: the default source, offered first.
    pub current: bool,
    /// A folder on disk (the current project or one attached to it), as opposed
    /// to a repository that only the settings name. Only a checkout is a project
    /// the board can follow; a setting entry is a repository, not a project.
    pub checkout: bool,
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

    /// The exact repositories an issue pull takes.
    pub fn from_repos(repos: &[String]) -> Self {
        Self { repos: repos.iter().map(|repo| repo.to_ascii_lowercase()).collect() }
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
    let configured = board.sync.config.project.trim().to_owned();
    let chosen = board.sync.config.repo.trim().to_owned();
    let chosen = (!chosen.is_empty()).then_some(chosen.as_str());
    if configured.is_empty() {
        // No project: the board follows the issues of the open repository (or
        // the repositories the user listed), which is what the GitHub Issues
        // page shows. A repository picked in the menu wins over the settings.
        run_repository_issues(board, now, default_repo, store_project, progress, chosen)
    } else if parse_project(&configured).is_some() {
        run_project(board, now, default_repo, store_project, progress, &configured)
    } else if let Some(repo) = parse_repo_input(&configured) {
        // A repository URL in the project field (a very easy thing to paste):
        // pull that repository's issues instead of refusing the whole run.
        run_repository_issues(board, now, default_repo, store_project, progress, chosen.or(Some(&repo)))
    } else {
        Err(Failure::Config)
    }
}

/// Pulls one Projects v2 board: resolve its node id once, then merge every page
/// of items.
fn run_project(
    board: &mut Board,
    now: i64,
    default_repo: &str,
    store_project: Option<&Project>,
    progress: &mut dyn FnMut(u32),
    configured: &str,
) -> Result<Counts, Failure> {
    let (owner, number) = parse_project(configured).ok_or(Failure::Config)?;
    let project_id = match board.sync.config.project_id.clone() {
        Some(id) => id,
        None => {
            let (id, title) = resolve_project(&owner, number)?;
            board.sync.config.project_id = Some(id.clone());
            board.sync.config.project_title = Some(title);
            id
        }
    };

    // A board can hold items from several repositories. The repository picked in
    // the menu narrows it to that project; otherwise the `sync.repos` list is
    // the filter, and with neither the open project's remote is (when it belongs
    // to the same owner), so a board shared by an organisation follows the
    // project it is open in instead of flooding the columns.
    let chosen = board.sync.config.repo.trim();
    let filter = if chosen.is_empty() {
        RepoFilter::new(&board.sync.config.repo_filter, default_repo, &owner)
    } else {
        RepoFilter::from_repos(&[chosen.to_owned()])
    };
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

    detach_missing(board, &seen, &filter, None, &mut counts);
    board.sync.last_success_at = Some(now);
    board.sync.last_error = None;
    let _ = store::save(store_project, board);
    Ok(counts)
}

/// Pulls the issues of one or more repositories: open and closed, so a card can
/// move to Done and a closed issue is not mistaken for one that left the source.
fn run_repository_issues(
    board: &mut Board,
    now: i64,
    default_repo: &str,
    store_project: Option<&Project>,
    progress: &mut dyn FnMut(u32),
    explicit: Option<&str>,
) -> Result<Counts, Failure> {
    let repos = repository_list(&board.sync.config.repo_filter, default_repo, explicit)?;
    let filter = RepoFilter::from_repos(&repos);
    board.sync.config.project_id = None;
    board.sync.config.project_title = Some(repos.join(", "));
    let mut counts = Counts::default();
    let mut seen: HashSet<(String, u64)> = HashSet::new();
    // Repositories fully read this run; a truncated one must not have its cards
    // marked detached just because a later page was not fetched.
    let mut complete: HashSet<String> = HashSet::new();

    for repo in &repos {
        let (owner, name) = repo.split_once('/').ok_or(Failure::Config)?;
        let mut after: Option<String> = None;
        let mut repo_pages = 0u32;
        loop {
            let data = graphql(
                REPO_ISSUES_QUERY,
                json!({"owner": owner, "name": name, "first": PAGE_SIZE, "after": after}),
            )?;
            let issues = data.pointer("/repository/issues").ok_or(Failure::NotFound)?;
            if repo_pages == 0 {
                let total = issues.get("totalCount").and_then(Value::as_u64).unwrap_or(0);
                if total > MAX_ITEMS {
                    return Err(Failure::TooLarge);
                }
            }
            for node in issues.get("nodes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                if let Some(issue) = parse_repository_issue(node, repo) {
                    apply_issue(board, &issue, &mut seen, &mut counts, now, &filter);
                }
            }
            repo_pages += 1;
            counts.pages += 1;
            progress(counts.pages);
            let _ = store::save(store_project, board);

            let has_next = issues.pointer("/pageInfo/hasNextPage").and_then(Value::as_bool).unwrap_or(false);
            if !has_next {
                complete.insert(repo.to_ascii_lowercase());
                break;
            }
            if repo_pages >= MAX_PAGES {
                counts.truncated = true;
                break;
            }
            after = issues.pointer("/pageInfo/endCursor").and_then(Value::as_str).map(str::to_owned);
            if after.is_none() {
                break;
            }
        }
    }

    detach_missing(board, &seen, &filter, Some(&complete), &mut counts);
    board.sync.last_success_at = Some(now);
    board.sync.last_error = None;
    let _ = store::save(store_project, board);
    Ok(counts)
}

/// The repositories whose issues a pull takes: the one picked in the sync menu,
/// then the project the board lives in, and only then the `sync.repos` list —
/// which is what a folder that is not a GitHub checkout (or a window without a
/// project) falls back to. An explicit `owner/repo` is a filter of its own: it
/// does not silently pull the other entries of `sync.repos` as well.
fn repository_list(configured: &str, fallback: &str, explicit: Option<&str>) -> Result<Vec<String>, Failure> {
    let entries: Vec<String> = match explicit.filter(|entry| !entry.trim().is_empty()) {
        Some(entry) => vec![entry.to_owned()],
        None => {
            let fallback = fallback.trim();
            if fallback.is_empty() {
                configured
                    .split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .map(str::to_owned)
                    .collect()
            } else {
                // The open project is the source; a list in the settings must not
                // quietly turn one project's board into another project's issues.
                vec![fallback.to_owned()]
            }
        }
    };
    if entries.is_empty() {
        return Err(Failure::NotConnected);
    }
    let mut unique: Vec<String> = Vec::new();
    for entry in entries {
        let repo = parse_repo_input(&entry).unwrap_or(entry);
        let (owner, name) = repo.split_once('/').ok_or(Failure::Config)?;
        if !valid_repo_part(owner) || !valid_repo_part(name) {
            return Err(Failure::Config);
        }
        let repo = format!("{owner}/{name}");
        if !unique.iter().any(|existing| existing.eq_ignore_ascii_case(&repo)) {
            unique.push(repo);
        }
    }
    Ok(unique)
}

fn valid_repo_part(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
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

/// Cards whose issue is no longer in the source stay, but stop syncing.
/// `complete` limits this to repositories fully read in this run; a truncated
/// repository keeps its unseen cards alive instead of detaching them by mistake.
fn detach_missing(
    board: &mut Board,
    seen: &HashSet<(String, u64)>,
    filter: &RepoFilter,
    complete: Option<&HashSet<String>>,
    counts: &mut Counts,
) {
    for task in &mut board.tasks {
        let Some(external) = task.external.as_mut() else { continue };
        if !filter.accepts(&external.repo) || external.detached {
            continue;
        }
        if let Some(complete) = complete
            && !complete.contains(&external.repo.to_ascii_lowercase())
        {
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

/// `owner/repo` out of a github.com remote, in either the URL or the scp form.
/// Other hosts are ignored: the plugin only talks to api.github.com, and a
/// GitLab/GHE origin must not become the issue source or the repository filter.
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

/// The repositories a sync run can take: the board's own project first, then the
/// folders attached to it, and finally what the settings name (so the menu can
/// still switch to a repository after a board has one on record). Projects open
/// in other windows are never offered: the board belongs to this project, and a
/// pull must not follow another one.
pub fn sources(board: &Board, current: Option<&Project>) -> Vec<SyncSource> {
    let mut out: Vec<SyncSource> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let open = host::projects().unwrap_or_default();
    match current {
        Some(project) => {
            for member in workspace_members(project) {
                if let Some(repo) = repo_of(project, &member.root, &open) {
                    push_source(&mut out, &mut seen, repo, member.label, member.current, true);
                }
            }
        }
        // A window without a project has no board of its own to follow, so every
        // open project is an equal candidate.
        None => {
            for project in &open {
                if let Some((repo, label)) = project_source(project) {
                    push_source(&mut out, &mut seen, repo, label, false, true);
                }
            }
        }
    }
    // Repositories named in the settings are offered too, but they are not a
    // checkout: they name an issue source, not a project this board lives in.
    for entry in board.sync.config.repo_filter.split(',') {
        if let Some(repo) = parse_repo_input(entry) {
            push_source(&mut out, &mut seen, repo.clone(), repo, false, false);
        }
    }
    if parse_project(board.sync.config.project.trim()).is_none()
        && let Some(repo) = parse_repo_input(&board.sync.config.project)
    {
        push_source(&mut out, &mut seen, repo.clone(), repo, false, false);
    }
    let chosen = board.sync.config.repo.trim();
    if !chosen.is_empty() && !out.iter().any(|source| source.repo.eq_ignore_ascii_case(chosen)) {
        // A repository typed into the menu for a checkout the IDE does not
        // expose stays visible, so the menu can show what is being followed.
        push_source(&mut out, &mut seen, chosen.to_owned(), chosen.to_owned(), false, false);
    }
    out
}

/// A folder the board can follow: its absolute path, the folder name the menu
/// shows, and whether it is the project the board lives in.
struct Member {
    root: String,
    label: String,
    current: bool,
}

/// The project's own checkout first, then each folder attached to it. Attaching
/// folders writes `.openidea/workspace.json` in the primary project with the
/// primary folder first, so that manifest is the membership list; the IDE's own
/// project API only exposes one remote set per window.
fn workspace_members(project: &Project) -> Vec<Member> {
    let primary = project.root().unwrap_or_default();
    let mut out: Vec<Member> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let push = |root: &str, out: &mut Vec<Member>, seen: &mut HashSet<String>| {
        if root.trim().is_empty() || !seen.insert(normalized_root(root)) {
            return;
        }
        out.push(Member {
            root: root.to_owned(),
            label: folder_name(root),
            current: same_root(root, &primary),
        });
    };
    if !primary.is_empty() {
        push(&primary, &mut out, &mut seen);
    }
    for root in attached_roots(project) {
        push(&root, &mut out, &mut seen);
    }
    out
}

/// The folders attached to `project`, as `.openidea/workspace.json` lists them.
/// An unreadable or absent manifest is a project without attachments.
fn attached_roots(project: &Project) -> Vec<String> {
    let Ok(text) = project.read_file(".openidea/workspace.json") else { return Vec::new() };
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
    let Some(members) = value.get("projects").and_then(Value::as_array) else { return Vec::new() };
    members.iter().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// The GitHub repository of the checkout at `root`: through the IDE's own git
/// discovery when it hands out a project handle for that folder, else by reading
/// its `.git/config` — which also covers an attached folder the host does not
/// expose as a project, and a plugin without `vcs.read`.
fn repo_of(project: &Project, root: &str, open: &[Project]) -> Option<String> {
    if let Some(handle) = open.iter().find(|candidate| same_root(&folder_root(candidate), root))
        && let Ok(remotes) = handle.vcs_remotes()
    {
        let repo = repo_from_remotes(&remotes);
        if !repo.is_empty() {
            return Some(repo);
        }
    }
    repo_at(project, root)
}

fn folder_root(project: &Project) -> String {
    project.root().unwrap_or_default()
}

/// The same folder told by two handles: `/`-separated, without a trailing
/// separator, and case-insensitive on Windows.
fn same_root(left: &str, right: &str) -> bool {
    !left.is_empty() && !right.is_empty() && normalized_root(left) == normalized_root(right)
}

fn normalized_root(root: &str) -> String {
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    if cfg!(windows) { root.to_ascii_lowercase() } else { root.to_owned() }
}

/// `(owner/repo, folder name)` for a project's own checkout.
fn project_source(project: &Project) -> Option<(String, String)> {
    let root = project.root().ok()?;
    let repo = repo_from_remotes(&project.vcs_remotes().ok()?);
    (!repo.is_empty()).then(|| (repo, folder_name(&root)))
}

fn push_source(
    out: &mut Vec<SyncSource>,
    seen: &mut HashSet<String>,
    repo: String,
    label: String,
    current: bool,
    checkout: bool,
) {
    if repo.is_empty() || !seen.insert(repo.to_ascii_lowercase()) {
        return;
    }
    out.push(SyncSource { repo, label, current, checkout });
}

/// The GitHub repository of the checkout at `root`, read from `.git/config`.
/// A linked worktree stores `.git` as a file pointing at the real git directory,
/// so that file is followed once.
fn repo_at(project: &Project, root: &str) -> Option<String> {
    let base = root.replace('\\', "/").trim_end_matches('/').to_owned();
    if let Ok(text) = project.read_file(&format!("{base}/.git/config")) {
        return repo_from_git_config(&text);
    }
    let pointer = project.read_file(&format!("{base}/.git")).ok()?;
    let dir = pointer.lines().find_map(|line| line.trim().strip_prefix("gitdir:"))?.trim();
    if dir.is_empty() {
        return None;
    }
    let dir = if dir.starts_with('/') || dir.get(1..2).is_some_and(|rest| rest.starts_with(':')) {
        dir.replace('\\', "/")
    } else {
        format!("{base}/{}", dir.replace('\\', "/"))
    };
    repo_from_git_config(&project.read_file(&format!("{}/config", dir.trim_end_matches('/'))).ok()?)
}

/// The `[remote "..."]` URLs of a `.git/config`, `origin` first.
fn repo_from_git_config(text: &str) -> Option<String> {
    let mut remotes: Vec<(String, String)> = Vec::new();
    let mut remote = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let header = line.trim_start_matches('[').trim_end_matches(']');
            remote = header
                .strip_prefix("remote ")
                .map(|name| name.trim().trim_matches('"').to_owned())
                .unwrap_or_default();
            continue;
        }
        if remote.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            remotes.push((remote.clone(), value.trim().to_owned()));
        }
    }
    let repo = repo_from_remotes(&remotes);
    (!repo.is_empty()).then_some(repo)
}

/// The last segment of a `/`-separated project root, for the menu's label.
fn folder_name(root: &str) -> String {
    root.replace('\\', "/")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(root)
        .to_owned()
}

fn parse_remote(url: &str) -> Option<String> {
    let text = url.trim().trim_end_matches('/');
    let (host, path) = remote_host_path(text)?;
    if !is_github_host(&host) {
        return None;
    }
    repo_from_path(&path)
}

/// `owner/repo` out of an `owner/repo` entry, a repository URL
/// (`https://github.com/acme/api`, `.git` optional) or an issue URL
/// (`.../issues/12`). Returns `None` for a Projects v2 URL, another host, or
/// anything that does not name a repository.
pub fn parse_repo_input(input: &str) -> Option<String> {
    let text = input.trim().trim_end_matches('/');
    if text.is_empty() {
        return None;
    }
    if let Some((host, path)) = remote_host_path(text) {
        if !is_github_host(&host) {
            return None;
        }
        return repo_from_path(&path);
    }
    // The short form has no host: exactly one slash, both parts repo-shaped.
    let (owner, name) = text.split_once('/')?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    if name.contains('/') || !valid_repo_part(owner) || !valid_repo_part(name) {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

fn is_github_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com")
}

/// Splits a URL (`https://host/path`, `ssh://git@host/path`) or an scp-like
/// remote (`git@host:path`) into `(host, path)`. A bare `owner/repo` has no
/// host and returns `None`.
fn remote_host_path(text: &str) -> Option<(String, String)> {
    if let Some((_, rest)) = text.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
        return Some((host.to_owned(), path.to_owned()));
    }
    let (authority, path) = text.split_once(':')?;
    if authority.contains('/') {
        return None;
    }
    let host = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
    Some((host.to_owned(), path.to_owned()))
}

/// The first two path segments of a GitHub repository, unless the path is one
/// of GitHub's non-repository pages (`/orgs/acme/projects/12`, `/settings/...`).
fn repo_from_path(path: &str) -> Option<String> {
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if segments.len() < 2 || segments.iter().any(|part| *part == "projects") {
        return None;
    }
    let (owner, name) = (segments[0], segments[1]);
    if matches!(
        owner,
        "orgs" | "users" | "settings" | "sponsors" | "marketplace" | "topics" | "login" | "features"
    ) {
        return None;
    }
    if !valid_repo_part(owner) || !valid_repo_part(name) {
        return None;
    }
    Some(format!("{owner}/{name}"))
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

/// One issue node from the repository's issue connection. Its state decides
/// Todo/Done; an open issue carrying a "doing" label lands in Doing. Closed
/// issues ignore labels so they cannot be pulled back out of Done.
fn parse_repository_issue(node: &Value, repo: &str) -> Option<RemoteIssue> {
    let state = node.get("state").and_then(Value::as_str).unwrap_or("OPEN");
    let status = if state.eq_ignore_ascii_case("closed") {
        None
    } else {
        node.pointer("/labels/nodes")
            .and_then(Value::as_array)
            .and_then(|labels| {
                labels
                    .iter()
                    .filter_map(|label| label.get("name").and_then(Value::as_str))
                    .find(|name| classify(name) == Some(Status::Doing))
                    .map(str::to_owned)
            })
    };
    Some(RemoteIssue {
        item_id: node.get("id").and_then(Value::as_str)?.to_owned(),
        repo: repo.to_owned(),
        number: node.get("number").and_then(Value::as_u64)?,
        title: node.get("title").and_then(Value::as_str).unwrap_or("").to_owned(),
        body: node.get("body").and_then(Value::as_str).unwrap_or("").to_owned(),
        state: state.to_owned(),
        url: node.get("url").and_then(Value::as_str).unwrap_or("").to_owned(),
        updated_at: node.get("updatedAt").and_then(Value::as_str).and_then(parse_time).unwrap_or(0),
        status,
    })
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
        let lower = message.to_ascii_lowercase();
        return Err(if lower.contains("could not resolve") {
            Failure::NotFound
        } else if lower.contains("scope") || lower.contains("forbidden") || lower.contains("not been granted") {
            // A token without `read:project` answers 200 with a GraphQL scope
            // error; pointing at the token is more useful than "unreachable".
            Failure::Auth
        } else {
            Failure::Network(message)
        });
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

    /// A page of repository issues as GitHub answers the issue connection.
    fn repo_issues_page(issues: &str, total: usize, has_next: bool, cursor: &str) -> String {
        format!(
            r#"{{"data":{{"repository":{{"issues":{{"totalCount":{total},
              "pageInfo":{{"hasNextPage":{has_next},"endCursor":{}}},
              "nodes":[{issues}]}}}}}}}}"#,
            serde_json::json!(cursor)
        )
    }

    /// One issue node of the repository connection, optionally with labels.
    fn repo_issue(number: u64, state: &str, labels: &[&str]) -> String {
        let labels = if labels.is_empty() {
            String::new()
        } else {
            let names: Vec<String> = labels.iter().map(|label| format!(r#"{{"name":{}}}"#, serde_json::json!(label))).collect();
            format!(r#","labels":{{"nodes":[{}]}}"#, names.join(","))
        };
        format!(
            r#"{{"id":"I_{number}","number":{number},"title":"Issue {number}","body":"body {number}",
               "state":"{state}","url":"https://github.com/acme/api/issues/{number}",
               "updatedAt":"2024-01-01T12:00:00Z"{labels}}}"#
        )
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
        // A GitHub remote in the ssh:// form is the same repository.
        let ssh = vec![("origin".to_owned(), "ssh://git@github.com/acme/api.git".to_owned())];
        assert_eq!(repo_from_remotes(&ssh), "acme/api");
        // No origin and no GitHub remote: the first usable remote still names
        // the repository only when it is on github.com.
        let mirror = vec![("upstream".to_owned(), "https://gitlab.com/x/y.git".to_owned())];
        assert_eq!(repo_from_remotes(&mirror), "", "a GitLab host is not the GitHub repository");
        let ghe = vec![("origin".to_owned(), "git@ghe.example.com:acme/api.git".to_owned())];
        assert_eq!(repo_from_remotes(&ghe), "", "only github.com is reachable with net:api.github.com");
    }

    #[test]
    fn a_repository_url_is_accepted_where_a_repository_is_expected() {
        assert_eq!(parse_repo_input("https://github.com/acme/api"), Some("acme/api".into()));
        assert_eq!(parse_repo_input("https://github.com/acme/api/"), Some("acme/api".into()));
        assert_eq!(parse_repo_input("https://github.com/acme/api.git"), Some("acme/api".into()));
        assert_eq!(parse_repo_input("https://github.com/acme/api/issues/12"), Some("acme/api".into()));
        assert_eq!(parse_repo_input("git@github.com:acme/api.git"), Some("acme/api".into()));
        assert_eq!(parse_repo_input("ssh://git@github.com/acme/api.git"), Some("acme/api".into()));
        assert_eq!(parse_repo_input("acme/api"), Some("acme/api".into()));
        // A project URL is not a repository, and neither is another host.
        assert_eq!(parse_repo_input("https://github.com/orgs/acme/projects/12"), None);
        assert_eq!(parse_repo_input("https://github.com/users/me/projects/3"), None);
        assert_eq!(parse_repo_input("https://gitlab.com/acme/api"), None);
        assert_eq!(parse_repo_input("acme"), None);
        assert_eq!(parse_repo_input("https://github.com/acme"), None);
        assert_eq!(parse_repo_input(""), None);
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
        detach_missing(&mut board, &HashSet::new(), &RepoFilter::default(), None, &mut counts);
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
    fn without_a_token_the_pull_makes_no_request() {
        let host = MockHost::install().with_capabilities(&["storage", "net:api.github.com"]);
        let mut board = board_with_project("acme/7");
        assert_eq!(run_once(&host, &mut board).unwrap_err(), Failure::NotConnected);
        assert!(host.requests().is_empty());
    }

    #[test]
    fn a_missing_repository_is_a_setup_prompt_not_a_network_error() {
        let host = host_with(Vec::new());
        let mut board = Board::new();
        assert_eq!(run(&mut board, now(), "", None, &mut |_| {}).unwrap_err(), Failure::NotConnected);
        assert!(host.requests().is_empty(), "an empty repository hint cannot be looked up");
    }

    #[test]
    fn repository_issues_map_state_and_labels_to_columns() {
        let issues = [
            repo_issue(1, "OPEN", &[]),
            repo_issue(2, "OPEN", &["in progress"]),
            repo_issue(3, "CLOSED", &["in progress"]),
        ]
        .join(",");
        let host = host_with(vec![repo_issues_page(&issues, 3, false, "")]);
        let mut board = Board::new();
        let counts = run(&mut board, now(), "acme/api", None, &mut |_| {}).unwrap();
        assert_eq!(counts.pages, 1);
        assert_eq!(board.tasks.len(), 3);
        assert_eq!(board.tasks[0].status, Status::Todo, "an open issue without a doing label");
        assert_eq!(board.tasks[1].status, Status::Doing, "an open issue labelled in progress");
        assert_eq!(board.tasks[2].status, Status::Done, "a closed issue ignores its old label");
        assert_eq!(board.sync.config.project_title.as_deref(), Some("acme/api"));
        assert!(board.sync.config.project_id.is_none(), "a repository source has no project id");
        assert_eq!(host.requests().len(), 1);
        let requests = host.requests();
        let body = String::from_utf8_lossy(requests[0].body.as_ref().unwrap()).to_owned();
        assert!(body.contains("issues"), "the repository issue connection is queried: {body}");
    }

    #[test]
    fn repository_issues_use_the_repository_list() {
        let api = repo_issues_page(&repo_issue(1, "OPEN", &[]), 1, false, "");
        let web = repo_issues_page(&repo_issue(2, "CLOSED", &[]), 1, false, "");
        let _host = host_with(vec![api, web]);
        let mut board = Board::new();
        // Either form is a repository entry: a URL or `owner/repo`.
        board.sync.config.repo_filter = "https://github.com/acme/api, acme/web".into();
        let counts = run(&mut board, now(), "", None, &mut |_| {}).unwrap();
        assert_eq!(counts.pages, 2);
        assert_eq!(board.tasks.len(), 2);
        assert_eq!(board.tasks[0].external.as_ref().unwrap().repo, "acme/api");
        assert_eq!(board.tasks[1].external.as_ref().unwrap().repo, "acme/web");
        assert_eq!(board.tasks[1].status, Status::Done);
        assert_eq!(board.sync.config.project_title.as_deref(), Some("acme/api, acme/web"));
    }

    #[test]
    fn a_repository_url_in_the_project_field_pulls_that_repository() {
        let host = host_with(vec![repo_issues_page(&repo_issue(3, "OPEN", &["in progress"]), 1, false, "")]);
        let mut board = Board::new();
        // The mistake the setting must forgive: a repository URL pasted where
        // a Projects v2 URL or `owner/number` was expected.
        board.sync.config.project = "https://github.com/acme/api".into();
        let counts = run(&mut board, now(), "", None, &mut |_| {}).unwrap();
        assert_eq!(counts.added, 1);
        assert_eq!(board.tasks[0].status, Status::Doing);
        assert_eq!(board.sync.config.project_title.as_deref(), Some("acme/api"));
        let requests = host.requests();
        let body = String::from_utf8_lossy(requests[0].body.as_ref().unwrap()).to_owned();
        assert!(body.contains(r#""owner":"acme""#) && body.contains(r#""name":"api""#), "{body}");
    }

    #[test]
    fn a_closed_issue_moves_to_done_and_is_not_detached() {
        let open = repo_issues_page(&repo_issue(7, "OPEN", &[]), 1, false, "");
        let closed = repo_issues_page(&repo_issue(7, "CLOSED", &[]), 1, false, "");
        let _host = host_with(vec![open, closed]);
        let mut board = Board::new();
        run(&mut board, now(), "acme/api", None, &mut |_| {}).unwrap();
        assert_eq!(board.tasks[0].status, Status::Todo);
        run(&mut board, now(), "acme/api", None, &mut |_| {}).unwrap();
        assert_eq!(board.tasks.len(), 1, "the same issue updates the same card");
        assert_eq!(board.tasks[0].status, Status::Done);
        assert!(!board.tasks[0].external.as_ref().unwrap().detached, "closed issues are part of the pull");
    }

    #[test]
    fn repository_issues_over_the_item_cap_are_refused() {
        let _host = host_with(vec![repo_issues_page("", 1200, false, "")]);
        let mut board = Board::new();
        assert_eq!(run(&mut board, now(), "acme/api", None, &mut |_| {}).unwrap_err(), Failure::TooLarge);
        assert!(board.tasks.is_empty());
    }

    #[test]
    fn a_token_without_the_project_scope_is_a_bad_token_not_an_unreachable_host() {
        let scope = r#"{"errors":[{"message":"Your token has not been granted the required scopes to execute this query. The 'projectsV2' field requires one of the following scopes: ['read:project']"}]}"#;
        let _host = host_with(vec![scope.to_owned()]);
        let mut board = Board::new();
        board.sync.config.project = "acme/7".into();
        assert_eq!(run(&mut board, now(), "", None, &mut |_| {}).unwrap_err(), Failure::Auth);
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

    #[test]
    fn a_picked_repository_replaces_the_settings_list_instead_of_joining_it() {
        let repos = repository_list("acme/api, acme/web", "acme/fallback", Some("acme/attached")).unwrap();
        assert_eq!(repos, ["acme/attached"]);
        // The open project is the source: a list in the settings cannot pull
        // another project's issues into this board.
        let repos = repository_list("acme/api, acme/web", "acme/fallback", None).unwrap();
        assert_eq!(repos, ["acme/fallback"]);
        // The settings list is what a folder without a GitHub checkout uses.
        let repos = repository_list("acme/api, acme/web", "", None).unwrap();
        assert_eq!(repos, ["acme/api", "acme/web"]);
        // Neither: the setup hint, not a request.
        assert_eq!(repository_list("", "", None).unwrap_err(), Failure::NotConnected);
    }

    #[test]
    fn an_attached_projects_git_config_names_its_github_repository() {
        let config = r#"
[core]
    repositoryformatversion = 0
[remote "upstream"]
    url = https://github.com/acme/web.git
[remote "origin"]
    url = git@github.com:acme/api.git
"#;
        assert_eq!(repo_from_git_config(config).as_deref(), Some("acme/api"));
        let elsewhere = "[remote \"origin\"]\n\turl = https://example.com/acme/api.git\n";
        assert_eq!(repo_from_git_config(elsewhere), None);
    }

    #[test]
    fn the_menu_offers_the_projects_checkout_and_its_attached_folders() {
        let host = MockHost::install().with_capabilities(&["storage", "project.read", "vcs.read"]);
        // No remotes through the IDE: each folder names itself in `.git/config`,
        // which is also how an attached folder is read in the real host.
        host.set_vcs_remotes(&[]);
        host.add_file(".git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/api.git\n");
        host.add_file(
            ".openidea/workspace.json",
            r#"{"version":1,"name":"Acme","projects":["/project","/project/apps/web","/project/apps/docs"]}"#,
        );
        host.add_file("apps/web/.git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/web.git\n");
        // A non-GitHub checkout cannot be pulled, and a nested repository that was
        // never attached is not part of this project.
        host.add_file("apps/docs/.git/config", "[remote \"origin\"]\n\turl = https://gitlab.com/acme/docs.git\n");
        host.add_file("vendor/thing/.git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/thing.git\n");
        host.add_project("/elsewhere");

        let project = host.invocation().project().expect("mock project");
        let sources = sources(&Board::new(), Some(&project));
        assert_eq!(
            sources,
            [
                SyncSource { repo: "acme/api".into(), label: "project".into(), current: true, checkout: true },
                SyncSource { repo: "acme/web".into(), label: "web".into(), current: false, checkout: true },
            ],
            "the project first, then its attached folders, and nothing else"
        );
    }

    #[test]
    fn a_project_without_attachments_offers_only_itself() {
        let host = MockHost::install().with_capabilities(&["storage", "project.read", "vcs.read"]);
        host.set_vcs_remotes(&[]);
        host.add_file(".git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/api.git\n");
        let project = host.invocation().project().expect("mock project");
        let sources = sources(&Board::new(), Some(&project));
        assert_eq!(sources.len(), 1);
        assert!(sources[0].current && sources[0].checkout);
        assert_eq!(sources[0].repo, "acme/api");
    }

    #[test]
    fn the_settings_repositories_are_offered_but_are_not_a_checkout() {
        let host = MockHost::install().with_capabilities(&["storage", "project.read", "vcs.read"]);
        host.set_vcs_remotes(&[]);
        host.add_file(".git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/api.git\n");
        let project = host.invocation().project().expect("mock project");
        let mut board = Board::new();
        board.sync.config.repo_filter = "https://github.com/acme/extra".into();
        let sources = sources(&board, Some(&project));
        assert_eq!(sources.len(), 2);
        assert!(sources[0].current && sources[0].checkout);
        assert_eq!(sources[1].repo, "acme/extra");
        assert!(!sources[1].checkout, "a repository named in the settings is not a project");
        assert!(!sources[1].current);
    }

    #[test]
    fn a_repository_picked_for_a_board_the_ide_does_not_expose_stays_in_the_menu() {
        let host = MockHost::install().with_capabilities(&["storage", "project.read", "vcs.read"]);
        host.set_vcs_remotes(&[]);
        host.add_file(".git/config", "[remote \"origin\"]\n\turl = https://github.com/acme/api.git\n");
        let project = host.invocation().project().expect("mock project");
        let mut board = Board::new();
        board.sync.config.repo = "acme/typed".into();
        let sources = sources(&board, Some(&project));
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[1].repo, "acme/typed");
        assert!(!sources[1].checkout);
    }
}


