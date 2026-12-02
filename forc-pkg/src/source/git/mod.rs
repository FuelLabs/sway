mod auth;

use crate::manifest::GenericManifestFile;
use crate::{
    manifest::{self, PackageManifestFile},
    source,
};
use anyhow::{anyhow, bail, Context, Result};
use forc_tracing::println_action_green;
use forc_util::git_checkouts_directory;
use serde::{Deserialize, Serialize};
use std::fmt::Display;
use std::{
    collections::hash_map,
    fmt, fs,
    path::{Path, PathBuf},
    str::FromStr,
};

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct Url {
    url: gix_url::Url,
}

/// A git repo with a `Forc.toml` manifest at its root.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct Source {
    /// The URL at which the repository is located.
    pub repo: Url,
    /// A git reference, e.g. a branch or tag.
    pub reference: Reference,
}

impl Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} {}", self.repo, self.reference)
    }
}

/// Used to distinguish between types of git references.
///
/// For the most part, `Reference` is useful to refine the `refspecs` used to fetch remote
/// repositories.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize, Default)]
pub enum Reference {
    Branch(String),
    Tag(String),
    Rev(String),
    #[default]
    DefaultBranch,
}

/// A pinned instance of a git source.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
pub struct Pinned {
    /// The git source that is being pinned.
    pub source: Source,
    /// The hash to which we have pinned the source.
    pub commit_hash: String,
}

/// Error returned upon failed parsing of `Pinned::from_str`.
#[derive(Clone, Debug)]
pub enum PinnedParseError {
    Prefix,
    Url,
    Reference,
    CommitHash,
}

/// Represents the Head's commit hash and time (in seconds) from epoch
type HeadWithTime = (String, i64);

const DEFAULT_REMOTE_NAME: &str = "origin";

/// The name of the index file in a checkout. It is the last file that a checkout gets, so a
/// checkout that has it is complete.
const INDEX_FILE_NAME: &str = ".forc_index";

/// Everything needed to recognize a checkout in offline mode
///
/// Since we are omitting `.git` folder to save disk space, we need an indexing file
/// to recognize a checkout while searching local checkouts in offline mode
#[derive(Serialize, Deserialize)]
pub struct SourceIndex {
    /// Type of the git reference
    pub git_reference: Reference,
    pub head_with_time: HeadWithTime,
}

impl SourceIndex {
    pub fn new(time: i64, git_reference: Reference, commit_hash: String) -> SourceIndex {
        SourceIndex {
            git_reference,
            head_with_time: (commit_hash, time),
        }
    }
}

impl Reference {
    /// Resolves the parsed forc git reference to the associated git ID.
    pub fn resolve(&self, repo: &git2::Repository) -> Result<git2::Oid> {
        // Find the commit associated with this tag.
        fn resolve_tag(repo: &git2::Repository, tag: &str) -> Result<git2::Oid> {
            let refname = format!("refs/remotes/{DEFAULT_REMOTE_NAME}/tags/{tag}");
            let id = repo.refname_to_id(&refname)?;
            let obj = repo.find_object(id, None)?;
            let obj = obj.peel(git2::ObjectType::Commit)?;
            Ok(obj.id())
        }

        // Resolve to the target for the given branch.
        fn resolve_branch(repo: &git2::Repository, branch: &str) -> Result<git2::Oid> {
            let name = format!("{DEFAULT_REMOTE_NAME}/{branch}");
            let b = repo
                .find_branch(&name, git2::BranchType::Remote)
                .with_context(|| format!("failed to find branch `{branch}`"))?;
            b.get()
                .target()
                .ok_or_else(|| anyhow::format_err!("branch `{}` did not have a target", branch))
        }

        // Use the HEAD commit when default branch is specified.
        fn resolve_default_branch(repo: &git2::Repository) -> Result<git2::Oid> {
            let head_id =
                repo.refname_to_id(&format!("refs/remotes/{DEFAULT_REMOTE_NAME}/HEAD"))?;
            let head = repo.find_object(head_id, None)?;
            Ok(head.peel(git2::ObjectType::Commit)?.id())
        }

        // Find the commit for the given revision.
        fn resolve_rev(repo: &git2::Repository, rev: &str) -> Result<git2::Oid> {
            let obj = repo.revparse_single(rev)?;
            match obj.as_tag() {
                Some(tag) => Ok(tag.target_id()),
                None => Ok(obj.id()),
            }
        }

        match self {
            Reference::Tag(s) => {
                resolve_tag(repo, s).with_context(|| format!("failed to find tag `{s}`"))
            }
            Reference::Branch(s) => resolve_branch(repo, s),
            Reference::DefaultBranch => resolve_default_branch(repo),
            Reference::Rev(s) => resolve_rev(repo, s),
        }
    }
}

impl Pinned {
    pub const PREFIX: &'static str = "git";
}

impl source::Pin for Source {
    type Pinned = Pinned;
    fn pin(&self, ctx: source::PinCtx) -> Result<(Self::Pinned, PathBuf)> {
        // If the git source directly specifies a full commit hash, we should check
        // to see if we have a local copy. Otherwise we cannot know what commit we should pin
        // to without fetching the repo into a temporary directory.
        let pinned = if ctx.offline() {
            let (_local_path, commit_hash) =
                search_source_locally(ctx.name(), self)?.ok_or_else(|| {
                    anyhow!(
                        "Unable to fetch pkg {:?} from {} in offline mode",
                        ctx.name(),
                        self.repo
                    )
                })?;
            Pinned {
                source: self.clone(),
                commit_hash,
            }
        } else if let Reference::DefaultBranch | Reference::Branch(_) = self.reference {
            // If the reference is to a branch or to the default branch we need to fetch
            // from remote even though we may have it locally. Because remote may contain a
            // newer commit.
            pin(ctx.fetch_id(), ctx.name(), self.clone())?
        } else {
            // If we are in online mode and the reference is to a specific commit (tag or
            // rev) we can first search it locally and re-use it.
            match search_source_locally(ctx.name(), self) {
                Ok(Some((_local_path, commit_hash))) => Pinned {
                    source: self.clone(),
                    commit_hash,
                },
                _ => {
                    // If the checkout we are looking for does not exists locally or an
                    // error happened during the search fetch it
                    pin(ctx.fetch_id(), ctx.name(), self.clone())?
                }
            }
        };
        let repo_path = commit_path(ctx.name(), &pinned.source.repo, &pinned.commit_hash);
        Ok((pinned, repo_path))
    }
}

