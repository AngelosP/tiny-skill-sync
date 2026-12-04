//! Read-only verification of a candidate credential before any sign-in can be saved.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::{check_owner, check_repo_name};
use crate::github::{FailureKind, Remote, RepoRef, valid_login};
use crate::secret::Secret;
use crate::signin::{ProbeResult, looks_like_token};

/// Check a candidate on the worker. `repo`, if present, is an `owner/repo` name, not a URL, branch or folder.
/// Ask GitHub who the token belongs to and, with the same token, whether it can see that repository. `Accepted`
/// with `can_read_repo: Some(false)` proves the sign-in works, not that it can read the named repository.
/// Never reads saved credentials, changes settings or saves the candidate. A cancelled check is not acceptance.
pub fn probe_token(remote: &dyn Remote, token: &Secret, repo: Option<&str>, cancel: &AtomicBool) -> ProbeResult {
    let stopped = || cancel.load(Ordering::Relaxed);
    if stopped() {
        return probe_failure(FailureKind::Cancelled);
    }
    if !looks_like_token(token.expose()) {
        return ProbeResult::CouldNotCheck("This does not look like a GitHub token. Nothing was sent to GitHub.".into());
    }
    let viewer = remote.viewer(token, cancel);
    if stopped() {
        return probe_failure(FailureKind::Cancelled);
    }
    let login = match viewer {
        Ok(login) if valid_login(&login, token) => login,
        Ok(_) => return probe_failure(FailureKind::Protocol),
        Err(error) => return probe_failure(error.kind),
    };
    let Some(repo) = repo else { return ProbeResult::Accepted { login, can_read_repo: None } };
    let valid_repo = |(owner, name): &(&str, &str)| !repo.contains(token.expose()) && check_owner(owner).is_ok() && check_repo_name(name).is_ok();
    let Some((owner, name)) = repo.split_once('/').filter(valid_repo) else {
        return ProbeResult::CouldNotCheck("Use a GitHub repository name like owner/repo.".into());
    };
    let visible = remote.default_branch(&RepoRef { owner, name, branch: "", path: "" }, Some(token), cancel);
    if stopped() {
        return probe_failure(FailureKind::Cancelled);
    }
    let can_read_repo = match visible {
        Ok(_) => true,
        Err(error) if error.kind == FailureKind::NotFound => false,
        Err(error) => return probe_failure(error.kind),
    };
    ProbeResult::Accepted { login, can_read_repo: Some(can_read_repo) }
}

fn probe_failure(kind: FailureKind) -> ProbeResult {
    let message = match kind {
        FailureKind::Auth => return ProbeResult::Rejected,
        FailureKind::Cancelled => "The sign-in check was cancelled.",
        FailureKind::RateLimited => "GitHub is limiting requests. Wait and try again.",
        FailureKind::Network => "Could not connect to GitHub. Check your connection and try again.",
        FailureKind::Server => "GitHub is having problems right now. Try again later.",
        _ => "Could not check the sign-in with GitHub. Try again.",
    };
    ProbeResult::CouldNotCheck(message.into())
}
