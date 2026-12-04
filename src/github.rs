//! Talking to GitHub: list a folder's tree, pin a commit, download a file.
//!
//! Nothing in here decides what to install or delete. Every failure becomes a `RemoteError`, and the engine treats
//! any `RemoteError` as "the answer is unknown": a missing network, a bad token, a rate limit, a 404 or a redirect
//! is never read as "the skill was removed upstream".

use std::collections::HashSet;
use std::ffi::OsStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::RepoConfig;
use crate::secret::Secret;
use crate::signin::{Need, NeedKind, looks_like_token};
use crate::tree::{self, EntryKind, Snapshot, SourceDiscovery, parse_snapshot};
use crate::win::cred;
use crate::win::http::{Client, HttpError, Request, Response, Url, percent_encode, percent_encode_path};
use crate::win::proc;

pub const DEFAULT_API_BASE: &str = "https://api.github.com";
pub const DEFAULT_RAW_BASE: &str = "https://raw.githubusercontent.com";
/// Largest tree listing accepted. GitHub itself stops at about 7 MB and marks the result truncated.
const MAX_TREE_BYTES: usize = 16 * 1024 * 1024;
const MAX_COMMIT_BYTES: usize = 4 * 1024;
const MAX_REPO_BYTES: usize = 64 * 1024;
const MAX_VIEWER_BYTES: usize = 64 * 1024;
const MAX_HEAD_PAGE_BYTES: usize = 512 * 1024;
const MAX_HEAD_PAGES: u32 = 20;
const MAX_HEADS: usize = 2000;
/// Room for transfer overhead on top of a file's declared size; the exact size is verified by the caller.
const FILE_SLACK_BYTES: usize = 64 * 1024;
const DEFAULT_RATE_LIMIT_WAIT_SECS: i64 = 60;

#[derive(Clone, Copy, Debug)]
pub struct RepoRef<'a> {
    pub owner: &'a str,
    pub name: &'a str,
    /// Empty means the repository's default branch.
    pub branch: &'a str,
    /// Folder inside the repository; empty for the root. No leading or trailing slash.
    pub path: &'a str,
}