impl source::Fetch for Pinned {
    fn fetch(&self, ctx: source::PinCtx, repo_path: &Path) -> Result<PackageManifestFile> {
        // Co-ordinate access to the git checkout directory using an advisory file lock.
        let mut lock = forc_util::path_lock(repo_path)?;
        // TODO: Here we assume that if the local path already exists, that it contains the
        // full and correct source for that commit and hasn't been tampered with. This is
        // probably fine for most cases as users should never be touching these
        // directories, however we should add some code to validate this. E.g. can we
        // recreate the git hash by hashing the directory or something along these lines
        // using git?
        // https://github.com/FuelLabs/sway/issues/7075
        {
            let _guard = lock.write()?;
            // A directory without the index file is the rest of an interrupted checkout.
            if !is_complete_checkout(repo_path) {
                if ctx.offline() {
                    bail!(
                        "Unable to fetch pkg {:?} from {} in offline mode",
                        ctx.name(),
                        self.source.repo
                    );
                }
                println_action_green(
                    "Fetching",
                    &format!("{} {}", ansiterm::Style::new().bold().paint(ctx.name), self),
                );
                fetch(ctx.fetch_id(), ctx.name(), self)?;
            }
        }
        let path = {
            let _guard = lock.read()?;
            manifest::find_within(repo_path, ctx.name())
                .ok_or_else(|| anyhow!("failed to find package `{}` in {}", ctx.name(), self))?
        };
        PackageManifestFile::from_file(path)
    }
}

impl source::DepPath for Pinned {
    fn dep_path(&self, name: &str) -> anyhow::Result<source::DependencyPath> {
        let repo_path = commit_path(name, &self.source.repo, &self.commit_hash);
        // Co-ordinate access to the git checkout directory using an advisory file lock.
        let lock = forc_util::path_lock(&repo_path)?;
        let _guard = lock.read()?;
        let path = manifest::find_within(&repo_path, name)
            .ok_or_else(|| anyhow!("failed to find package `{}` in {}", name, self))?;
        Ok(source::DependencyPath::ManifestPath(path))
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let url_string = self.url.to_bstring().to_string();
        write!(f, "{url_string}")
    }
}

impl fmt::Display for Pinned {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        // git+<url/to/repo>?<ref_kind>=<ref_string>#<commit>
        write!(
            f,
            "{}+{}?{}#{}",
            Self::PREFIX,
            self.source.repo,
            self.source.reference,
            self.commit_hash
        )
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Reference::Branch(ref s) => write!(f, "branch={s}"),
            Reference::Tag(ref s) => write!(f, "tag={s}"),
            Reference::Rev(ref _s) => write!(f, "rev"),
            Reference::DefaultBranch => write!(f, "default-branch"),
        }
    }
}

impl FromStr for Url {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let url = gix_url::Url::from_bytes(s.as_bytes().into()).map_err(|e| anyhow!("{}", e))?;
        Ok(Self { url })
    }
}

impl FromStr for Pinned {
    type Err = PinnedParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // git+<url/to/repo>?<reference>#<commit>
        let s = s.trim();

        // Check for "git+" at the start.
        let prefix_plus = format!("{}+", Self::PREFIX);
        if s.find(&prefix_plus) != Some(0) {
            return Err(PinnedParseError::Prefix);
        }
        let s = &s[prefix_plus.len()..];

        // Parse the `repo` URL.
        let repo_str = s.split('?').next().ok_or(PinnedParseError::Url)?;
        let repo = Url::from_str(repo_str).map_err(|_| PinnedParseError::Url)?;
        let s = &s[repo_str.len() + "?".len()..];

        // Parse the git reference and commit hash. This can be any of either:
        // - `branch=<branch-name>#<commit-hash>`
        // - `tag=<tag-name>#<commit-hash>`
        // - `rev#<commit-hash>`
        // - `default#<commit-hash>`
        let mut s_iter = s.split('#');
        let reference = s_iter.next().ok_or(PinnedParseError::Reference)?;
        let commit_hash = s_iter
            .next()
            .ok_or(PinnedParseError::CommitHash)?
            .to_string();
        validate_git_commit_hash(&commit_hash).map_err(|_| PinnedParseError::CommitHash)?;

        const BRANCH: &str = "branch=";
        const TAG: &str = "tag=";
        let reference = if reference.find(BRANCH) == Some(0) {
            Reference::Branch(reference[BRANCH.len()..].to_string())
        } else if reference.find(TAG) == Some(0) {
            Reference::Tag(reference[TAG.len()..].to_string())
        } else if reference == "rev" {
            Reference::Rev(commit_hash.to_string())
        } else if reference == "default-branch" {
            Reference::DefaultBranch
        } else {
            return Err(PinnedParseError::Reference);
        };

        let source = Source { repo, reference };
        Ok(Self {
            source,
            commit_hash,
        })
    }
}

impl From<Pinned> for source::Pinned {
    fn from(p: Pinned) -> Self {
        Self::Git(p)
    }
}

/// The name to use for a package's git repository under the user's forc directory.
fn git_repo_dir_name(name: &str, repo: &Url) -> String {
    use std::hash::{Hash, Hasher};
    fn hash_url(url: &Url) -> u64 {
        let mut hasher = hash_map::DefaultHasher::new();
        url.hash(&mut hasher);
        hasher.finish()
    }
    let repo_url_hash = hash_url(repo);
    format!("{name}-{repo_url_hash:x}")
}

fn validate_git_commit_hash(commit_hash: &str) -> Result<()> {
    const LEN: usize = 40;
    if commit_hash.len() != LEN {
        bail!(
            "invalid hash length: expected {}, found {}",
            LEN,
            commit_hash.len()
        );
    }
    if !commit_hash.chars().all(|c| c.is_ascii_alphanumeric()) {
        bail!("hash contains one or more non-ascii-alphanumeric characters");
    }
    Ok(())
}

/// A temporary directory that we can use for cloning a git-sourced package's repo and discovering
/// the current HEAD for the given git reference.
///
/// The resulting directory is:
///
/// ```ignore
/// $HOME/.forc/git/checkouts/tmp/<fetch_id>-name-<repo_url_hash>
/// ```
///
/// A unique `fetch_id` may be specified to avoid contention over the git repo directory in the
/// case that multiple processes or threads may be building different projects that may require
/// fetching the same dependency.
fn tmp_git_repo_dir(fetch_id: u64, name: &str, repo: &Url) -> PathBuf {
    let repo_dir_name = format!("{:x}-{}", fetch_id, git_repo_dir_name(name, repo));
    git_checkouts_directory().join("tmp").join(repo_dir_name)
}

/// The proxy options for a fetch from the repository at `repo_url`.
///
/// libgit2 can find the proxy in the git configuration (`http.proxy`) or in the environment, but
/// it can use an HTTP proxy only. If the proxy for this repository is of a different kind, for
/// example SOCKS, the fetch gets no proxy options and connects directly.
fn proxy_options<'a>(config: &git2::Config, repo_url: &str) -> git2::ProxyOptions<'a> {
    let proxy = proxy_for(repo_url, config.get_string("http.proxy").ok(), |var| {
        std::env::var(var).ok()
    });
    let mut proxy_opts = git2::ProxyOptions::new();
    if proxy.is_none_or(|proxy| is_http_proxy(&proxy)) {
        proxy_opts.auto();
    }
    proxy_opts
}

/// The proxy that a fetch from `repo_url` uses, if there is one.
///
/// The proxy of the git configuration comes before the environment. In the environment, the
/// variable depends on the scheme of the repository URL: a proxy for `http` URLs has no effect on
/// a fetch from an `https` URL.
fn proxy_for(
    repo_url: &str,
    config_proxy: Option<String>,
    env_var: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let scheme = repo_url.split_once("://").map(|(scheme, _)| scheme);
    let env_vars: &[&str] = match scheme {
        Some(scheme) if scheme.eq_ignore_ascii_case("https") => &["https_proxy", "HTTPS_PROXY"],
        Some(scheme) if scheme.eq_ignore_ascii_case("http") => &["http_proxy", "HTTP_PROXY"],
        // A fetch from a different kind of URL, for example a local path, uses no HTTP proxy.
        _ => return None,
    };
    let non_empty = |proxy: String| (!proxy.trim().is_empty()).then_some(proxy);
    config_proxy.and_then(non_empty).or_else(|| {
        env_vars
            .iter()
            .find_map(|var| env_var(var).and_then(non_empty))
    })
}

/// Returns `true` if the given proxy URL is the URL of an HTTP proxy. libgit2 reads a value
/// without a scheme as the address of an HTTP proxy.
fn is_http_proxy(proxy: &str) -> bool {
    match proxy.trim().split_once("://") {
        Some((scheme, _)) => ["http", "https"]
            .iter()
            .any(|http| scheme.eq_ignore_ascii_case(http)),
        None => true,
    }
}

/// The age after which a temporary directory is the rest of an interrupted fetch. A fetch that is
/// in progress is much younger.
const MAX_TMP_DIR_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Returns `true` if the directory entry has had no change for at least `age`.
fn is_older_than(entry: &fs::DirEntry, age: std::time::Duration) -> bool {
    entry
        .metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= age)
}