impl<'a> RepoRef<'a> {
    pub fn of(cfg: &'a RepoConfig) -> Result<RepoRef<'a>, String> {
        let (owner, name) = cfg.owner_and_name().ok_or_else(|| format!("'{}' is not an owner/name repository", cfg.repo))?;
        Ok(RepoRef { owner, name, branch: &cfg.branch, path: &cfg.path })
    }

    fn reference(&self) -> &str {
        if self.branch.is_empty() { "HEAD" } else { self.branch }
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

/// The page on github.com that shows a repository, or one of its skills on the configured branch (`HEAD`, the default
/// branch, when none is set). For Plugins, the argument is a branch-root folder path. A skill named like the configured folder is taken to be that folder, as when the folder
/// itself is one skill; a skill of the same name inside it is then one click away. `None` when the owner or name has
/// anything but letters, digits, `-`, `_` and `.`.
pub fn web_url(cfg: &RepoConfig, skill: Option<&str>) -> Option<String> {
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    let repo = RepoRef::of(cfg).ok().filter(|r| plain(r.owner) && plain(r.name))?;
    let mut url = format!("https://github.com/{}/{}", repo.owner, repo.name);
    if let Some(skill) = skill {
        let kind = cfg.kind;
        let folders = if kind == crate::source::SourceKind::Plugins {
            if !skill.is_empty() {
                crate::pathsafe::check_rel_path(skill).ok()?;
            }
            [skill, ""]
        } else {
            if !kind.is_skills() {
                crate::pathsafe::check_component(skill).ok()?;
            }
            [repo.path, if kind.is_skills() && skill == cfg.single_skill_name() { "" } else { skill }]
        };
        url.push_str(if matches!(kind, crate::source::SourceKind::Agents | crate::source::SourceKind::Instructions) { "/blob/" } else { "/tree/" });
        url.push_str(&percent_encode_path(repo.reference()));
        for folder in folders.into_iter().filter(|f| !f.is_empty()) {
            url.push('/');
            url.push_str(&percent_encode_path(folder));
        }
    }
    Some(url)
}

/// Link directly to an item path from a branch-root preview listing.
pub fn web_url_path(cfg: &RepoConfig, path: &str) -> Option<String> {
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    let repo = RepoRef::of(cfg).ok().filter(|r| plain(r.owner) && plain(r.name))?;
    crate::pathsafe::check_rel_path(path).ok()?;
    let page = if matches!(cfg.kind, crate::source::SourceKind::Agents | crate::source::SourceKind::Instructions) { "blob" } else { "tree" };
    Some(format!("https://github.com/{}/{}/{}/{}/{}", repo.owner, repo.name, page, percent_encode_path(repo.reference()), percent_encode_path(path)))
}

pub enum TreeReply {
    /// The listing is the one the stored ETag stands for.
    NotModified,
    Snapshot {
        etag: Option<String>,
        snapshot: Snapshot,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// The token is missing, rejected or lacks permission.
    Auth,
    /// GitHub says it does not know the repository, branch or folder (or the caller may not see it).
    NotFound,
    RateLimited,
    Server,
    Redirect,
    Protocol,
    Network,
    TooLarge,
    Cancelled,
    /// The remote changed between listing and download.
    Changed,
    /// This computer cannot do the work (for example a full disk or a locked folder).
    Local,
}

impl FailureKind {
    /// Whether waiting is likely to fix it by itself.
    pub fn is_transient(self) -> bool {
        matches!(self, FailureKind::Network | FailureKind::Server | FailureKind::RateLimited | FailureKind::Changed | FailureKind::Cancelled)
    }
}

#[derive(Clone, Debug)]
pub struct RemoteError {
    pub kind: FailureKind,
    /// A sentence for the user.
    pub message: String,
    /// Do not try again before this time (seconds since 1970, UTC).
    pub retry_at: Option<i64>,
    /// The HTTP status, when this error came from an unsuccessful response. A rate limit is also marked in `kind`.
    pub status: Option<u16>,
    /// Engine adds the final request's sign-in reason, independent of the failure kind and retry time.
    pub need: Option<Need>,
}

impl RemoteError {
    pub fn new(kind: FailureKind, message: impl Into<String>) -> RemoteError {
        RemoteError { kind, message: message.into(), retry_at: None, status: None, need: None }
    }

    pub(crate) fn for_repo(self, repo: &RepoRef, token: Option<&Secret>) -> Self {
        self.for_request(token, || Some(repo.label()))
    }

    /// Interprets an HTTP failure using this attempt's token, not the repository's last known access.
    pub(crate) fn for_request(mut self, token: Option<&Secret>, repo: impl FnOnce() -> Option<String>) -> Self {
        let authenticated = token.is_some();
        hide_token(&mut self.message, token);
        let kind = match (self.kind, self.status) {
            (FailureKind::RateLimited, _) => NeedKind::RateLimited { authenticated },
            (FailureKind::Auth, Some(401)) => NeedKind::TokenRefused,
            (FailureKind::Auth, Some(403)) => NeedKind::AccessDenied,
            (FailureKind::NotFound, Some(404)) if authenticated => NeedKind::NotFoundWithToken,
            (FailureKind::NotFound, Some(404)) => NeedKind::NotFoundWithoutToken,
            _ => return self,
        };
        self.need = Some(Need { kind, repo: repo().filter(|label| redactable_token(label, token).is_none()) });
        self
    }
}

fn contains_token(text: &str, token: Option<&Secret>) -> bool {
    token.is_some_and(|t| !t.expose().is_empty() && text.contains(t.expose()))
}

// Older saves can contain arbitrary values that also occur in ordinary GitHub messages.
fn redactable_token<'a>(text: &str, token: Option<&'a Secret>) -> Option<&'a Secret> {
    token.filter(|t| looks_like_token(t.expose()) && contains_token(text, Some(t)))
}

fn hide_token(text: &mut String, token: Option<&Secret>) {
    if let Some(token) = redactable_token(text, token) {
        *text = text.replace(token.expose(), "[hidden]");
    }
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RemoteError {}

pub trait Remote: Send + Sync {
    /// The GitHub login that owns this candidate credential. Engine implements the authenticated `/user` probe.
    fn viewer(&self, _token: &Secret, _cancel: &AtomicBool) -> Result<String, RemoteError> {
        Err(RemoteError::new(FailureKind::Local, "This GitHub client cannot identify the signed-in user."))
    }

    /// All heads matching this first-segment prefix, without `refs/heads/`. Incomplete answers fail.
    fn matching_heads(&self, _repo: &RepoRef, _prefix: &str, _token: Option<&Secret>, _cancel: &AtomicBool) -> Result<Vec<String>, RemoteError> {
        Err(RemoteError::new(FailureKind::Local, "This GitHub client cannot list branch names."))
    }

    /// The repository's current default branch name, not a commit or a fallback to `main`.
    fn default_branch(&self, _repo: &RepoRef, _token: Option<&Secret>, _cancel: &AtomicBool) -> Result<String, RemoteError> {
        Err(RemoteError::new(FailureKind::Local, "This GitHub client cannot read the default branch."))
    }
    /// Lists the folder's whole tree. `etag` is the one stored with the last listing that was fully applied.
    fn tree(&self, repo: &RepoRef, etag: Option<&str>, token: Option<&Secret>, cancel: &AtomicBool) -> Result<TreeReply, RemoteError>;

    /// The commit the branch points to now, to pin file downloads to one consistent version.
    fn commit(&self, repo: &RepoRef, token: Option<&Secret>, cancel: &AtomicBool) -> Result<String, RemoteError>;

    /// Commits touching `rel`, newest first, pinned to `pin`. An empty page proves exhaustion.
    fn history(&self, repo: &RepoRef, pin: &str, rel: &str, page: u32, token: Option<&Secret>, cancel: &AtomicBool) -> Result<Vec<String>, RemoteError>;

    /// A complete historical subtree. Absence must be proven by a complete parent listing, never by a 404.
    fn historical_tree(&self, repo: &RepoRef, commit: &str, rel: &str, token: Option<&Secret>, cancel: &AtomicBool) -> Result<Option<Snapshot>, RemoteError>;

    /// Streams one file (`rel` is relative to the repository folder) as it was at `commit`.
    #[allow(clippy::too_many_arguments)]
    fn file(
        &self,
        repo: &RepoRef,
        commit: &str,
        rel: &str,
        expected_size: u64,
        token: Option<&Secret>,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<(), RemoteError>;
}

/// Fresh, unconditional discovery. Request the selected folder itself, so another folder, kind or branch cannot
/// accidentally supply names for this one. File paths in `SourceItems::Files` can go straight to `Remote::file`.
pub fn discover_source<'a>(
    remote: &dyn Remote,
    source: &'a RepoConfig,
    install_root_len: usize,
    token: Option<&Secret>,
    cancel: &AtomicBool,
) -> Result<SourceDiscovery<'a>, RemoteError> {
    let problems = source.problems();
    if !problems.is_empty() {
        return Err(RemoteError::new(FailureKind::Local, problems.join("; ")));
    }
    let reference = RepoRef::of(source).map_err(|why| RemoteError::new(FailureKind::Local, why))?;
    let cancelled = || cancel.load(Ordering::Relaxed).then(|| RemoteError::new(FailureKind::Cancelled, "listing the source was stopped"));
    if let Some(error) = cancelled() {
        return Err(error);
    }
    let TreeReply::Snapshot { snapshot, .. } = remote.tree(&reference, None, token, cancel)? else {
        return Err(RemoteError::new(FailureKind::Protocol, "GitHub answered 'not modified' without a fresh listing"));
    };
    if let Some(error) = cancelled() {
        return Err(error);
    }
    if snapshot.truncated {
        return Err(RemoteError::new(FailureKind::TooLarge, "GitHub cut the folder listing short; nothing was changed"));
    }
    tree::discover_source(source, snapshot, install_root_len).map_err(|why| RemoteError::new(FailureKind::Protocol, why))
}

/// Before interpreting any missing name as a removal, corroborate the entire listing once at the
/// recorded source's exact folder and pinned commit. A 404, missing subtree, or different tree is not absence.
pub fn confirm_source_at(
    remote: &dyn Remote,
    recorded: &RepoConfig,
    listing: &SourceDiscovery<'_>,
    pin: &str,
    token: Option<&Secret>,
    cancel: &AtomicBool,
) -> Result<(), RemoteError> {
    if !listing.complete_for(recorded) || !is_commit_sha(pin) {
        return Err(RemoteError::new(FailureKind::Protocol, "removals require a complete, safe listing for the recorded source and a pinned commit"));
    }
    let stopped = || RemoteError::new(FailureKind::Cancelled, "checking the source was stopped");
    if cancel.load(Ordering::Relaxed) {
        return Err(stopped());
    }
    let reference = RepoRef::of(recorded).map_err(|why| RemoteError::new(FailureKind::Local, why))?;
    let changed = || RemoteError::new(FailureKind::Changed, "the folder at the pinned commit does not confirm the source listing");
    let snapshot = remote.historical_tree(&reference, pin, "", token, cancel).map_err(|e| e.for_repo(&reference, token))?.ok_or_else(changed)?;
    if snapshot.sha != listing.tree_id() {
        return Err(changed());
    }
    if listing.is_lane_view() {
        // The lane came from the pinned branch-root listing; the same Git tree ID at the pin means the same content.
        return if cancel.load(Ordering::Relaxed) { Err(stopped()) } else { Ok(()) };
    }
    // Lengths were checked at discovery. Here we compare the pinned Git entries, not a local destination.
    let pinned = tree::discover_source(recorded, snapshot, 0).map_err(|why| RemoteError::new(FailureKind::Protocol, why))?;
    if cancel.load(Ordering::Relaxed) {
        return Err(stopped());
    }
    if pinned.complete_for(recorded) && pinned.items() == listing.items() { Ok(()) } else { Err(changed()) }
}

/// Where the token comes from. Resolved once per sync, never stored anywhere.
pub trait TokenProvider: Send + Sync {
    fn token(&self) -> Result<Secret, String>;
}

/// A candidate that Engine can supply to an ordinary client, without reading or writing saved credentials.
pub struct FixedToken(Secret);

impl FixedToken {
    /// Holds this candidate in memory for the lifetime of the provider.
    pub fn new(token: Secret) -> Self {
        Self(token)
    }
}

impl TokenProvider for FixedToken {
    fn token(&self) -> Result<Secret, String> {
        Ok(Secret::new(self.0.expose()))
    }
}

/// The Windows Credential Manager entry first, then `gh auth token`.
pub struct SystemTokens;

impl TokenProvider for SystemTokens {
    fn token(&self) -> Result<Secret, String> {
        if let Some(t) = cred::read_token() {
            return Ok(t);
        }
        proc::gh_token().map_err(|why| format!("no GitHub token is available: none is saved in Settings, and the GitHub CLI gave none ({why})"))
    }
}

pub fn now_epoch() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn is_commit_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn join_repo_path(folder: &str, rel: &str) -> String {
    if folder.is_empty() { rel.to_string() } else { format!("{folder}/{rel}") }
}

fn from_http(e: HttpError) -> RemoteError {
    let kind = match &e {
        HttpError::Cancelled | HttpError::Aborted => FailureKind::Cancelled,
        HttpError::TooLarge => FailureKind::TooLarge,
        HttpError::BadUrl(_) | HttpError::InsecureToken => FailureKind::Protocol,
        HttpError::Timeout | HttpError::Incomplete | HttpError::Os { .. } => FailureKind::Network,
    };
    RemoteError::new(kind, e.describe())
}

/// Turns an unsuccessful response into an error. Pure, so every status can be tested without a network.
pub fn failure(resp: &Response, what: &str, authenticated: bool, now: i64) -> RemoteError {
    classify_failure(resp, what, authenticated, now, None)
}

fn response_failure(resp: &Response, what: &str, token: Option<&Secret>) -> RemoteError {
    classify_failure(resp, what, token.is_some(), now_epoch(), token)
}

fn classify_failure(resp: &Response, what: &str, authenticated: bool, now: i64, token: Option<&Secret>) -> RemoteError {
    let mut api_message = serde_json::from_slice::<serde_json::Value>(&resp.error_body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str().map(str::to_string)))
        .unwrap_or_default();
    // A reflected credential is neither rate-limit evidence nor part of the detail shown to the user.
    hide_token(&mut api_message, token);
    let lower = api_message.to_ascii_lowercase();
    let exhausted = resp.header("x-ratelimit-remaining") == Some("0");
    let retry_after = resp.header("retry-after").and_then(|v| v.trim().parse::<i64>().ok());
    let limited = resp.status == 429 || (resp.status == 403 && (exhausted || retry_after.is_some() || lower.contains("rate limit") || lower.contains("abuse")));

    if limited {
        let reset = resp.header("x-ratelimit-reset").and_then(|v| v.trim().parse::<i64>().ok());
        let until = match (retry_after, reset) {
            (Some(secs), _) => now + secs.max(1),
            (None, Some(at)) if at > now => at,
            _ => now + DEFAULT_RATE_LIMIT_WAIT_SECS,
        };
        let hint = if authenticated { "" } else { " Signing in with the GitHub CLI (gh auth login) or saving a token in Settings raises the limit." };
        return RemoteError {
            kind: FailureKind::RateLimited,
            message: format!("GitHub's request limit has been reached; waiting before trying {what} again.{hint}"),
            retry_at: Some(until),
            status: Some(resp.status),
            need: None,
        };
    }
    let detail = if api_message.is_empty() { String::new() } else { format!(" (GitHub said: {})", api_message.chars().take(160).collect::<String>()) };
    let error = match resp.status {
        401 => RemoteError::new(FailureKind::Auth, format!("GitHub did not accept the token for {what}; it may have expired or been revoked{detail}")),
        403 => RemoteError::new(FailureKind::Auth, format!("GitHub refused access to {what}{detail}")),
        404 => {
            let why = if authenticated { "or your GitHub sign-in cannot see it" } else { "or it is private" };
            RemoteError::new(FailureKind::NotFound, format!("GitHub could not find {what}: it may not exist, the branch or folder may be wrong, {why}"))
        }
        300..=399 => RemoteError::new(
            FailureKind::Redirect,
            format!(
                "GitHub redirected the request for {what} (the repository may have been renamed or moved). Redirects are not followed; update the repository name in Settings"
            ),
        ),
        500..=599 => RemoteError::new(FailureKind::Server, format!("GitHub is having problems right now (HTTP {}); will try again later", resp.status)),
        other => RemoteError::new(FailureKind::Protocol, format!("GitHub answered {what} with an unexpected status ({other}){detail}")),
    };
    RemoteError { status: Some(resp.status), ..error }
}

pub(crate) fn valid_login(login: &str, token: &Secret) -> bool {
    let name = login.strip_suffix("[bot]").unwrap_or(login);
    (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        && !looks_like_token(login)
        && !contains_token(login, Some(token))
}

pub struct GitHubRemote {
    client: Client,
    api: String,
    raw: String,
    allow_loopback_viewer: bool,
}

/// A base address is accepted only if it is https, or plain http to this computer (used by the tests' fake server).
fn clean_base(value: &str) -> Result<String, String> {
    let url = Url::parse(value).map_err(|_| format!("'{value}' is not a usable web address"))?;
    if !(url.secure || url.is_loopback()) {
        return Err(format!("'{value}' is not allowed: only https, or http to this computer, can be used"));
    }
    Ok(value.trim_end_matches('/').to_string())
}

impl GitHubRemote {
    pub fn new() -> GitHubRemote {
        GitHubRemote::with_bases(DEFAULT_API_BASE, DEFAULT_RAW_BASE).expect("the built-in addresses are valid")
    }

    pub fn with_bases(api: &str, raw: &str) -> Result<GitHubRemote, String> {
        let agent = format!("tiny-skill-sync/{}", env!("CARGO_PKG_VERSION"));
        Ok(GitHubRemote { client: Client::new(&agent), api: clean_base(api)?, raw: clean_base(raw)?, allow_loopback_viewer: true })
    }

    /// Uses `TSS_API_BASE` and `TSS_RAW_BASE` when set (for tests); otherwise GitHub itself.
    /// A sign-in probe only uses an alternate API address for a loopback test server with `TSS_HOME`.
    pub fn from_env() -> Result<GitHubRemote, String> {
        let api = std::env::var("TSS_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.to_string());
        let raw = std::env::var("TSS_RAW_BASE").unwrap_or_else(|_| DEFAULT_RAW_BASE.to_string());
        Self::with_environment(&api, &raw, std::env::var_os("TSS_HOME").as_deref())
    }

    fn with_environment(api: &str, raw: &str, home: Option<&OsStr>) -> Result<Self, String> {
        let mut remote = Self::with_bases(api, raw)?;
        remote.allow_loopback_viewer = home.is_some_and(|home| !home.is_empty());
        Ok(remote)
    }

    fn viewer_url(&self) -> Result<Url, RemoteError> {
        let bad_origin = || RemoteError::new(FailureKind::Protocol, "Could not check the sign-in safely: the GitHub API address is not allowed.");
        let url = Url::parse(&format!("{}/user", self.api)).map_err(|_| bad_origin())?;
        let official = url.secure && url.host == "api.github.com" && url.port == 443 && url.path_and_query == "/user";
        let local = self.allow_loopback_viewer && url.is_loopback() && !self.api.contains(['?', '#']);
        if !official && !local {
            return Err(bad_origin());
        }
        Ok(url)
    }

    fn api_url(&self, repo: &RepoRef, tail: &str) -> Result<Url, RemoteError> {
        let slash = if tail.is_empty() { "" } else { "/" };
        let text = format!("{}/repos/{}/{}{slash}{tail}", self.api, percent_encode(repo.owner), percent_encode(repo.name));
        Url::parse(&text).map_err(from_http)
    }

    fn tree_at(&self, repo: &RepoRef, reference: &str, recursive: bool, token: Option<&Secret>, cancel: &AtomicBool) -> Result<Snapshot, RemoteError> {
        let query = if recursive { "?recursive=1" } else { "" };
        let url = self.api_url(repo, &format!("git/trees/{}{query}", percent_encode(reference)))?;
        let request = Request { url, headers: api_headers("application/vnd.github+json"), bearer: token, max_body: MAX_TREE_BYTES };
        let (resp, body) = self.client.get_bytes(&request, cancel).map_err(from_http)?;
        if resp.status != 200 {
            return Err(response_failure(&resp, &repo.label(), token));
        }
        let snapshot = parse_snapshot(&body).map_err(|why| RemoteError::new(FailureKind::Protocol, why))?;
        if !is_commit_sha(&snapshot.sha) || snapshot.entries.iter().any(|e| !is_commit_sha(&e.sha)) {
            return Err(RemoteError::new(FailureKind::Protocol, "GitHub returned an invalid historical tree id"));
        }
        if snapshot.truncated {
            return Err(RemoteError::new(FailureKind::TooLarge, "GitHub cut a historical listing short; nothing was changed"));
        }
        Ok(snapshot)
    }
}

impl Default for GitHubRemote {
    fn default() -> Self {
        GitHubRemote::new()
    }
}

fn api_headers(accept: &str) -> Vec<(&'static str, String)> {
    vec![("Accept", accept.to_string()), ("X-GitHub-Api-Version", "2022-11-28".to_string())]
}

// A GitHub Link header tells us whether there is another page, never where to send credentials.
// Fetch the next numeric page at the already configured API origin. The matching-refs endpoint
// can also return one unpaged answer, which is still subject to the body and total-count limits.
fn has_next_head_page(response: &Response) -> Result<bool, RemoteError> {
    let bad_link = || RemoteError::new(FailureKind::Protocol, "GitHub returned invalid branch pagination.");
    let mut next = false;
    for (_, header) in response.headers.iter().filter(|(name, _)| name == "link") {
        let mut link = header.as_str();
        loop {
            let (href, params) = link.trim_start().strip_prefix('<').and_then(|s| s.split_once('>')).ok_or_else(bad_link)?;
            let (params, rest) = params.split_once(',').map_or((params, None), |(params, rest)| (params, Some(rest)));
            let rel = params.trim().strip_prefix(';').and_then(|s| s.trim().strip_prefix("rel=")).ok_or_else(bad_link)?;
            let rel = rel.trim();
            let rel = rel.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(rel);
            // Accept GitHub's simple rel tokens; reject unexpected syntax rather than mistaking it for the last page.
            if href.is_empty() || rel.trim().is_empty() || !rel.bytes().all(|b| b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || b == b'-') {
                return Err(bad_link());
            }
            if rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("next")) {
                if next {
                    return Err(bad_link());
                }
                next = true;
            }
            let Some(rest) = rest else { break };
            link = rest;
        }
    }
    Ok(next)
}

impl Remote for GitHubRemote {
    fn viewer(&self, token: &Secret, cancel: &AtomicBool) -> Result<String, RemoteError> {
        if !looks_like_token(token.expose()) {
            return Err(RemoteError::new(FailureKind::Auth, "This does not look like a GitHub token. Nothing was sent to GitHub."));
        }
        let url = self.viewer_url()?;
        let request = Request { url, headers: api_headers("application/vnd.github+json"), bearer: Some(token), max_body: MAX_VIEWER_BYTES };
        let (resp, body) = self.client.get_bytes(&request, cancel).map_err(from_http)?;
        if resp.status != 200 {
            return Err(response_failure(&resp, "this sign-in", Some(token)).for_request(Some(token), || None));
        }
        #[derive(serde::Deserialize)]
        struct Viewer {
            login: String,
        }
        let invalid = || RemoteError::new(FailureKind::Protocol, "GitHub did not return a valid sign-in name.");
        let viewer: Viewer = crate::config::parse_json_object(&body).map_err(|_| invalid())?;
        if valid_login(&viewer.login, token) { Ok(viewer.login) } else { Err(invalid()) }
    }

    fn matching_heads(&self, repo: &RepoRef, prefix: &str, token: Option<&Secret>, cancel: &AtomicBool) -> Result<Vec<String>, RemoteError> {
        crate::location::check_segment(prefix).map_err(|why| RemoteError::new(FailureKind::Local, why))?;
        let prefix_url = percent_encode(prefix);
        let invalid = || RemoteError::new(FailureKind::Protocol, "GitHub returned an invalid list of branch names.");
        let too_many = || RemoteError::new(FailureKind::TooLarge, "GitHub listed too many matching branches.");
        let mut heads = Vec::new();
        let mut seen = HashSet::new();
        for page in 1..=MAX_HEAD_PAGES {
            let url = self.api_url(repo, &format!("git/matching-refs/heads/{prefix_url}?per_page=100&page={page}"))?;
            let request = Request { url, headers: api_headers("application/vnd.github+json"), bearer: token, max_body: MAX_HEAD_PAGE_BYTES };
            let (resp, body) = self.client.get_bytes(&request, cancel).map_err(from_http)?;
            if resp.status != 200 {
                return Err(response_failure(&resp, &repo.label(), token));
            }
            let rows: Vec<serde_json::Value> = serde_json::from_slice(&body).map_err(|_| invalid())?;
            let more = has_next_head_page(&resp)?;
            if rows.is_empty() && (page != 1 || more) {
                return Err(invalid());
            }
            if heads.len() + rows.len() > MAX_HEADS {
                return Err(too_many());
            }
            for row in rows {
                let branch = row.get("ref").and_then(|v| v.as_str()).and_then(|s| s.strip_prefix("refs/heads/")).ok_or_else(invalid)?;
                if !branch.starts_with(prefix) || crate::config::check_branch(branch).is_err() || !seen.insert(branch.to_owned()) {
                    return Err(invalid());
                }
                heads.push(branch.to_owned());
            }
            if !more {
                return Ok(heads);
            }
        }
        Err(too_many())
    }

    fn default_branch(&self, repo: &RepoRef, token: Option<&Secret>, cancel: &AtomicBool) -> Result<String, RemoteError> {
        #[derive(serde::Deserialize)]
        struct Repository {
            default_branch: String,
        }
        let request = Request { url: self.api_url(repo, "")?, headers: api_headers("application/vnd.github+json"), bearer: token, max_body: MAX_REPO_BYTES };
        let (resp, body) = self.client.get_bytes(&request, cancel).map_err(from_http)?;
        if resp.status != 200 {
            return Err(response_failure(&resp, &repo.label(), token));
        }
        let invalid = || RemoteError::new(FailureKind::Protocol, "GitHub did not return a valid default branch name.");
        let repo: Repository = crate::config::parse_json_object(&body).map_err(|_| invalid())?;
        crate::config::check_branch(&repo.default_branch).map_err(|_| invalid())?;
        Ok(repo.default_branch)
    }
    fn history(&self, repo: &RepoRef, pin: &str, rel: &str, page: u32, token: Option<&Secret>, cancel: &AtomicBool) -> Result<Vec<String>, RemoteError> {
        if !is_commit_sha(pin) || page == 0 {
            return Err(RemoteError::new(FailureKind::Protocol, "history was requested without a pinned commit or page"));
        }
        let path = if rel.is_empty() { repo.path.to_string() } else { join_repo_path(repo.path, rel) };
        let url = self.api_url(repo, &format!("commits?sha={pin}&path={}&per_page=100&page={page}", percent_encode(&path)))?;
        let request = Request { url, headers: api_headers("application/vnd.github+json"), bearer: token, max_body: MAX_TREE_BYTES };
        let (resp, body) = self.client.get_bytes(&request, cancel).map_err(from_http)?;
        if resp.status != 200 {
            return Err(response_failure(&resp, &repo.label(), token));
        }
        #[derive(serde::Deserialize)]
        struct Commit {
            sha: String,
        }
        let commits: Vec<Commit> =
            serde_json::from_slice(&body).map_err(|_| RemoteError::new(FailureKind::Protocol, "GitHub returned an incomplete history page"))?;
        let mut seen = std::collections::HashSet::new();
        if commits.len() > 100 || commits.iter().any(|c| !is_commit_sha(&c.sha) || !seen.insert(c.sha.to_ascii_lowercase())) {
            return Err(RemoteError::new(FailureKind::Protocol, "GitHub returned an invalid history page"));
        }
        Ok(commits.into_iter().map(|c| c.sha.to_ascii_lowercase()).collect())
    }

    fn historical_tree(&self, repo: &RepoRef, commit: &str, rel: &str, token: Option<&Secret>, cancel: &AtomicBool) -> Result<Option<Snapshot>, RemoteError> {
        if !is_commit_sha(commit) {
            return Err(RemoteError::new(FailureKind::Protocol, "a historical listing was requested without a pinned commit"));
        }
        let path = if rel.is_empty() { repo.path.to_string() } else { join_repo_path(repo.path, rel) };
        // "COMMIT:" names the root tree. GitHub answers a bare commit ID with that commit's ID as the tree's "sha".
        let mut reference = format!("{commit}:");
        for component in path.split('/').filter(|p| !p.is_empty()) {
            let parent = self.tree_at(repo, &reference, false, token, cancel)?;
            let mut seen = std::collections::HashSet::new();
            for entry in &parent.entries {
                if crate::pathsafe::check_component(&entry.path).is_err() || !seen.insert(crate::pathsafe::fold(&entry.path)) || !is_commit_sha(&entry.sha) {
                    return Err(RemoteError::new(FailureKind::Protocol, "GitHub returned an unsafe historical parent listing"));
                }
            }
            let Some(entry) = parent.entries.iter().find(|e| e.path == component) else { return Ok(None) };
            if entry.kind != EntryKind::Tree || entry.mode != "040000" {
                return Err(RemoteError::new(FailureKind::Protocol, "a historical folder is not a plain tree"));
            }
            reference = entry.sha.clone();
        }
        self.tree_at(repo, &reference, true, token, cancel).map(Some)
    }

    fn tree(&self, repo: &RepoRef, etag: Option<&str>, token: Option<&Secret>, cancel: &AtomicBool) -> Result<TreeReply, RemoteError> {
        // The whole "ref:path" is one encoded segment; GitHub accepts it for any branch name and nested folder.
        let spec = format!("{}:{}", repo.reference(), repo.path);
        let url = self.api_url(repo, &format!("git/trees/{}?recursive=1", percent_encode(&spec)))?;
        let mut headers = api_headers("application/vnd.github+json");
        if let Some(etag) = etag {
            headers.push(("If-None-Match", etag.to_string()));
        }
        let request = Request { url, headers, bearer: token, max_body: MAX_TREE_BYTES };
        let (resp, body) = self.client.get_bytes(&request, cancel).map_err(from_http)?;
        match resp.status {
            304 if etag.is_some() => Ok(TreeReply::NotModified),
            304 => Err(RemoteError::new(FailureKind::Protocol, "GitHub answered 'not modified' to a request that had no ETag")),
            200 => {
                let snapshot = parse_snapshot(&body).map_err(|e| RemoteError::new(FailureKind::Protocol, e))?;
                if snapshot.truncated {
                    return Err(RemoteError::new(
                        FailureKind::TooLarge,
                        format!("the folder in {} is too large for GitHub to list in one piece; point the repository at a smaller folder", repo.label()),
                    ));
                }
                Ok(TreeReply::Snapshot { etag: resp.header("etag").map(str::to_string), snapshot })
            }
            _ => Err(response_failure(&resp, &repo.label(), token)),
        }
    }

    fn commit(&self, repo: &RepoRef, token: Option<&Secret>, cancel: &AtomicBool) -> Result<String, RemoteError> {
        let url = self.api_url(repo, &format!("commits/{}", percent_encode(repo.reference())))?;
        let request = Request { url, headers: api_headers("application/vnd.github.sha"), bearer: token, max_body: MAX_COMMIT_BYTES };
        let (resp, body) = self.client.get_bytes(&request, cancel).map_err(from_http)?;
        if resp.status != 200 {
            return Err(response_failure(&resp, &repo.label(), token));
        }
        let sha = String::from_utf8_lossy(&body).trim().to_ascii_lowercase();
        if is_commit_sha(&sha) { Ok(sha) } else { Err(RemoteError::new(FailureKind::Protocol, "GitHub did not return a commit id")) }
    }

    fn file(
        &self,
        repo: &RepoRef,
        commit: &str,
        rel: &str,
        expected_size: u64,
        token: Option<&Secret>,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<(), RemoteError> {
        if !is_commit_sha(commit) {
            return Err(RemoteError::new(FailureKind::Protocol, "a download was requested without a pinned commit"));
        }
        let path = join_repo_path(repo.path, rel);
        let text = format!("{}/{}/{}/{}/{}", self.raw, percent_encode(repo.owner), percent_encode(repo.name), commit, percent_encode_path(&path));
        let url = Url::parse(&text).map_err(from_http)?;
        let max_body = usize::try_from(expected_size).unwrap_or(usize::MAX).saturating_add(FILE_SLACK_BYTES);
        let request = Request { url, headers: Vec::new(), bearer: token, max_body };
        let resp = self.client.get(&request, cancel, sink).map_err(from_http)?;
        if resp.status == 200 { Ok(()) } else { Err(response_failure(&resp, &format!("{}/{path}", repo.label()), token)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
        Response { status, headers: headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect(), error_body: body.as_bytes().to_vec() }
    }

    #[test]
    fn rate_limits_are_recognised_however_github_says_them() {
        let now = 1_000;
        let by_remaining = failure(&resp(403, &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1500")], "{}"), "r", false, now);
        assert_eq!((by_remaining.kind, by_remaining.retry_at), (FailureKind::RateLimited, Some(1500)));
        let by_429 = failure(&resp(429, &[("retry-after", "30")], ""), "r", true, now);
        assert_eq!((by_429.kind, by_429.retry_at), (FailureKind::RateLimited, Some(1030)));
        let by_message = failure(&resp(403, &[], r#"{"message":"You have exceeded a secondary rate limit."}"#), "r", true, now);
        assert_eq!((by_message.kind, by_message.retry_at), (FailureKind::RateLimited, Some(1060)));
        let stale_reset = failure(&resp(403, &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "900")], "{}"), "r", true, now);
        assert_eq!(stale_reset.retry_at, Some(1060), "a reset time in the past still waits a little");
        assert!(by_remaining.message.contains("gh auth login"), "anonymous users are told how to get more room");
        assert!(!by_429.message.contains("gh auth login"));
    }

    #[test]
    fn stored_values_without_token_shape_leave_github_errors_intact() {
        let now = 1_000;
        for (value, body) in [("limit", r#"{"message":"You have exceeded a secondary rate limit."}"#), ("abuse", r#"{"message":"GitHub detected abuse."}"#)] {
            let response = resp(403, &[], body);
            let e = classify_failure(&response, "o/n", true, now, Some(&Secret::new(value)));
            assert_eq!((e.kind, e.retry_at), (FailureKind::RateLimited, Some(now + 60)));
            assert_eq!(e.message, "GitHub's request limit has been reached; waiting before trying o/n again.");
        }
        let response = resp(401, &[], r#"{"message":"Bad credentials"}"#);
        let e = classify_failure(&response, "o/n", true, now, Some(&Secret::new("t")));
        assert_eq!(e.kind, FailureKind::Auth);
        assert!(e.message.ends_with("(GitHub said: Bad credentials)"), "the API's error detail must stay intact");
    }

    #[test]
    fn other_failures_are_classified_and_none_of_them_is_a_removal() {
        let now = 1_000;
        let cases = [
            (401, FailureKind::Auth),
            (403, FailureKind::Auth),
            (404, FailureKind::NotFound),
            (301, FailureKind::Redirect),
            (302, FailureKind::Redirect),
            (307, FailureKind::Redirect),
            (308, FailureKind::Redirect),
            (500, FailureKind::Server),
            (502, FailureKind::Server),
            (503, FailureKind::Server),
            (418, FailureKind::Protocol),
            (204, FailureKind::Protocol),
        ];
        for (status, kind) in cases {
            let e = failure(&resp(status, &[], r#"{"message":"boom"}"#), "owner/repo", false, now);
            assert_eq!((e.kind, e.status), (kind, Some(status)), "status {status}");
            assert!(e.retry_at.is_none());
            assert!(!e.message.is_empty());
        }
        assert!(failure(&resp(404, &[], ""), "r", false, now).message.contains("private"));
        assert!(failure(&resp(404, &[], ""), "r", true, now).message.contains("sign-in cannot see it"));
        assert!(failure(&resp(403, &[], r#"{"message":"Resource not accessible"}"#), "r", true, now).message.contains("Resource not accessible"));
    }

    #[test]
    fn long_or_hostile_server_messages_are_cut_down() {
        let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(5000));
        let e = failure(&resp(403, &[], &long), "r", true, 0);
        assert!(e.message.len() < 400);
        assert!(failure(&resp(403, &[], "<html>not json</html>"), "r", true, 0).kind == FailureKind::Auth);
    }

    #[test]
    fn only_transient_kinds_are_worth_waiting_for() {
        for kind in [FailureKind::Network, FailureKind::Server, FailureKind::RateLimited, FailureKind::Changed, FailureKind::Cancelled] {
            assert!(kind.is_transient());
        }
        for kind in [FailureKind::Auth, FailureKind::NotFound, FailureKind::Redirect, FailureKind::Protocol, FailureKind::TooLarge, FailureKind::Local] {
            assert!(!kind.is_transient());
        }
    }

    #[test]
    fn base_addresses_must_be_https_or_loopback() {
        assert_eq!(clean_base("https://api.github.com/").unwrap(), "https://api.github.com");
        assert_eq!(clean_base("http://127.0.0.1:8080").unwrap(), "http://127.0.0.1:8080");
        assert_eq!(clean_base("http://localhost:9").unwrap(), "http://localhost:9");
        assert!(clean_base("http://example.com").is_err());
        assert!(clean_base("http://127.attacker.example").is_err(), "a name that starts with 127. is not this computer");
        assert!(clean_base("http://127.0.0.1.evil.com").is_err());
        assert!(clean_base("ftp://x").is_err());
        assert!(clean_base("not a url").is_err());
        assert!(GitHubRemote::with_bases("http://example.com", DEFAULT_RAW_BASE).is_err());
    }

    #[test]
    fn signin_engine_viewer_routes_only_to_the_pinned_endpoint_or_a_local_test_server() {
        let with_api = |api| GitHubRemote::with_bases(api, DEFAULT_RAW_BASE).unwrap();
        let url = with_api(DEFAULT_API_BASE).viewer_url().unwrap();
        assert_eq!(url.to_string(), "https://api.github.com/user");
        for api in ["https://unrelated.example", "https://api.github.com:444", "https://api.github.com/another-endpoint", "http://localhost:9?not=a/path"] {
            assert!(with_api(api).viewer_url().is_err());
        }
        let mut local = with_api("http://127.0.0.1:9/api");
        assert_eq!(local.viewer_url().unwrap().path_and_query, "/api/user");
        local.allow_loopback_viewer = false;
        assert!(local.viewer_url().is_err());
    }

    #[test]
    fn signin_engine_loopback_viewer_requires_a_nonempty_test_home() {
        for (home, allow_loopback) in [(None, false), (Some(OsStr::new("")), false), (Some(OsStr::new(r"C:\tss-test")), true)] {
            for (api, endpoint) in
                [(DEFAULT_API_BASE, Some("https://api.github.com/user")), ("http://127.0.0.1:9/api", allow_loopback.then_some("http://127.0.0.1:9/api/user"))]
            {
                let remote = GitHubRemote::with_environment(api, DEFAULT_RAW_BASE, home).unwrap();
                assert_eq!(remote.allow_loopback_viewer, allow_loopback, "{api}, home: {home:?}");
                assert_eq!(
                    remote.viewer_url().map(|url| url.to_string()).map_err(|error| error.kind),
                    endpoint.map(str::to_owned).ok_or(FailureKind::Protocol),
                    "{api}, home: {home:?}",
                );
            }
        }
    }

    #[test]
    fn urls_encode_the_reference_path_and_names() {
        let remote = GitHubRemote::with_bases("https://api.github.com", "https://raw.githubusercontent.com").unwrap();
        let repo = RepoRef { owner: "Owner", name: "my.repo", branch: "feature/x y", path: "skills/my skills" };
        let url = remote.api_url(&repo, &format!("git/trees/{}?recursive=1", percent_encode(&format!("{}:{}", repo.reference(), repo.path)))).unwrap();
        assert_eq!(url.host, "api.github.com");
        assert_eq!(url.path_and_query, "/repos/Owner/my.repo/git/trees/feature%2Fx%20y%3Askills%2Fmy%20skills?recursive=1");
        let root = RepoRef { owner: "o", name: "n", branch: "", path: "" };
        assert_eq!(root.reference(), "HEAD");
        assert_eq!(join_repo_path(root.path, "a/b.md"), "a/b.md");
        assert_eq!(join_repo_path("skills", "a/b.md"), "skills/a/b.md");
    }

    #[test]
    fn only_full_commit_ids_are_accepted() {
        assert!(is_commit_sha(&"a".repeat(40)));
        assert!(is_commit_sha("8c3d5be0d1e0c40c1e0ea18337ef5a910e1067cf"));
        assert!(!is_commit_sha("main"));
        assert!(!is_commit_sha(&"g".repeat(40)));
        assert!(!is_commit_sha(&"a".repeat(39)));
        assert!(!is_commit_sha("../../evil"));
    }

    #[test]
    fn a_file_request_without_a_pinned_commit_is_refused_before_any_network_use() {
        let remote = GitHubRemote::with_bases("http://127.0.0.1:9", "http://127.0.0.1:9").unwrap();
        let repo = RepoRef { owner: "o", name: "n", branch: "", path: "" };
        let e = remote.file(&repo, "main", "a.md", 1, None, &AtomicBool::new(false), &mut |_| true).unwrap_err();
        assert_eq!(e.kind, FailureKind::Protocol);
    }

    #[test]
    fn web_links_show_the_repository_or_a_skill_on_the_branch_with_every_part_encoded() {
        let cfg = |repo: &str, branch: &str, path: &str| RepoConfig {
            repo: repo.to_string(),
            branch: branch.to_string(),
            path: path.to_string(),
            ..RepoConfig::default()
        };
        let plain = cfg("o-1/n_2.x", "", "");
        assert_eq!(web_url(&plain, None).as_deref(), Some("https://github.com/o-1/n_2.x"));
        assert_eq!(web_url(&plain, Some("my skill")).as_deref(), Some("https://github.com/o-1/n_2.x/tree/HEAD/my%20skill"));
        let deep = cfg("o/n", "feature/x y", "skills/team #1");
        assert_eq!(web_url(&deep, Some("a&b")).as_deref(), Some("https://github.com/o/n/tree/feature/x%20y/skills/team%20%231/a%26b"));
        // The folder is itself one skill: its own page, whether it is a folder or the whole repository.
        assert_eq!(web_url(&deep, Some("team #1")).as_deref(), Some("https://github.com/o/n/tree/feature/x%20y/skills/team%20%231"));
        assert_eq!(web_url(&plain, Some("n_2.x")).as_deref(), Some("https://github.com/o-1/n_2.x/tree/HEAD"));
        for odd in ["o/n?x", "o/n#x", "o/n/x", "o%2f/n", "/n", "o/", "o\u{202e}/n", "nothing"] {
            assert_eq!(web_url(&cfg(odd, "", ""), Some("s")), None, "{odd}");
        }
        let mut agent = deep.clone();
        agent.kind = crate::source::SourceKind::Agents;
        assert_eq!(
            web_url_path(&agent, ".github/agents/team%20lead.agent.md").as_deref(),
            Some("https://github.com/o/n/blob/feature/x%20y/.github/agents/team%2520lead.agent.md")
        );
        assert_eq!(web_url_path(&deep, "plugins/team #1").as_deref(), Some("https://github.com/o/n/tree/feature/x%20y/plugins/team%20%231"));
        assert_eq!(web_url_path(&deep, "../outside"), None);
    }
}