/// Remove each directory in `tmp_dir` that has had no change for at least `age`.
fn remove_tmp_repos_older_than(tmp_dir: &Path, age: std::time::Duration) {
    let Ok(entries) = fs::read_dir(tmp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if is_older_than(&entry, age) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Given a git reference, build a list of `refspecs` required for the fetch operation.
///
/// Also returns whether or not our reference implies we require fetching tags.
fn git_ref_to_refspecs(reference: &Reference) -> (Vec<String>, bool) {
    let mut refspecs = vec![];
    let mut tags = false;
    match reference {
        Reference::Branch(s) => {
            refspecs.push(format!(
                "+refs/heads/{s}:refs/remotes/{DEFAULT_REMOTE_NAME}/{s}"
            ));
        }
        Reference::Tag(s) => {
            refspecs.push(format!(
                "+refs/tags/{s}:refs/remotes/{DEFAULT_REMOTE_NAME}/tags/{s}"
            ));
        }
        Reference::Rev(s) => {
            if s.starts_with("refs/") {
                refspecs.push(format!("+{s}:{s}"));
            } else {
                // We can't fetch the commit directly, so we fetch all branches and tags in order
                // to find it.
                refspecs.push(format!(
                    "+refs/heads/*:refs/remotes/{DEFAULT_REMOTE_NAME}/*"
                ));
                refspecs.push(format!("+HEAD:refs/remotes/{DEFAULT_REMOTE_NAME}/HEAD"));
                tags = true;
            }
        }
        Reference::DefaultBranch => {
            refspecs.push(format!("+HEAD:refs/remotes/{DEFAULT_REMOTE_NAME}/HEAD"));
        }
    }
    (refspecs, tags)
}

/// Whether the tip commit of the given reference is all that a fetch of it needs.
///
/// A tag, a branch and the default branch each name a single tip. A bare revision does not name a
/// ref that we can ask the remote for, so it needs the full history.
fn is_single_tip(reference: &Reference) -> bool {
    !matches!(reference, Reference::Rev(_))
}

/// Initializes a temporary git repo for the package and fetches only the reference associated with
/// the given source.
///
/// When `shallow` is `true`, only the tip commit of the reference is fetched, without its history.
fn with_tmp_git_repo<F, O>(
    fetch_id: u64,
    name: &str,
    source: &Source,
    shallow: bool,
    f: F,
) -> Result<O>
where
    F: FnOnce(git2::Repository) -> Result<O>,
{
    // Clear existing temporary directory if it exists.
    let repo_dir = tmp_git_repo_dir(fetch_id, name, &source.repo);
    if repo_dir.exists() {
        let _ = std::fs::remove_dir_all(&repo_dir);
    }
    // An interrupted fetch cannot remove its temporary repo. Remove the ones that are too old to
    // be in use.
    if let Some(tmp_dir) = repo_dir.parent() {
        remove_tmp_repos_older_than(tmp_dir, MAX_TMP_DIR_AGE);
    }

    // Add a guard to ensure cleanup happens if we got out of scope whether by
    // returning or panicking.
    let _cleanup_guard = scopeguard::guard(&repo_dir, |dir| {
        let _ = std::fs::remove_dir_all(dir);
    });

    let config = git2::Config::open_default().unwrap();
    let proxy_opts = proxy_options(&config, &source.repo.to_string());

    // Init auth manager
    let mut auth_handler = auth::AuthHandler::default_with_config(config);

    // Setup remote callbacks
    let mut callback = git2::RemoteCallbacks::new();
    callback.credentials(move |url, username, allowed| {
        auth_handler.handle_callback(url, username, allowed)
    });

    // Initialise the repository.
    let repo = git2::Repository::init(&repo_dir)
        .map_err(|e| anyhow!("failed to init repo at \"{}\": {}", repo_dir.display(), e))?;

    // Fetch the necessary references.
    let (refspecs, tags) = git_ref_to_refspecs(&source.reference);

    // Fetch the refspecs.
    let mut fetch_opts = git2::FetchOptions::new();
    fetch_opts.remote_callbacks(callback);
    fetch_opts.proxy_options(proxy_opts);

    if tags {
        fetch_opts.download_tags(git2::AutotagOption::All);
    }
    if shallow {
        fetch_opts.depth(1);
    }
    let repo_url_string = source.repo.to_string();
    // Keep the cause in the text, because a caller can print only the outermost message.
    repo.remote_anonymous(&repo_url_string)?
        .fetch(&refspecs, Some(&mut fetch_opts), None)
        .map_err(|e| {
            anyhow!(
                "failed to fetch `{}`: {}. Check your connection or run in `--offline` mode",
                &repo_url_string,
                e
            )
        })?;

    // Call the user function.
    let output = f(repo)?;
    Ok(output)
}

/// Pin the given git-sourced package.
///
/// This clones the repository to a temporary directory in order to determine the commit at the
/// HEAD of the given git reference.
pub fn pin(fetch_id: u64, name: &str, source: Source) -> Result<Pinned> {
    // The tip of the reference is all we need to resolve it. Not every remote can serve a shallow
    // fetch, so if the shallow fetch fails we fetch the full history instead.
    let commit_hash = if is_single_tip(&source.reference) {
        match resolve_commit_hash(fetch_id, name, &source, true) {
            Ok(commit_hash) => commit_hash,
            Err(_) => resolve_commit_hash(fetch_id, name, &source, false)?,
        }
    } else {
        resolve_commit_hash(fetch_id, name, &source, false)?
    };
    Ok(Pinned {
        source,
        commit_hash,
    })
}

/// Fetch the source into a temporary repo and resolve its reference to a commit hash.
fn resolve_commit_hash(
    fetch_id: u64,
    name: &str,
    source: &Source,
    shallow: bool,
) -> Result<String> {
    with_tmp_git_repo(fetch_id, name, source, shallow, |repo| {
        // Resolve the reference to the commit ID.
        let commit_id = source
            .reference
            .resolve(&repo)
            .with_context(|| format!("Failed to resolve manifest reference: {source}"))?;
        Ok(format!("{commit_id}"))
    })
}

/// The path to which a git package commit should be checked out.
///
/// The resulting directory is:
///
/// ```ignore
/// $HOME/.forc/git/checkouts/name-<repo_url_hash>/<commit_hash>
/// ```
///
/// where `<repo_url_hash>` is a hash of the source repository URL.
pub fn commit_path(name: &str, repo: &Url, commit_hash: &str) -> PathBuf {
    let repo_dir_name = git_repo_dir_name(name, repo);
    git_checkouts_directory()
        .join(repo_dir_name)
        .join(commit_hash)
}

/// Returns `true` if the directory at `path` is a complete checkout.
fn is_complete_checkout(path: &Path) -> bool {
    path.join(INDEX_FILE_NAME).is_file()
}

/// The temporary directory in which this process prepares the checkout at `path`.
///
/// A checkout gets its final name only when it is complete, so an interrupted fetch or copy never
/// leaves a directory that looks like a checkout.
fn tmp_checkout_path(path: &Path) -> PathBuf {
    path.with_extension(format!(
        "{TMP_CHECKOUT_EXTENSION_PREFIX}{}",
        std::process::id()
    ))
}

const TMP_CHECKOUT_EXTENSION_PREFIX: &str = "tmp-";

/// Remove the temporary directories that interrupted fetches or copies of the checkout at `path`
/// left behind. Also remove the temporary directories for the other commits of the package that
/// are too old to be in use.
///
/// NOTE: This function assumes that the caller has the write lock of the checkout path, so that no
/// other process prepares this checkout at the same time.
fn remove_stale_tmp_checkouts(path: &Path) {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return;
    };
    let tmp_marker = format!(".{TMP_CHECKOUT_EXTENSION_PREFIX}");
    let prefix = format!("{name}{tmp_marker}");
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let entry_name = entry.file_name();
        let entry_name = entry_name.to_string_lossy();
        let is_stale = entry_name.starts_with(&prefix)
            || (entry_name.contains(&tmp_marker) && is_older_than(&entry, MAX_TMP_DIR_AGE));
        if is_stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Give the directory at `tmp_path`, a complete checkout, its final name `path`.
fn publish_checkout(tmp_path: &Path, path: &Path) -> Result<()> {
    // A directory at `path` is the rest of an interrupted checkout of an earlier version.
    if path.exists() {
        fs::remove_dir_all(path)?;
    }
    fs::rename(tmp_path, path)?;
    Ok(())
}

/// Give the package `name` a checkout of the pinned commit that is a copy of the checkout of
/// `sibling`, a package from the same repository at the same commit.
///
/// The copy needs no access to the remote. Does nothing if the checkout of `name` exists. On an
/// error there is no checkout of `name`, and [fetch] can get the commit from the remote.
pub(crate) fn checkout_from_sibling(name: &str, sibling: &str, pinned: &Pinned) -> Result<()> {
    let path = commit_path(name, &pinned.source.repo, &pinned.commit_hash);
    let sibling_path = commit_path(sibling, &pinned.source.repo, &pinned.commit_hash);
    // Co-ordinate access to the two git checkout directories using advisory file locks.
    let mut lock = forc_util::path_lock(&path)?;
    let _guard = lock.write()?;
    if is_complete_checkout(&path) {
        return Ok(());
    }
    let sibling_lock = forc_util::path_lock(&sibling_path)?;
    let _sibling_guard = sibling_lock.read()?;
    if !is_complete_checkout(&sibling_path) {
        bail!("no complete checkout at {}", sibling_path.display());
    }
    // Copy to a temporary directory first, so that an incomplete copy is never used as a checkout.
    remove_stale_tmp_checkouts(&path);
    let tmp_path = tmp_checkout_path(&path);
    let _cleanup_guard = scopeguard::guard(&tmp_path, |dir| {
        let _ = fs::remove_dir_all(dir);
    });
    copy_dir(&sibling_path, &tmp_path)?;
    publish_checkout(&tmp_path, &path)
}

/// Copy the directories, the files and the symbolic links of `from` into the new directory `to`.
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    for entry in walkdir::WalkDir::new(from) {
        let entry = entry?;
        let target = to.join(entry.path().strip_prefix(from)?);
        let file_type = entry.file_type();
        if file_type.is_dir() {
            fs::create_dir_all(&target)?;
        } else if file_type.is_symlink() {
            copy_symlink(entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    Ok(std::os::unix::fs::symlink(fs::read_link(from)?, to)?)
}

#[cfg(not(unix))]
fn copy_symlink(from: &Path, _to: &Path) -> Result<()> {
    bail!("cannot copy the symbolic link {}", from.display())
}

/// Fetch the repo at the given git package's URL and checkout the pinned commit.
///
/// Returns the location of the checked out commit.
///
/// NOTE: This function assumes that the caller has acquired an advisory lock to co-ordinate access
/// to the git repository checkout path.
pub fn fetch(fetch_id: u64, name: &str, pinned: &Pinned) -> Result<PathBuf> {
    let path = commit_path(name, &pinned.source.repo, &pinned.commit_hash);
    // The pinned commit is usually the tip of the reference, so fetch only the tip first. If the
    // reference has moved since it was pinned, the tip does not hold the pinned commit and we
    // fetch the full history instead.
    if is_single_tip(&pinned.source.reference) {
        match checkout_pinned(fetch_id, name, pinned, &path, true) {
            Ok(()) => return Ok(path),
            // The fetch gave the commit, so the full history cannot give a different result.
            Err(CheckoutError::Checkout(error)) => return Err(error),
            Err(CheckoutError::Fetch(_)) => {}
        }
    }
    match checkout_pinned(fetch_id, name, pinned, &path, false) {
        Ok(()) => Ok(path),
        Err(CheckoutError::Fetch(error) | CheckoutError::Checkout(error)) => Err(error),
    }
}

/// The step in which [checkout_pinned] failed.
enum CheckoutError {
    /// The fetch failed, or it did not give the pinned commit.
    Fetch(anyhow::Error),
    /// The repo holds the pinned commit, and the checkout to the local directory failed.
    Checkout(anyhow::Error),
}

/// Fetch the pinned source into a temporary repo and checkout the pinned commit to `path`.
fn checkout_pinned(
    fetch_id: u64,
    name: &str,
    pinned: &Pinned,
    path: &Path,
    shallow: bool,
) -> std::result::Result<(), CheckoutError> {
    let has_commit = std::cell::Cell::new(false);
    // Checkout the pinned hash to the path.
    with_tmp_git_repo(fetch_id, name, &pinned.source, shallow, |repo| {
        // Change HEAD to point to the pinned commit.
        let id = git2::Oid::from_str(&pinned.commit_hash)?;
        repo.find_commit(id)?;
        has_commit.set(true);
        repo.set_head_detached(id)?;

        // Check out to a temporary directory first, so that an interrupted checkout is never
        // used as a checkout. Note that we already check for an existing, cached checkout
        // directory for re-use prior to reaching the `fetch` function.
        remove_stale_tmp_checkouts(path);
        let tmp_path = tmp_checkout_path(path);
        let _cleanup_guard = scopeguard::guard(&tmp_path, |dir| {
            let _ = fs::remove_dir_all(dir);
        });
        fs::create_dir_all(&tmp_path)?;

        // Checkout HEAD to the temporary directory.
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force().target_dir(&tmp_path);
        repo.checkout_head(Some(&mut checkout))?;

        // Fetch HEAD time and create an index
        let current_head = repo.revparse_single("HEAD")?;
        let head_commit = current_head
            .as_commit()
            .ok_or_else(|| anyhow!("Cannot get commit from {}", current_head.id()))?;
        let head_time = head_commit.time().seconds();
        let source_index = SourceIndex::new(
            head_time,
            pinned.source.reference.clone(),
            pinned.commit_hash.clone(),
        );

        // Write the index file. It is the last file of the checkout.
        fs::write(
            tmp_path.join(INDEX_FILE_NAME),
            serde_json::to_string(&source_index)?,
        )?;
        publish_checkout(&tmp_path, path)
    })
    .map_err(|error| match has_commit.get() {
        true => CheckoutError::Checkout(anyhow!(
            "failed to check out {} to {}: {:#}",
            pinned,
            path.display(),
            error
        )),
        false => CheckoutError::Fetch(error),
    })
}

/// Search the local checkouts of the given package from the repository of the given source.
///
/// For a tag or a revision, this finds a checkout of that exact reference. For a branch, it finds
/// the checkout of the branch with the newest commit. If more checkouts match, the result is the
/// one with the newest commit.
///
/// Checkouts of other repositories never match, also when the name of their package or of their
/// reference is the same.
pub(crate) fn search_source_locally(
    name: &str,
    git_source: &Source,
) -> Result<Option<(PathBuf, String)>> {
    let is_match = |reference: &Reference| match (&git_source.reference, reference) {
        (Reference::Branch(wanted), Reference::Branch(found)) => wanted == found,
        (Reference::Tag(wanted), Reference::Tag(found)) => wanted == found,
        (Reference::Rev(wanted), Reference::Rev(found)) => wanted == found,
        _ => false,
    };
    let mut newest: Option<(PathBuf, HeadWithTime)> = None;
    for (checkout, index) in local_checkouts(name, &git_source.repo)? {
        let is_newer = newest
            .as_ref()
            .is_none_or(|(_, (_, time))| index.head_with_time.1 > *time);
        if is_match(&index.git_reference) && is_newer {
            newest = Some((checkout, index.head_with_time));
        }
    }
    Ok(newest.map(|(checkout, (commit_hash, _))| (checkout, commit_hash)))
}

/// The complete local checkouts of the given package from the given repository, each with its
/// index.
fn local_checkouts(name: &str, repo: &Url) -> Result<Vec<(PathBuf, SourceIndex)>> {
    let repo_dir = git_checkouts_directory().join(git_repo_dir_name(name, repo));
    let mut checkouts = vec![];
    if !repo_dir.is_dir() {
        return Ok(checkouts);
    }
    // Each directory in the `<name>-<repo_url_hash>` directory is the checkout of one commit.
    let mut commit_dirs = fs::read_dir(&repo_dir)?
        .map(|entry| Ok(entry?.path()))
        .collect::<Result<Vec<_>>>()?;
    // The order of `read_dir` depends on the platform.
    commit_dirs.sort();
    for commit_dir in commit_dirs {
        // A temporary directory of an interrupted fetch is not a checkout.
        if commit_dir.extension().is_some() {
            continue;
        }
        if let Ok(index_file) = fs::read_to_string(commit_dir.join(INDEX_FILE_NAME)) {
            let index = serde_json::from_str(&index_file)?;
            checkouts.push((commit_dir, index));
        }
    }
    Ok(checkouts)
}

#[test]
fn test_source_git_pinned_parsing() {
    let strings = [
        "git+https://github.com/foo/bar?branch=baz#64092602dd6158f3e41d775ed889389440a2cd86",
        "git+https://github.com/fuellabs/sway-lib-std?tag=v0.1.0#0000000000000000000000000000000000000000",
        "git+https://some-git-host.com/owner/repo?rev#FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF",
        "git+https://some-git-host.com/owner/repo?default-branch#AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ];

    let expected = [
        Pinned {
            source: Source {
                repo: Url::from_str("https://github.com/foo/bar").unwrap(),
                reference: Reference::Branch("baz".to_string()),
            },
            commit_hash: "64092602dd6158f3e41d775ed889389440a2cd86".to_string(),
        },
        Pinned {
            source: Source {
                repo: Url::from_str("https://github.com/fuellabs/sway-lib-std").unwrap(),
                reference: Reference::Tag("v0.1.0".to_string()),
            },
            commit_hash: "0000000000000000000000000000000000000000".to_string(),
        },
        Pinned {
            source: Source {
                repo: Url::from_str("https://some-git-host.com/owner/repo").unwrap(),
                reference: Reference::Rev("FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF".to_string()),
            },
            commit_hash: "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF".to_string(),
        },
        Pinned {
            source: Source {
                repo: Url::from_str("https://some-git-host.com/owner/repo").unwrap(),
                reference: Reference::DefaultBranch,
            },
            commit_hash: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        },
    ];

    for (&string, expected) in strings.iter().zip(&expected) {
        let parsed = Pinned::from_str(string).unwrap();
        assert_eq!(&parsed, expected);
        let serialized = expected.to_string();
        assert_eq!(&serialized, string);
    }
}

#[cfg(test)]
mod local_repo_tests {
    use super::*;

    const FILE_NAME: &str = "file.txt";

    /// A local repo with two commits on `master` and the tag `v1` on the newest commit.
    ///
    /// Returns the directory guard, the URL of the repo and the hashes of the two commits, oldest
    /// first.
    fn local_repo() -> (tempfile::TempDir, Url, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.set_head("refs/heads/master").unwrap();
        // The second commit is one minute newer than the first one.
        let now = git2::Signature::now("forc", "forc@example.com")
            .unwrap()
            .when();

        let commit = |content: &str, parents: &[&git2::Commit]| {
            let seconds = now.seconds() + 60 * parents.len() as i64;
            let time = git2::Time::new(seconds, now.offset_minutes());
            let signature = git2::Signature::new("forc", "forc@example.com", &time).unwrap();
            fs::write(dir.path().join(FILE_NAME), content).unwrap();
            let mut index = repo.index().unwrap();
            index.add_path(Path::new(FILE_NAME)).unwrap();
            index.write().unwrap();
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            repo.commit(
                Some("HEAD"),
                &signature,
                &signature,
                content,
                &tree,
                parents,
            )
            .unwrap()
        };
        let first = commit("first", &[]);
        let first_commit = repo.find_commit(first).unwrap();
        let second = commit("second", &[&first_commit]);
        let second_object = repo.find_object(second, None).unwrap();
        repo.tag_lightweight("v1", &second_object, false).unwrap();

        let url = Url::from_str(&format!("file://{}", dir.path().display())).unwrap();
        (dir, url, first.to_string(), second.to_string())
    }

    /// These tests write to the user `.forc` directory, so `HOME` must not change under them.
    fn lock_home_dir() -> std::sync::MutexGuard<'static, ()> {
        crate::source::HOME_DIR_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Removes the checkouts that a test made for the given package name, also when the test
    /// fails.
    struct RemoveCheckouts<'a>(&'a str, &'a Url);

    impl Drop for RemoveCheckouts<'_> {
        fn drop(&mut self) {
            let dir = git_checkouts_directory().join(git_repo_dir_name(self.0, self.1));
            let _ = fs::remove_dir_all(dir);
        }
    }

    fn tag_source(repo: &Url) -> Source {
        Source {
            repo: repo.clone(),
            reference: Reference::Tag("v1".to_string()),
        }
    }

    fn pin_ctx<'a>(name: &'a str, pinned: &Pinned, offline: bool) -> source::PinCtx<'a> {
        source::PinCtx {
            fetch_id: 4,
            path_root: source::PinnedId::new(name, &source::Pinned::Git(pinned.clone())),
            name,
            offline,
            ipfs_node: &source::IPFSNode::Local,
        }
    }

    #[test]
    fn pin_and_fetch_the_tip_of_a_tag() {
        let _home_lock = lock_home_dir();
        let name = "forc-pkg-test-git-tag-tip";
        let (_dir, repo, _first, second) = local_repo();
        let _remove_checkouts = RemoveCheckouts(name, &repo);

        let pinned = pin(1, name, tag_source(&repo)).unwrap();
        assert_eq!(pinned.commit_hash, second);

        let path = fetch(1, name, &pinned).unwrap();
        assert_eq!(fs::read_to_string(path.join(FILE_NAME)).unwrap(), "second");
        assert!(is_complete_checkout(&path));
        // The fetch leaves no temporary directory next to the checkout.
        let dirs: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(dirs, [path]);
    }

    #[test]
    fn old_temporary_repos_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let tmp_repo = dir.path().join("1-name-2");
        fs::create_dir_all(tmp_repo.join("objects")).unwrap();

        // A repo that is younger than the limit can be in use.
        remove_tmp_repos_older_than(dir.path(), MAX_TMP_DIR_AGE);
        assert!(tmp_repo.exists());

        remove_tmp_repos_older_than(dir.path(), std::time::Duration::ZERO);
        assert!(!tmp_repo.exists());
        // A directory that does not exist is not an error.
        remove_tmp_repos_older_than(&dir.path().join("none"), std::time::Duration::ZERO);
    }

    #[test]
    fn proxy_of_a_fetch_depends_on_the_scheme_of_the_repository() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |var: &str| {
                let value = pairs.iter().find(|(name, _)| *name == var);
                value.map(|(_, value)| value.to_string())
            }
        };
        let https_repo = "https://github.com/fuellabs/sway";
        let socks = "socks5://127.0.0.1:1080";
        let http = "http://proxy.example.com:8080";

        // The variable for `http` URLs has no effect on a fetch from an `https` URL.
        let vars = env(&[
            ("https_proxy", "http://proxy.example.com:8080"),
            ("http_proxy", "socks5://127.0.0.1:1080"),
        ]);
        assert_eq!(proxy_for(https_repo, None, vars).as_deref(), Some(http));
        assert_eq!(
            proxy_for("http://example.com/repo", None, vars).as_deref(),
            Some(socks)
        );
        // The upper-case name is used when the lower-case name is not set or is empty.
        let vars = env(&[
            ("https_proxy", " "),
            ("HTTPS_PROXY", "socks5://127.0.0.1:1080"),
        ]);
        assert_eq!(proxy_for(https_repo, None, vars).as_deref(), Some(socks));
        // The git configuration comes first, and an empty value there is no value.
        let vars = env(&[("https_proxy", "socks5://127.0.0.1:1080")]);
        let config = |value: &str| Some(value.to_string());
        assert_eq!(
            proxy_for(https_repo, config(http), vars).as_deref(),
            Some(http)
        );
        assert_eq!(
            proxy_for(https_repo, config(""), vars).as_deref(),
            Some(socks)
        );
        // No proxy is set, or the URL is not an HTTP URL.
        assert_eq!(proxy_for(https_repo, None, env(&[])), None);
        assert_eq!(proxy_for("file:///tmp/repo", config(http), vars), None);
        assert_eq!(
            proxy_for("git@github.com:fuellabs/sway.git", None, vars),
            None
        );

        assert!(is_http_proxy(http));
        assert!(is_http_proxy("HTTPS://user@proxy.example.com"));
        assert!(is_http_proxy("proxy.example.com:8080"));
        assert!(!is_http_proxy(socks));
        assert!(!is_http_proxy("socks5h://127.0.0.1:1080"));
    }

    #[test]
    fn local_search_gives_the_newest_checkout_of_a_branch() {
        let _home_lock = lock_home_dir();
        let name = "forc-pkg-test-git-newest";
        let (_dir, repo, first, second) = local_repo();
        let _remove_checkouts = RemoveCheckouts(name, &repo);
        let source = Source {
            repo: repo.clone(),
            reference: Reference::Branch("master".to_string()),
        };
        // Fetch the newest commit first, so that the order of the fetches is not the answer.
        for commit_hash in [&second, &first] {
            let pinned = Pinned {
                source: source.clone(),
                commit_hash: commit_hash.clone(),
            };
            fetch(6, name, &pinned).unwrap();
        }

        let (path, commit_hash) = search_source_locally(name, &source).unwrap().unwrap();
        assert_eq!(commit_hash, second);
        assert_eq!(path, commit_path(name, &repo, &second));
    }

    #[test]
    fn checkout_error_names_the_directory_and_does_not_start_a_second_fetch() {
        let _home_lock = lock_home_dir();
        let name = "forc-pkg-test-git-checkout-error";
        let (_dir, repo, _first, second) = local_repo();
        let _remove_checkouts = RemoveCheckouts(name, &repo);
        let pinned = Pinned {
            source: tag_source(&repo),
            commit_hash: second,
        };
        // A file where the directory of the package must be: the fetch gives the commit, and the
        // checkout cannot make its directory.
        let path = commit_path(name, &repo, &pinned.commit_hash);
        let package_dir = path.parent().unwrap();
        fs::create_dir_all(package_dir.parent().unwrap()).unwrap();
        fs::write(package_dir, "not a directory").unwrap();

        let Err(CheckoutError::Checkout(error)) = checkout_pinned(7, name, &pinned, &path, false)
        else {
            panic!("expected an error of the checkout step");
        };
        let message = error.to_string();
        assert!(message.contains("failed to check out"), "{message}");
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(fetch(7, name, &pinned).is_err());

        // A commit that the remote does not have is an error of the fetch step.
        fs::remove_file(package_dir).unwrap();
        let missing = Pinned {
            source: tag_source(&repo),
            commit_hash: "0".repeat(40),
        };
        let missing_path = commit_path(name, &repo, &missing.commit_hash);
        assert!(matches!(
            checkout_pinned(7, name, &missing, &missing_path, false),
            Err(CheckoutError::Fetch(_))
        ));
    }

    #[test]
    fn local_search_finds_only_the_checkouts_of_the_same_repository() {
        let _home_lock = lock_home_dir();
        let name = "forc-pkg-test-git-search";
        let (_dir, repo, _first, second) = local_repo();
        let _remove_checkouts = RemoveCheckouts(name, &repo);
        // A second repository with the same tag name, and a package with the same name.
        let (_other_dir, other_repo, _other_first, _other_second) = local_repo();
        let _remove_other_checkouts = RemoveCheckouts(name, &other_repo);
        // A package whose name starts with the name of the first package.
        let longer_name = "forc-pkg-test-git-search-helpers";
        let _remove_longer_checkouts = RemoveCheckouts(longer_name, &other_repo);

        // No checkout: the search gives no result, and no error.
        assert!(search_source_locally(name, &tag_source(&repo))
            .unwrap()
            .is_none());

        let pinned = pin(5, name, tag_source(&repo)).unwrap();
        let path = fetch(5, name, &pinned).unwrap();
        let other_pinned = pin(5, longer_name, tag_source(&other_repo)).unwrap();
        fetch(5, longer_name, &other_pinned).unwrap();

        let found = search_source_locally(name, &tag_source(&repo)).unwrap();
        assert_eq!(found, Some((path, second)));
        // The checkouts of the first repository are not checkouts of the second repository.
        assert!(search_source_locally(name, &tag_source(&other_repo))
            .unwrap()
            .is_none());
        // A branch with the name of the tag is a different reference.
        let branch_source = Source {
            repo: repo.clone(),
            reference: Reference::Branch("v1".to_string()),
        };
        assert!(search_source_locally(name, &branch_source)
            .unwrap()
            .is_none());
    }

    #[test]
    fn fetch_replaces_an_incomplete_checkout() {
        use source::Fetch;
        let _home_lock = lock_home_dir();
        let name = "forc-pkg-test-git-incomplete";
        let (_dir, repo, _first, second) = local_repo();
        let _remove_checkouts = RemoveCheckouts(name, &repo);
        write_pkg_manifest(&repo, name);
        let pinned = pin(4, name, tag_source(&repo)).unwrap();
        assert_ne!(pinned.commit_hash, second);

        // The rest of an interrupted checkout: a directory with a part of the files and no
        // index file, and a temporary directory of a different process.
        let path = commit_path(name, &repo, &pinned.commit_hash);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("partial.txt"), "partial").unwrap();
        let stale_tmp_path = path.with_extension("tmp-0");
        fs::create_dir_all(&stale_tmp_path).unwrap();
        assert!(!is_complete_checkout(&path));
        // The local search does not see it as a checkout.
        assert!(search_source_locally(name, &pinned.source)
            .unwrap()
            .is_none());

        // An offline build cannot repair it, and does not use it.
        let error = pinned
            .fetch(pin_ctx(name, &pinned, true), &path)
            .unwrap_err();
        assert!(error.to_string().contains("in offline mode"), "{error}");

        // An online build replaces it with the complete checkout.
        let manifest = pinned.fetch(pin_ctx(name, &pinned, false), &path).unwrap();
        assert_eq!(manifest.project.name, name);
        assert!(is_complete_checkout(&path));
        assert!(!path.join("partial.txt").exists());
        assert!(!stale_tmp_path.exists());
    }

    /// Add a commit with a package manifest for `name` to the repo, and move the tag `v1` to it.
    fn write_pkg_manifest(repo_url: &Url, name: &str) {
        let dir = PathBuf::from(repo_url.to_string().strip_prefix("file://").unwrap());
        let repo = git2::Repository::open(&dir).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("Forc.toml"),
            format!(
                "[project]\nauthors = [\"forc\"]\nentry = \"lib.sw\"\nlicense = \"Apache-2.0\"\n\
                 name = \"{name}\"\nimplicit-std = false\n"
            ),
        )
        .unwrap();
        fs::write(dir.join("src/lib.sw"), "library;\n").unwrap();
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = git2::Signature::now("forc", "forc@example.com").unwrap();
        let parent = repo.head().unwrap().peel_to_commit().unwrap();
        let commit = repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "pkg",
                &tree,
                &[&parent],
            )
            .unwrap();
        let object = repo.find_object(commit, None).unwrap();
        repo.tag_lightweight("v1", &object, true).unwrap();
    }

    #[test]
    fn pin_the_tip_of_a_branch_and_of_the_default_branch() {
        let _home_lock = lock_home_dir();
        let name = "forc-pkg-test-git-branch-tip";
        let (_dir, repo, _first, second) = local_repo();

        for reference in [
            Reference::Branch("master".to_string()),
            Reference::DefaultBranch,
        ] {
            let source = Source {
                repo: repo.clone(),
                reference,
            };
            assert_eq!(pin(2, name, source).unwrap().commit_hash, second);
        }
    }

    #[test]
    fn fetch_a_pinned_commit_that_is_not_the_tip() {
        let _home_lock = lock_home_dir();
        let name = "forc-pkg-test-git-not-tip";
        let (_dir, repo, first, _second) = local_repo();
        let _remove_checkouts = RemoveCheckouts(name, &repo);
        let pinned = Pinned {
            source: Source {
                repo: repo.clone(),
                reference: Reference::Branch("master".to_string()),
            },
            commit_hash: first,
        };

        let path = fetch(3, name, &pinned).unwrap();
        assert_eq!(fs::read_to_string(path.join(FILE_NAME)).unwrap(), "first");
    }
}
