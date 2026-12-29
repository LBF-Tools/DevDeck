//! File History: the commits that changed one file, newest first, above the diff of the selected
//! one, in an editor tab ("history:<path>").
//!
//! The tab's view (`App::view`) is that diff, a normal read-only one, so everything the diff
//! viewer does (inline view, collapsed regions, word wrap, copying, F7) works in it. The commit
//! list is kept beside it in `EditorTab::hist` and takes the top of the editor area:
//! `hist_layout` leaves the rest to the diff (`l.main_body`).
//!
//! `git log --follow` lists the commits, across renames. It is asked again for a longer list
//! rather than for a next page: `--skip` counts commits that `--follow` doesn't show, and a walk
//! resumed from the last commit misses the branches that commit isn't on.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_RIGHT};

use crate::app::*;
use crate::git::{self, Commit, FileChange, Group, Kind, RefKind};
use crate::history::compare_diff_args;
use crate::ui::Menu;
use crate::win::{self, contains, rect, rh, rw, xywh, Gfx, MenuItem, DT_LINE};

/// Commits listed at first; each "Load More" doubles them.
const PAGE: usize = 200;
/// How long the arrow keys rest on a commit before its diff is read (a held key passes many).
const KEY_DELAY_MS: u64 = 60;
/// The tree without files, which git knows without it being stored: the left side of the
/// uncommitted changes before the first commit.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

// Buttons (`Hit::HistBtn`).
/// Opens the history of the file in the active tab (in the tab strip of files and diffs).
pub const H_OPEN: u8 = 0;
pub const H_SEARCH: u8 = 1;
pub const H_CLEAR: u8 = 2;
pub const H_FILE: u8 = 3;
pub const H_MENU: u8 = 4;
pub const H_COMMIT: u8 = 5;
pub const H_VIEW: u8 = 6;
pub const H_UNCOMPARE: u8 = 7;

pub const I_HISTORY: char = '\u{E81C}';
const I_SEARCH: char = '\u{E721}';
const I_OPEN: char = '\u{E8E5}';
const I_MORE: char = '\u{E712}';

/// A row of the list: what a commit did to the file.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The hash is empty for the uncommitted changes (the first row, when there are some).
    pub commit: Commit,
    /// The file's path as of this commit, and before it when the commit renamed the file.
    pub path: String,
    pub orig: Option<String>,
    pub kind: Kind,
    /// Lines added and removed; None for a binary file, a merge or uncommitted changes.
    pub lines: Option<(u32, u32)>,
}

impl Entry {
    pub fn is_wt(&self) -> bool {
        self.commit.hash.is_empty()
    }

    fn change(&self) -> FileChange {
        FileChange { path: self.path.clone(), orig: self.orig.clone(), kind: self.kind, group: Group::Staged, xy: String::new() }
    }

    /// The commit and path the file's text is read from: a commit that deleted the file has the
    /// text in its parent.
    fn text_at(&self) -> Option<(String, String)> {
        if self.is_wt() {
            return None;
        }
        if self.kind == Kind::Deleted {
            return self.commit.parents.first().map(|p| (p.clone(), self.path.clone()));
        }
        Some((self.commit.hash.clone(), self.path.clone()))
    }
}

/// What a search of the history looks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Search {
    /// Commits by message, author, commit ID, branch or tag.
    Commits(String),
    /// Commits that added or removed the text (git's pickaxe, `-S`).
    Text(String),
}

/// What the selected commit is compared with, when not with its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Versus {
    Row(usize),
    WorkingTree,
}

/// The versions a diff shows, by commit hash ("" for the working tree).
type Shown = (String, Option<String>);

pub struct HistView {
    /// The file, as a path of the repository.
    pub path: String,
    pub entries: Vec<Entry>,
    pub sel: usize,
    pub vs: Option<Versus>,
    pub scroll: i32,
    /// The keyboard is in the list, not in the diff under it.
    pub list_focus: bool,
    pub search: Option<Search>,
    pub loading: bool,
    /// The list was cut at `limit`: older commits can be loaded.
    more: bool,
    limit: usize,
    error: Option<String>,
    /// `view_gen` of the load that fills the list.
    pub gen: u64,
    /// The branches and tags when the list was loaded (`App::refs_key`).
    refs: String,
    /// The file's uncommitted change, if any.
    wt: Option<FileChange>,
    /// The commit to select once the list is loaded.
    want: Option<String>,
    /// The commit the history starts from when it isn't HEAD's (a commit of another branch).
    rev: Option<String>,
    /// What the diff shows (or is loading).
    shown: Option<Shown>,
    /// The diff shown has to be read again when the list arrives, though it shows the same
    /// versions (the working tree's changes against a new HEAD).
    redo: bool,
    /// Generation of the last diff asked for: one passed by with the arrow keys isn't read.
    latest: Arc<AtomicU64>,
    /// The remote's web page (host name, URL), for "Open on GitHub".
    web: Option<Web>,
}

impl HistView {
    fn new(path: String, want: Option<String>) -> HistView {
        HistView {
            path,
            entries: Vec::new(),
            sel: 0,
            vs: None,
            scroll: 0,
            list_focus: true,
            search: None,
            loading: true,
            more: false,
            limit: PAGE,
            error: None,
            gen: 0,
            refs: String::new(),
            wt: None,
            want,
            rev: None,
            shown: None,
            redo: false,
            latest: Default::default(),
            web: None,
        }
    }

    fn position(&self, hash: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.commit.hash == hash)
    }

    /// The versions the selection asks the diff to show.
    fn wanted(&self) -> Option<Shown> {
        let e = self.entries.get(self.sel)?;
        let vs = match self.vs {
            Some(Versus::Row(j)) => Some(self.entries.get(j)?.commit.hash.clone()),
            Some(Versus::WorkingTree) => Some(String::new()),
            None => None,
        };
        Some((e.commit.hash.clone(), vs))
    }

    /// The diff shows the working tree, which changes without a new commit.
    fn shows_wt(&self) -> bool {
        self.wanted().is_some_and(|(a, b)| a.is_empty() || b.as_deref() == Some(""))
    }

    /// The two versions being compared: (older, newer), None being the working tree.
    fn compared(&self) -> Option<(&Entry, Option<&Entry>)> {
        let e = self.entries.get(self.sel)?;
        match self.vs? {
            Versus::WorkingTree => Some((e, None)),
            Versus::Row(j) => {
                let o = self.entries.get(j)?;
                let (old, new) = if j > self.sel { (o, e) } else { (e, o) };
                Some((old, Some(new).filter(|n| !n.is_wt())))
            }
        }
    }

    /// Replaces the listed commits, keeping the selected one selected (`want` goes first).
    fn set_entries(&mut self, commits: Vec<Entry>) {
        let hash_at = |i: usize| self.entries.get(i).map(|e| e.commit.hash.clone());
        let (sel, vs) = (hash_at(self.sel), match self.vs {
            Some(Versus::Row(j)) => hash_at(j),
            _ => None,
        });
        self.entries = commits;
        self.place_wt();
        let want = self.want.take().and_then(|h| self.position(&h));
        if want.is_some() {
            self.vs = None;
        }
        let kept = sel.and_then(|h| self.position(&h));
        self.sel = want.or(kept).unwrap_or(0);
        match self.vs {
            Some(Versus::Row(_)) => self.vs = vs.and_then(|h| self.position(&h)).filter(|_| kept.is_some()).map(Versus::Row),
            Some(Versus::WorkingTree) if kept.is_none() => self.vs = None,
            _ => {}
        }
    }

    /// Adds or removes the row of the uncommitted changes, following `wt`; the selection stays
    /// on its commit.
    fn place_wt(&mut self) {
        let has = self.entries.first().is_some_and(|e| e.is_wt());
        // it isn't a search result, nor part of another branch's history
        let c = self.wt.as_ref().filter(|_| self.search.is_none() && self.rev.is_none());
        match (has, c) {
            (true, None) => {
                self.entries.remove(0);
                self.vs = match self.vs {
                    Some(Versus::Row(0)) => None,
                    Some(Versus::Row(j)) => Some(Versus::Row(j - 1)),
                    v => v,
                };
                if self.sel == 0 {
                    self.vs = None;
                }
                self.sel = self.sel.saturating_sub(1);
            }
            (false, Some(c)) => {
                let commit = Commit { hash: String::new(), parents: Vec::new(), author: String::new(), email: String::new(), date: 0, message: "Uncommitted Changes".into(), refs: Vec::new() };
                let e = Entry { commit, path: c.path.clone(), orig: c.orig.clone(), kind: c.kind, lines: None };
                if !self.entries.is_empty() {
                    self.sel += 1;
                    if let Some(Versus::Row(j)) = &mut self.vs {
                        *j += 1;
                    }
                }
                self.entries.insert(0, e);
            }
            (true, Some(c)) => {
                self.entries[0].kind = c.kind;
                self.entries[0].orig = c.orig.clone();
            }
            (false, None) => {}
        }
    }

    /// The arguments of the git command that prints the diff of the selection. `on_disk`: the
    /// file is in the working tree; `head`: there is a commit.
    fn diff_args(&self, ctx: &str, on_disk: bool, head: bool) -> Option<Vec<String>> {
        let e = self.entries.get(self.sel)?;
        if let Some((old, new)) = self.compared() {
            let right = new.map(|n| n.commit.hash.as_str());
            let path = new.map_or(&self.path, |n| &n.path);
            let mut f = FileChange { orig: None, path: path.clone(), ..old.change() };
            if old.path != *path {
                // the file under two names: its two texts, since git pairs the names only when
                // the texts are alike enough
                let both = old.kind != Kind::Deleted && new.map_or(on_disk, |n| n.kind != Kind::Deleted);
                if both {
                    let mut a: Vec<String> = ["diff", "--no-color", "--no-ext-diff", ctx].iter().map(|s| s.to_string()).collect();
                    a.push(format!("{}:{}", old.commit.hash, old.path));
                    match right {
                        Some(r) => a.push(format!("{r}:{path}")),
                        None => a.extend(["--".to_string(), path.clone()]),
                    }
                    return Some(a);
                }
                f.orig = Some(old.path.clone());
            }
            return Some(compare_diff_args(ctx, &old.commit.hash, right, &f));
        }
        let f = e.change();
        if e.is_wt() {
            return Some(compare_diff_args(ctx, if head { "HEAD" } else { EMPTY_TREE }, None, &f));
        }
        Some(match e.commit.parents.first() {
            Some(p) => compare_diff_args(ctx, p, Some(&e.commit.hash), &f),
            None => ["--literal-pathspecs", "show", "--format=", "--no-color", "--no-ext-diff", ctx, &e.commit.hash, "--", &e.path].iter().map(|s| s.to_string()).collect(),
        })
    }

    /// "42 commits", "200+ commits", "3 matching commits".
    fn count_label(&self) -> String {
        let n = self.entries.iter().filter(|e| !e.is_wt()).count();
        format!("{n}{} {}commit{}", if self.more { "+" } else { "" }, if self.search.is_some() { "matching " } else { "" }, if n == 1 { "" } else { "s" })
    }

    /// Why the list is empty.
    fn empty_label(&self) -> String {
        match (&self.error, &self.search) {
            (Some(e), _) => e.clone(),
            (None, Some(Search::Commits(q))) => format!("No commit of this file has '{q}' in its message, author, ID, branches or tags."),
            (None, Some(Search::Text(q))) => format!("No commit added or removed '{q}' in this file."),
            (None, None) => "No commit has this file yet.".into(),
        }
    }
}

pub fn short(hash: &str) -> &str {
    &hash[..8.min(hash.len())]
}

// ---------------------------------------------------------------------- git

/// Marks the start of a commit in the log's output (right after a NUL, or at the start).
const LOG_FORMAT: &str = "--format=%x01%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%B";

/// Parses `git log -z --raw --numstat` of one file, in `LOG_FORMAT`:
///
/// ```text
/// \x01 <fields> \0 [\n :<modes> <blobs> <status> \0 <path> \0 [<new path> \0]
///                      <added> \t <removed> \t <path> \0 | <added> \t <removed> \t \0 <old> \0 <new> \0]
/// ```
///
/// `path` is the file's path in a commit without a diff (a merge).
pub fn parse_history(out: &str, path: &str) -> Vec<Entry> {
    let mut v: Vec<Entry> = Vec::new();
    let Some(out) = out.strip_prefix('\x01') else { return v };
    // a commit message can't have a NUL, so this only matches between commits
    for rec in out.split("\0\x01") {
        let (head, rest) = rec.split_once('\0').unwrap_or((rec, ""));
        // the message is the last field and may hold any character
        let Some(commit) = git::parse_log(&head.replace('\x1e', " ")).pop() else { continue };
        let t: Vec<&str> = rest.trim_start_matches('\n').split('\0').collect();
        // a merge has no diff: the file keeps the name it has in the commit listed after
        let last = v.last().map(|e| e.orig.clone().unwrap_or_else(|| e.path.clone())).unwrap_or_else(|| path.to_string());
        let mut e = Entry { commit, path: last, orig: None, kind: Kind::Modified, lines: None };
        if let Some(status) = t[0].strip_prefix(':').and_then(|r| r.rsplit(' ').next()) {
            let mut num = 2;
            let at = |i: usize| t.get(i).map(|s| s.to_string()).unwrap_or_default();
            e.path = at(1);
            e.kind = match status.chars().next() {
                Some('A') => Kind::Added,
                Some('D') => Kind::Deleted,
                Some('T') => Kind::TypeChanged,
                Some(c @ ('R' | 'C')) => {
                    e.orig = Some(at(1));
                    e.path = at(2);
                    num = 3;
                    if c == 'R' { Kind::Renamed } else { Kind::Copied }
                }
                _ => Kind::Modified,
            };
            let mut n = t.get(num).unwrap_or(&"").split('\t').map(|s| s.parse::<u32>().ok());
            // binary files have "-" instead of the numbers
            e.lines = n.next().flatten().zip(n.next().flatten());
        }
        v.push(e);
    }
    v
}

/// Whether a commit matches a search: `q` in its message, author, branches or tags (ignoring
/// case), or at the start of its ID.
fn matches(c: &Commit, q: &str) -> bool {
    let q = q.to_lowercase();
    let has = |s: &str| s.to_lowercase().contains(&q);
    has(&c.message) || has(&c.author) || has(&c.email) || c.refs.iter().any(|r| has(&r.name)) || (q.len() >= 4 && c.hash.starts_with(&q))
}

pub struct Query {
    pub path: String,
    pub follow: bool,
    pub limit: usize,
    pub search: Option<Search>,
    /// A commit that has to be in the history: when HEAD's doesn't have it, its own is read.
    pub want: Option<String>,
    pub rev: Option<String>,
}

#[derive(Default)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub more: bool,
    pub rev: Option<String>,
    pub web: Option<Web>,
}

/// The commits that changed a file, newest first.
pub fn load(root: &Path, q: &Query) -> Result<Page, String> {
    let mut rev = q.rev.clone();
    if let (Some(w), None) = (&q.want, &rev) {
        if !git::run(root, &["merge-base", "--is-ancestor", w, "HEAD"], None, true).ok() {
            rev = Some(w.clone());
        }
    }
    let n = format!("-n{}", q.limit + 1);
    let mut a = vec!["--literal-pathspecs", "-c", "log.follow=false", "log", "-z", LOG_FORMAT, "--decorate=full", "--raw", "--numstat"];
    if q.follow {
        a.push("--follow");
    }
    let pick;
    // git's own --grep hides the commits it leaves out from --follow, which then misses
    // renames: commits are searched in the whole list instead
    let commits = match &q.search {
        Some(Search::Commits(s)) => Some(s),
        Some(Search::Text(s)) => {
            pick = format!("-S{s}");
            a.extend(["-i", &pick]);
            None
        }
        None => None,
    };
    if commits.is_none() {
        a.push(&n);
    }
    a.extend([rev.as_deref().unwrap_or("HEAD"), "--", &q.path]);
    let o = git::run(root, &a, None, false);
    if !o.ok() {
        return Err(git::error_from(&o).message);
    }
    let mut entries = parse_history(&o.text(), &q.path);
    let mut more = false;
    match commits {
        Some(s) => entries.retain(|e| matches(&e.commit, s)),
        None => {
            more = entries.len() > q.limit;
            entries.truncate(q.limit);
        }
    }
    let web = web_of(&git::run(root, &["remote", "-v"], None, true).text());
    Ok(Page { entries, more, rev, web })
}

/// Puts the text `src` had in commit `rev` into the working tree file `dst`, the way a checkout
/// writes it (line endings, filters such as LFS). The index is left alone.
pub fn restore(root: &Path, rev: &str, src: &str, dst: &str) -> git::GitResult<String> {
    let file = root.join(dst);
    if std::fs::symlink_metadata(&file).is_ok_and(|m| !m.is_file()) {
        return Err(git::GitError::new(format!("'{dst}' is not a regular file.")));
    }
    let o = git::run(root, &["cat-file", "--filters", &format!("--path={dst}"), &format!("{rev}:{src}")], None, false);
    if !o.ok() {
        return Err(git::error_from(&o));
    }
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&file, &o.stdout).map_err(|e| git::GitError::new(format!("'{dst}' could not be written: {e}")))?;
    Ok(String::new())
}

/// The file `path` as it was in commit `rev`, in a read-only view.
fn load_revision(root: &Path, rev: &str, path: &str) -> MainView {
    let title = format!("{} ({})", short_name(path), short(rev));
    let o = git::run(root, &["show", &format!("{rev}:{path}")], None, false);
    if !o.ok() {
        return MainView::Message(title, git::error_from(&o).message);
    }
    if o.stdout.len() as u64 > crate::explorer::MAX_VIEW_BYTES {
        return MainView::Message(title, format!("The file is not displayed because it is too large ({:.1} MB).", o.stdout.len() as f64 / 1048576.0));
    }
    let Some((text, enc, _)) = crate::editor::decode(&o.stdout) else {
        return MainView::Message(title, "The file is not displayed because it is binary.".into());
    };
    let (lines, crlf) = crate::explorer::split_lines(&text);
    let ed = crate::editor::EditState::new(&lines, enc, crlf, false);
    // no path: it isn't the file on disk
    MainView::File(FileView { title, path: String::new(), lines, conflicts: Vec::new(), change: None, mtime: None, ed, nav: None })
}

/// A repository's web page on a host whose commit URLs are known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Web {
    pub host: &'static str,
    /// Commit URLs are this and the commit's hash.
    commit: String,
}

/// The web page of `origin` (else of the first remote) in the output of `git remote -v`.
pub fn web_of(remotes: &str) -> Option<Web> {
    let urls: Vec<(&str, &str)> = remotes.lines().filter_map(|l| l.split_once('\t')).map(|(n, u)| (n, u.rsplit_once(" (").map_or(u, |(u, _)| u))).collect();
    let url = urls.iter().find(|(n, _)| *n == "origin").or(urls.first())?.1.trim();
    // "https://user@host:port/path", "ssh://git@host/path" or "git@host:path"
    let (rest, sep) = match url.split_once("://") {
        Some((scheme, r)) if !scheme.eq_ignore_ascii_case("file") => (r, '/'),
        Some(_) => return None,
        None => (url, ':'),
    };
    let (host, path) = rest.split_once(sep)?;
    let host = host.rsplit('@').next()?.split(':').next()?.to_lowercase();
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    // it is opened in the browser: nothing but a plain host and path
    if path.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') || path.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"') {
        return None;
    }
    let (name, dir) = if host == "github.com" || host.starts_with("github.") {
        ("GitHub", "commit")
    } else if host == "gitlab.com" || host.starts_with("gitlab.") {
        ("GitLab", "-/commit")
    } else if host == "bitbucket.org" {
        ("Bitbucket", "commits")
    } else if host == "dev.azure.com" || host.ends_with(".visualstudio.com") {
        ("Azure DevOps", "commit")
    } else {
        return None;
    };
    Some(Web { host: name, commit: format!("https://{host}/{path}/{dir}/") })
}

// ---------------------------------------------------------------------- app

/// The parts of the editor area above the diff.
#[derive(Clone, Copy)]
struct Rects {
    /// The file's name and the buttons.
    head: RECT,
    list: RECT,
    /// The line about the selected commit, right above its diff.
    info: RECT,
}

impl App {
    /// The history the active tab shows, if it is one.
    pub fn hist(&self) -> Option<&HistView> {
        self.tabs.get(self.tab_active)?.hist.as_deref()
    }

    fn hist_mut(&mut self) -> Option<&mut HistView> {
        self.tabs.get_mut(self.tab_active)?.hist.as_deref_mut()
    }

    // ------------------------------------------------------------ opening

    /// Whether git has a history of `path` (of the repository): not of an untracked file.
    pub fn has_history(&self, path: &str) -> bool {
        self.status().is_some_and(|s| !s.files.iter().any(|f| f.kind == Kind::Untracked && f.path == path))
    }

    /// The "File History" item of a context menu, for `path` of the repository as of commit
    /// `at` (None: a file outside it, or no file).
    pub fn history_item(&self, m: &mut Menu, path: Option<String>, at: Option<String>) -> MenuItem {
        let path = path.filter(|p| self.has_history(p));
        m.it_if(&format!("File History\t{}", cmd_key(Cmd::FileHistory)), path.is_some(), move |a| {
            if let Some(p) = path {
                a.open_history(p, at);
            }
        })
    }

    /// The file the active tab shows (as a path of the repository) and the commit it is from.
    pub fn active_history_file(&self) -> Option<(String, Option<String>)> {
        let commit = |c: &CommitView| (c.stash.is_none() && c.compare.is_none()).then(|| c.commit.hash.clone());
        match &self.view {
            MainView::Commit(c) => return Some((c.files.get(c.sel?)?.path.clone(), commit(c))),
            MainView::Diff(DiffView { path, back: Some(b), .. }) => {
                if let MainView::Commit(c) = b.as_ref() {
                    return Some((path.clone(), commit(c)));
                }
            }
            _ => {}
        }
        let key = &self.tabs.get(self.tab_active)?.key;
        if let Some((rev, path)) = key.strip_prefix("rev:").and_then(|k| k.split_once(':')) {
            return Some((path.to_string(), Some(rev.to_string())));
        }
        Some((self.repo_path(&self.tab_path(self.tab_active)?)?, None))
    }

    /// Git: View File History: of the file selected in the list with the keyboard, else of the
    /// one in the active tab.
    pub fn file_history(&mut self) {
        let of_folder = |p: Option<String>| p.and_then(|p| self.repo_path(&p)).map(|p| (p, None));
        let side = self.st.sidebar_visible;
        let listed = match self.focus {
            Focus::Explorer if side => of_folder(self.ex.sel_index().and_then(|i| self.ex.rows.get(i)).filter(|r| !r.dir).map(|r| r.path.clone())),
            Focus::Search if side => of_folder(self.srch.sel.and_then(|i| self.search_row_file(i))),
            Focus::Changes if side => self.focus_row.and_then(|i| self.crows.get(i)).and_then(|r| if let CRow::File(f) = r { self.file(*f) } else { None }).map(|f| (f.path.clone(), None)),
            _ => None,
        };
        match listed.or_else(|| self.active_history_file()) {
            Some((p, _)) if !self.has_history(&p) => self.info(format!("'{}' has no history: it isn't committed yet.", short_name(&p))),
            Some((p, at)) => self.open_history(p, at),
            None => self.info("Open or select a file of the repository to view its history."),
        }
    }

    /// Opens the history of `path` (of the repository) in a tab, with commit `at` selected.
    pub fn open_history(&mut self, path: String, at: Option<String>) {
        if self.root().is_none() {
            return;
        }
        let name = short_name(&path).to_string();
        let open = self.open_tab_beside(format!("history:{path}"));
        self.focus = Focus::Main;
        unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(self.hwnd);
        }
        if open {
            let Some(h) = self.hist_mut() else { return };
            h.list_focus = true;
            if let Some(at) = at {
                match h.position(&at) {
                    Some(i) => self.hist_go(i, false, false),
                    // not listed: beyond the loaded commits, or on another branch
                    None => {
                        h.want = Some(at);
                        h.search = None;
                        self.hist_load();
                    }
                }
            }
            self.invalidate();
            return;
        }
        // results of what the tab showed before are stale
        self.view_gen += 1;
        self.mark_tab_gen(self.view_gen);
        self.view = MainView::Loading(name);
        if let Some(t) = self.tabs.get_mut(self.tab_active) {
            t.hist = Some(Box::new(HistView::new(path, at)));
        }
        self.hist_load();
        self.clamp_scroll(Area::Main);
        self.sync_term_focus();
        self.invalidate();
    }

    /// Opens `path` as it was in commit `rev`, read-only.
    pub fn open_revision(&mut self, rev: String, path: String) {
        let Some(root) = self.root() else { return };
        let open = self.open_tab_beside(format!("rev:{rev}:{path}"));
        self.focus = Focus::Main;
        self.invalidate();
        if open {
            return;
        }
        self.view_gen += 1;
        let gen = self.view_gen;
        self.mark_tab_gen(gen);
        self.view = MainView::Loading(path.clone());
        let (tx, hwnd) = (self.tx.clone(), self.hwnd as isize);
        std::thread::spawn(move || {
            let _ = tx.send(JobResult::View { gen, view: load_revision(&root, &rev, &path), keep_scroll: false });
            post(hwnd);
        });
    }

    // ------------------------------------------------------------ loading

    /// Changes when a branch or tag moves: the history is read again.
    fn refs_key(&self) -> String {
        let Some(r) = &self.repo else { return String::new() };
        let mut key = format!("{:?}", r.status.head);
        for f in &r.refs {
            key.push_str(&f.name);
            key.push_str(short(&f.sha));
        }
        key
    }

    /// The uncommitted change of `path`: the one that says most (a rename, an added file).
    fn hist_change(&self, path: &str) -> Option<FileChange> {
        let files = || self.status().into_iter().flat_map(|s| s.files.iter()).filter(|f| f.path == path && f.kind != Kind::Untracked);
        files().find(|f| f.orig.is_some()).or_else(|| files().find(|f| f.kind == Kind::Added)).or_else(|| files().next()).cloned()
    }

    /// Reads the list of the active tab's history.
    fn hist_load(&mut self) {
        let Some(root) = self.root() else { return };
        let (refs, follow) = (self.refs_key(), self.st.history_follow);
        let has_head = self.status().is_some_and(|s| s.head.is_some());
        let Some(change) = self.hist().map(|h| self.hist_change(&h.path)) else { return };
        self.view_gen += 1;
        let gen = self.view_gen;
        let Some(h) = self.hist_mut() else { return };
        h.gen = gen;
        h.loading = true;
        h.refs = refs;
        h.redo |= h.shows_wt();
        // a file renamed since the last commit has its history under the old name
        let path = change.as_ref().and_then(|c| c.orig.clone()).unwrap_or_else(|| h.path.clone());
        h.wt = change;
        let q = Query { path, follow, limit: h.limit, search: h.search.clone(), want: h.want.clone(), rev: h.rev.clone() };
        let (tx, hwnd) = (self.tx.clone(), self.hwnd as isize);
        std::thread::spawn(move || {
            let page = if has_head { load(&root, &q) } else { Ok(Page::default()) };
            let _ = tx.send(JobResult::History { gen, page });
            post(hwnd);
        });
        self.invalidate();
    }

    /// The list of tab `ti` of the current group was read.
    pub fn on_history(&mut self, ti: usize, page: Result<Page, String>) {
        let Some(h) = self.tabs.get_mut(ti).and_then(|t| t.hist.as_deref_mut()) else { return };
        h.loading = false;
        let searched = h.want.is_some();
        match page {
            Ok(p) => {
                (h.more, h.rev, h.web, h.error) = (p.more, p.rev, p.web, None);
                h.set_entries(p.entries);
            }
            Err(e) => {
                h.error = Some(e);
                h.more = false;
                h.want = None;
                h.set_entries(Vec::new());
            }
        }
        // a tab in the background reads its diff when it is shown (`hist_sync`)
        if ti == self.tab_active {
            if searched {
                self.hist_reveal();
            }
            self.hist_show();
        }
        self.invalidate();
    }

    /// Makes the diff follow the selection, unless it already shows it.
    fn hist_show(&mut self) {
        let Some(h) = self.hist_mut() else { return };
        let same = h.wanted() == h.shown;
        // nothing to show (no commits): the view says why
        if !same || h.wanted().is_none() || std::mem::take(&mut h.redo) {
            self.hist_diff(same, false);
        }
    }

    /// Reads the diff of the selection into the active tab. The one shown stays until then.
    fn hist_diff(&mut self, keep_scroll: bool, delay: bool) {
        let Some(root) = self.root() else { return };
        let (ctx, inline) = (self.diff_context(), self.st.inline_diff);
        let head = self.status().is_some_and(|s| s.head.is_some());
        self.view_gen += 1;
        let gen = self.view_gen;
        self.mark_tab_gen(gen);
        let Some(h) = self.hist_mut() else { return };
        h.redo = false;
        h.shown = h.wanted();
        let name = short_name(&h.path).to_string();
        let on_disk = root.join(&h.path).is_file();
        let Some(args) = h.diff_args(&ctx, on_disk, head) else {
            let msg = h.empty_label();
            self.view = MainView::Message(name, msg);
            return;
        };
        let change = h.entries[h.sel].change();
        let latest = h.latest.clone();
        latest.store(gen, Ordering::Relaxed);
        let (tx, hwnd) = (self.tx.clone(), self.hwnd as isize);
        std::thread::spawn(move || {
            if delay {
                std::thread::sleep(std::time::Duration::from_millis(KEY_DELAY_MS));
                if latest.load(Ordering::Relaxed) != gen {
                    return;
                }
            }
            let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let o = git::run(&root, &a, None, false);
            let mut view = if !o.ok() {
                MainView::Message(name, git::error_from(&o).message)
            } else if o.stdout.is_empty() {
                MainView::Message(name, "The file is the same in both versions.".into())
            } else {
                diff_view_from(&o.text(), &change, DiffKind::Commit, inline, &name)
            };
            // not a change of the Changes view: nothing to stage, and it doesn't follow the status
            if let MainView::Diff(d) = &mut view {
                d.change = None;
            }
            let _ = tx.send(JobResult::View { gen, view, keep_scroll });
            post(hwnd);
        });
        self.invalidate();
    }

    /// Shows the first change of the commit just opened, a third down the view, like F7.
    pub fn hist_first_change(&mut self) {
        if self.hist().is_none() {
            return;
        }
        self.hist_layout();
        self.wrap_update();
        let MainView::Diff(d) = &mut self.view else { return };
        let Some(row) = d.blocks.first().map(|b| b.first_row) else { return };
        d.nav = Some(row);
        let y = crate::wrap::vrow(self.wrap_map(), row) as i32 * self.line_h() - rh(&self.l.main_body) / 3;
        self.scroll[Area::Main as usize] = y.max(0);
        self.clamp_scroll(Area::Main);
    }

    /// Reads the diff again (a setting that changes how it is read was changed).
    pub fn hist_reload_diff(&mut self) {
        self.hist_diff(true, false);
    }

    /// Brings the active tab's history up to date: after a status refresh, and when the tab is
    /// shown again.
    pub fn hist_sync(&mut self) {
        let Some(h) = self.hist() else { return };
        let change = self.hist_change(&h.path);
        let moved = h.refs != self.refs_key();
        let renamed = h.wt.as_ref().and_then(|c| c.orig.as_ref()) != change.as_ref().and_then(|c| c.orig.as_ref());
        if moved || renamed {
            self.hist_load();
            return;
        }
        let Some(h) = self.hist_mut() else { return };
        if h.loading {
            return;
        }
        h.wt = change;
        h.place_wt();
        h.redo |= h.shows_wt();
        self.hist_show();
    }

    pub fn hist_more(&mut self) {
        if let Some(h) = self.hist_mut().filter(|h| h.more && !h.loading) {
            h.limit *= 2;
            self.hist_load();
        }
    }

    // ------------------------------------------------------------ actions

    /// Selects row `i`; `extend` compares it with the row selected before.
    pub fn hist_go(&mut self, i: usize, extend: bool, delay: bool) {
        let Some(h) = self.hist_mut() else { return };
        if i >= h.entries.len() {
            return;
        }
        h.list_focus = true;
        h.vs = match h.vs {
            _ if !extend => None,
            Some(Versus::Row(j)) => Some(Versus::Row(j)),
            _ => Some(Versus::Row(h.sel)),
        }
        .filter(|v| *v != Versus::Row(i));
        h.sel = i;
        let same = h.wanted() == h.shown;
        self.hist_reveal();
        if !same {
            self.hist_diff(false, delay);
        }
        self.focus = Focus::Main;
        self.invalidate();
    }

    /// Gives the keyboard to the list, or to the diff under it.
    pub fn hist_focus_list(&mut self, list: bool) {
        if let Some(h) = self.hist_mut() {
            h.list_focus = list;
            self.focus = Focus::Main;
        }
    }

    fn hist_versus(&mut self, i: usize, vs: Option<Versus>) {
        if let Some(h) = self.hist_mut() {
            h.sel = i;
            h.vs = vs;
            self.hist_show();
            self.invalidate();
        }
    }

    fn hist_set_search(&mut self, s: Option<Search>) {
        let Some(h) = self.hist_mut() else { return };
        if h.search == s {
            return;
        }
        // back in the whole history, the commit found stays selected
        if s.is_none() {
            h.want = h.entries.get(h.sel).filter(|e| !e.is_wt()).map(|e| e.commit.hash.clone());
        }
        h.search = s;
        h.limit = PAGE;
        h.scroll = 0;
        self.hist_load();
    }

    fn hist_search(&mut self, text: bool) {
        let Some(h) = self.hist() else { return };
        let key = self.tabs[self.tab_active].key.clone();
        let cur = match &h.search {
            Some(Search::Commits(s)) if !text => s.clone(),
            Some(Search::Text(s)) if text => s.clone(),
            _ => String::new(),
        };
        let prompt = if text { "Find the commits that added or removed this text in the file" } else { "Search the file's commits by message, author, commit ID, branch or tag" };
        self.input(prompt, &cur, move |a, q| {
            // the tab it was asked for, if it is still the one shown
            if a.tabs.get(a.tab_active).is_some_and(|t| t.key == key) {
                let q = if text { q } else { q.trim().to_string() };
                a.hist_set_search((!q.is_empty()).then(|| if text { Search::Text(q) } else { Search::Commits(q) }));
            }
        });
    }

    /// Opens the whole commit of row `i` (the changes of the file, for the uncommitted ones).
    pub fn hist_open_commit(&mut self, i: usize) {
        let Some(h) = self.hist() else { return };
        let Some(e) = h.entries.get(i) else { return };
        if e.is_wt() {
            let path = h.path.clone();
            let f = self.status().and_then(|s| [Group::Merge, Group::Changes, Group::Staged].iter().find_map(|g| s.files.iter().find(|f| f.group == *g && f.path == path).cloned()));
            if let Some(f) = f {
                self.open_change(f, true);
            }
        } else {
            self.open_commit(e.commit.clone(), None, true);
        }
    }

    fn hist_open_file(&mut self) {
        let (Some(root), Some(p)) = (self.root(), self.hist().map(|h| h.path.clone())) else { return };
        if root.join(&p).is_file() {
            self.open_file_viewer(self.folder_path(&p), true);
            self.focus = Focus::Main;
        } else {
            self.info(format!("'{p}' is no longer in the working tree. Its text is in the commits: use View File."));
        }
    }

    fn hist_view_file(&mut self, i: usize) {
        match self.hist().and_then(|h| h.entries.get(i)).map(|e| e.text_at()) {
            Some(Some((rev, path))) => self.open_revision(rev, path),
            Some(None) => self.hist_open_file(),
            None => {}
        }
    }

    fn hist_restore(&mut self, i: usize) {
        let Some(h) = self.hist() else { return };
        let Some((rev, src)) = h.entries.get(i).and_then(|e| e.text_at()) else { return };
        let dst = h.path.clone();
        let lost = if self.hist_change(&dst).is_some() || !self.has_history(&dst) { " Its uncommitted changes are lost." } else { "" };
        let msg = format!("Do you want to replace '{}' with its version of commit {}?", short_name(&dst), short(&rev));
        self.confirm(&msg, &format!("The file in the working tree is replaced.{lost} Nothing is staged or committed."), &["Restore"], move |a, _| {
            a.op("Restore File", move |root| restore(root, &rev, &src, &dst), None, None);
        });
    }

    pub fn hist_button(&mut self, b: u8) {
        let sel = self.hist().map_or(0, |h| h.sel);
        match b {
            H_OPEN => {
                if let Some((p, at)) = self.active_history_file() {
                    self.open_history(p, at);
                }
            }
            H_SEARCH => self.hist_search(false),
            H_CLEAR => self.hist_set_search(None),
            H_FILE => self.hist_open_file(),
            H_COMMIT => self.hist_open_commit(sel),
            H_VIEW => self.hist_view_file(sel),
            H_UNCOMPARE => self.hist_versus(sel, None),
            H_MENU => {
                let mut m = Menu::new();
                let items = vec![
                    m.it("Search Commits...\tCtrl+F", |a| a.hist_search(false)),
                    m.it("Search Changed Text...", |a| a.hist_search(true)),
                    MenuItem::Sep,
                    m.check("Follow Renames", self.st.history_follow, |a| {
                        a.st.history_follow = !a.st.history_follow;
                        a.st.save();
                        // the histories in other tabs too, when they are shown
                        a.each_group(|a| {
                            for h in a.tabs.iter_mut().filter_map(|t| t.hist.as_deref_mut()) {
                                h.refs.clear();
                            }
                            a.hist_sync();
                        });
                    }),
                ];
                let (x, y) = self.mouse;
                self.show_menu(x, y + self.s(12), items, m);
            }
            _ => {}
        }
    }

    /// Context menu of row `i`.
    pub fn hist_menu(&self, i: usize, m: &mut Menu) -> Vec<MenuItem> {
        let Some(h) = self.hist() else { return Vec::new() };
        let Some(e) = h.entries.get(i) else { return Vec::new() };
        let with_sel = |m: &mut Menu| {
            let s = h.entries.get(h.sel).filter(|_| h.sel != i)?;
            let name = if s.is_wt() { "Uncommitted Changes".to_string() } else { short(&s.commit.hash).to_string() };
            Some(m.it(&format!("Compare with {name}\tCtrl+Click"), move |a| {
                let sel = a.hist().map_or(0, |h| h.sel);
                a.hist_versus(sel, Some(Versus::Row(i)));
            }))
        };
        if e.is_wt() {
            let mut v = vec![m.it("Open Changes\tEnter", move |a| a.hist_open_commit(i)), m.it("Open File", |a| a.hist_open_file())];
            if let Some(c) = with_sel(m) {
                v.extend([MenuItem::Sep, c]);
            }
            return v;
        }
        let mut v = vec![m.it("Open Commit\tEnter", move |a| a.hist_open_commit(i)), m.it_if("View File at This Commit", e.text_at().is_some(), move |a| a.hist_view_file(i)), MenuItem::Sep];
        v.extend(with_sel(m));
        v.push(m.it("Compare with Working Tree", move |a| a.hist_versus(i, Some(Versus::WorkingTree))));
        v.push(MenuItem::Sep);
        v.push(m.it_if("Restore This Version...", e.text_at().is_some(), move |a| a.hist_restore(i)));
        v.push(MenuItem::Sep);
        let (id, msg) = (e.commit.hash.clone(), e.commit.message.clone());
        if let Some(w) = &h.web {
            let url = format!("{}{id}", w.commit);
            v.push(m.it(&format!("Open on {}", w.host), move |_| win::shell_open(&url)));
        }
        v.push(m.it("Copy Commit ID\tCtrl+C", move |a| win::set_clipboard(a.hwnd, &id)));
        v.push(m.it("Copy Commit Message", move |a| win::set_clipboard(a.hwnd, &msg)));
        v
    }

    // ------------------------------------------------------------ input

    /// Keys of the list (and the ones that go between it and its diff); false for the others.
    pub fn hist_key(&mut self, vk: u16, ctrl: bool, shift: bool, alt: bool) -> bool {
        if self.focus != Focus::Main || self.in_other_group() || alt {
            return false;
        }
        let page = self.hist_rects().map_or(1, |r| (rh(&r.list) / self.s(22) - 1).max(1) as usize);
        let Some(h) = self.hist_mut() else { return false };
        // Ctrl+F (diffs have no find widget), and / like in a pager
        if vk == 0x46 && ctrl && !shift || vk == 0xBF && !ctrl && !shift {
            win::drop_char(self.hwnd);
            self.hist_search(false);
            return true;
        }
        if !h.list_focus {
            if vk == 0x09 && shift && !ctrl {
                h.list_focus = true;
                self.invalidate();
                return true;
            }
            return false;
        }
        let (sel, n) = (h.sel, h.entries.len());
        match (vk, ctrl) {
            (0x09, false) if !shift => h.list_focus = false,
            (0x1B, false) if h.vs.is_some() => self.hist_versus(sel, None),
            (0x1B, false) if h.search.is_some() => self.hist_set_search(None),
            (0x0D, false) => self.hist_open_commit(sel),
            (0x43 | 0x2D, true) if !shift => {
                if let Some(e) = h.entries.get(sel).filter(|e| !e.is_wt()) {
                    let id = e.commit.hash.clone();
                    win::set_clipboard(self.hwnd, &id);
                }
            }
            (0x21 | 0x22 | 0x23 | 0x24 | 0x26 | 0x28, false) => {
                let last = n.saturating_sub(1);
                let to = match vk {
                    0x21 => sel.saturating_sub(page),
                    0x22 => (sel + page).min(last),
                    0x23 => last,
                    0x24 => 0,
                    0x26 => sel.saturating_sub(1),
                    _ => (sel + 1).min(last),
                };
                if to != sel {
                    self.hist_go(to, shift, true);
                }
                if to + 5 >= n {
                    self.hist_more();
                }
            }
            _ => return false,
        }
        self.invalidate();
        true
    }

    /// The wheel over the list; false when it is elsewhere.
    pub fn hist_wheel(&mut self, x: i32, y: i32, delta: i32) -> bool {
        let Some(r) = self.hist_rects().filter(|_| self.overlay.is_none()) else { return false };
        if contains(&r.list, x, y) {
            let row = self.s(22);
            let notch = win::wheel_scroll_lines().map_or((rh(&r.list) - row).max(row), |n| n * row);
            self.hist_scroll_to(|s| s - (delta as f32 / 120.0 * notch as f32) as i32);
            self.hover_stale = true;
            return true;
        }
        contains(&r.head, x, y) || contains(&r.info, x, y)
    }

    /// Dragging the list's scroll bar thumb, which was grabbed at `start` with the list
    /// scrolled to `orig`.
    pub fn hist_drag_thumb(&mut self, start: i32, orig: i32, y: i32) {
        let Some((track, th, max)) = self.hist_thumb() else { return };
        let ratio = max as f32 / (rh(&track) - th).max(1) as f32;
        self.hist_scroll_to(|_| orig + ((y - start) as f32 * ratio) as i32);
    }

    fn hist_scroll_to(&mut self, f: impl Fn(i32) -> i32) {
        let Some(r) = self.hist_rects() else { return };
        let (row, view) = (self.s(22), rh(&r.list));
        let Some(h) = self.hist_mut() else { return };
        let content = (h.entries.len() as i32 + h.more as i32) * row;
        h.scroll = f(h.scroll).clamp(0, (content - view).max(0));
        if h.more && h.scroll + view >= content - row * 5 {
            self.hist_more();
        }
        self.invalidate();
    }

    /// Scrolls the selected row into view.
    fn hist_reveal(&mut self) {
        let (Some(r), Some(h)) = (self.hist_rects(), self.hist()) else { return };
        let top = h.sel as i32 * self.s(22);
        let (bottom, view) = (top + self.s(22), rh(&r.list));
        self.hist_scroll_to(|s| s.min(top).max(bottom - view));
    }

    // ------------------------------------------------------------ layout and painting

    fn hist_rects(&self) -> Option<Rects> {
        self.hist()?;
        let m = self.l.main;
        if rh(&m) <= 0 {
            return None;
        }
        let (hh, ih, row) = (self.s(34), self.s(28), self.s(22));
        let room = (rh(&m) - hh - ih).max(0);
        // the diff keeps some lines in view
        let max = (room - self.s(120)).max(row * 2).min(room);
        let lh = self.s(self.st.history_h).clamp((row * 3).min(max), max);
        let (y1, y2) = (m.top + hh, m.top + hh + lh);
        Some(Rects { head: rect(m.left, m.top, m.right, y1.min(m.bottom)), list: rect(m.left, y1, m.right, y2), info: rect(m.left, y2, m.right, (y2 + ih).min(m.bottom)) })
    }

    /// The height of the list, for dragging the line under it.
    pub fn hist_list_h(&self) -> i32 {
        self.hist_rects().map_or(0, |r| rh(&r.list))
    }

    /// Gives the active view the editor area, or what the commit list leaves of it.
    pub fn hist_layout(&mut self) {
        self.l.main_body = self.l.main;
        if let Some(r) = self.hist_rects() {
            self.l.main_body.top = r.info.bottom;
        }
    }

    /// The list's scroll bar: its track, the thumb's height and the farthest scroll position.
    fn hist_thumb(&self) -> Option<(RECT, i32, i32)> {
        let (r, h) = (self.hist_rects()?.list, self.hist()?);
        let content = (h.entries.len() as i32 + h.more as i32) * self.s(22);
        let view = rh(&r);
        if content <= view || view <= 0 {
            return None;
        }
        let th = ((view as f32 * view as f32 / content as f32) as i32).max(self.s(20)).min(view);
        Some((rect(r.right - self.s(10), r.top, r.right, r.bottom), th, content - view))
    }

    /// Paints the commit list and the lines around it.
    pub fn paint_hist(&mut self, g: &Gfx) {
        let Some(r) = self.hist_rects() else { return };
        // keeps the scroll position valid after the list or the window changed
        if let Some(h) = self.hist() {
            let max = ((h.entries.len() as i32 + h.more as i32) * self.s(22) - rh(&r.list)).max(0);
            if let Some(h) = self.hist_mut() {
                h.scroll = h.scroll.clamp(0, max);
            }
        }
        let thumb = self.hist_thumb();
        // out of the tab while painting, so the painting helpers can use `self`
        let i = self.tab_active;
        let Some(h) = self.tabs.get_mut(i).and_then(|t| t.hist.take()) else { return };
        self.hits.push((rect(r.head.left, r.head.top, r.info.right, r.info.bottom), Hit::HistPane));
        self.paint_hist_head(g, &h, r.head);
        let saved = g.clip(&r.list);
        let m = self.hits.len();
        self.paint_hist_list(g, &h, r.list);
        self.clip_hits(m, r.list);
        g.unclip(saved);
        if let Some((track, th, max)) = thumb {
            let y = track.top + ((rh(&track) - th) as f32 * h.scroll as f32 / max as f32) as i32;
            let t = rect(track.left, y, track.right, y + th);
            let hot = self.hover == Hit::HistThumb || matches!(self.drag, Some(Drag::HistThumb(..)));
            g.fill(&t, if hot { self.t.scroll_thumb_hover } else { self.t.scroll_thumb });
            self.hits.push((t, Hit::HistThumb));
        }
        self.paint_hist_info(g, &h, r.info);
        let b = r.list.bottom;
        self.hits.push((rect(r.list.left, b - self.s(2), r.list.right, b + self.s(3)), Hit::Sash(Sash::History)));
        self.tabs[i].hist = Some(h);
    }

    fn paint_hist_head(&mut self, g: &Gfx, h: &HistView, r: RECT) {
        let (y, hh, bs) = (r.top, rh(&r), self.s(24));
        g.hline(r.left, r.right, r.bottom - 1, self.t.border);
        let by = y + (hh - bs) / 2;
        let mut right = r.right - self.s(10);
        for (glyph, b) in [(I_MORE, H_MENU), (I_OPEN, H_FILE), (I_SEARCH, H_SEARCH)] {
            self.icon_button(g, xywh(right - bs, by, bs, bs), glyph, Hit::HistBtn(b), true);
            right -= bs + self.s(2);
        }
        right -= self.s(6);
        // the search, as a chip that clears it
        if let Some(s) = &h.search {
            let label = match s {
                Search::Commits(q) => format!("\u{201C}{q}\u{201D}  \u{2715}"),
                Search::Text(q) => format!("changed text \u{201C}{q}\u{201D}  \u{2715}"),
            };
            let w = (g.text_w(&label, self.fonts.small) + self.s(20)).min((right - r.left) / 2);
            let c = rect(right - w, y + self.s(7), right, r.bottom - self.s(7));
            let hit = Hit::HistBtn(H_CLEAR);
            g.round_rect(&c, self.s(14), if self.hover == hit { self.t.accent_hover } else { self.t.accent }, None);
            g.text_in(&rect(c.left + self.s(10), c.top, c.right - self.s(8), c.bottom), &label, self.fonts.small, self.t.accent_fg, DT_LINE);
            self.hits.push((c, hit));
            right = c.left - self.s(8);
        }
        let mut x = r.left + self.s(12);
        g.icon(&xywh(x, y, self.s(16), hh), I_HISTORY, self.fonts.icon_small, self.t.fg_dim);
        x += self.s(24);
        let mut put = |s: &str, font, color| {
            if x < right {
                g.text_in(&rect(x, y, right, y + hh), s, font, color, DT_LINE);
            }
            x += g.text_w(s, font) + self.s(8);
        };
        put(short_name(&h.path), self.fonts.ui_bold, self.t.fg_strong);
        let mut rest = h.path.rsplit_once('/').map(|(d, _)| format!("{d}  \u{2022}  ")).unwrap_or_default();
        rest += &if h.loading && h.entries.is_empty() { "Loading...".to_string() } else { h.count_label() };
        if let Some(rev) = &h.rev {
            rest += &format!("  \u{2022}  as of {}, which isn't on the current branch", short(rev));
        }
        put(&rest, self.fonts.small, self.t.fg_dim);
    }

    fn paint_hist_list(&mut self, g: &Gfx, h: &HistView, r: RECT) {
        let row = self.s(22);
        let line = |i: usize| {
            let y = r.top + i as i32 * row - h.scroll;
            rect(r.left, y, r.right, y + row)
        };
        let focused = self.main_has_focus() && self.focus == Focus::Main && h.list_focus;
        let branch = self.status().and_then(|s| s.branch.clone());
        // columns from the right: the narrower the view, the fewer
        let w = rw(&r);
        let wide = |min: i32, col: i32| if w >= self.s(min) { self.s(col) } else { 0 };
        let (id_w, age_w, author_w, stat_w) = (wide(760, 76), self.s(92), wide(560, 150), wide(420, 96));
        let first = (h.scroll / row).max(0) as usize;
        let n = (rh(&r) / row + 2) as usize;
        for (i, e) in h.entries.iter().enumerate().skip(first).take(n) {
            let rr = line(i);
            let (y, b) = (rr.top, rr.bottom);
            let hit = Hit::HistRow(i);
            let selected = h.sel == i || h.vs == Some(Versus::Row(i));
            self.row_bg(g, &rr, selected, h.sel == i && h.vs.is_some(), self.hover == hit, focused);
            self.hits.push((rr, hit));
            let mut right = rr.right - self.s(18);
            if !e.is_wt() {
                let c = &e.commit;
                if id_w > 0 {
                    g.text_in(&rect(right - id_w, y, right, b), short(&c.hash), self.fonts.mono_small, self.t.fg_dim, DT_LINE | DT_RIGHT);
                }
                right -= id_w;
                g.text_in(&rect(right - age_w, y, right, b), &win::fmt_age(c.date), self.fonts.small, self.t.fg_dim, DT_LINE | DT_RIGHT);
                right -= age_w;
                if author_w > 0 {
                    g.text_in(&rect(right - author_w + self.s(16), y, right, b), &c.author, self.fonts.small, self.t.fg_dim, DT_LINE);
                }
                right -= author_w;
                if let (Some((add, del)), true) = (e.lines, stat_w > 0) {
                    let half = stat_w / 2;
                    if add > 0 {
                        g.text_in(&rect(right - stat_w, y, right - half, b), &format!("+{add}"), self.fonts.small, self.t.git_added, DT_LINE | DT_RIGHT);
                    }
                    if del > 0 {
                        g.text_in(&rect(right - half, y, right, b), &format!("\u{2212}{del}"), self.fonts.small, self.t.git_deleted, DT_LINE | DT_RIGHT);
                    }
                }
                right -= stat_w;
            }
            let letter = e.change().letter();
            g.text_in(&xywh(rr.left + self.s(12), y, self.s(16), row), &letter.to_string(), self.fonts.small, self.kind_color(e.kind), DT_LINE | DT_CENTER);
            let x = rr.left + self.s(36);
            // branches and tags, right aligned like the Graph's
            for d in e.commit.refs.iter().rev() {
                let (bg, fg) = match d.kind {
                    RefKind::Head if Some(&d.name) == branch.as_ref() => (self.t.ref_color, self.t.label_fg),
                    RefKind::Remote => (self.t.remote_color, self.t.label_fg),
                    _ => (self.t.badge_bg, self.t.badge_fg),
                };
                let tw = g.text_w(&d.name, self.fonts.cap).min(self.s(120));
                let c = rect(right - tw - self.s(12), y + self.s(3), right, b - self.s(3));
                if c.left < x + self.s(160) {
                    break;
                }
                g.round_rect(&c, self.s(14), bg, None);
                g.text_in(&rect(c.left + self.s(6), c.top, c.right - self.s(5), c.bottom), &d.name, self.fonts.cap, fg, DT_LINE);
                right = c.left - self.s(4);
            }
            right -= self.s(6);
            let font = if e.is_wt() { self.fonts.ui_italic } else { self.fonts.ui };
            let subject = e.commit.subject();
            g.text_in(&rect(x, y, right, b), subject, font, self.t.fg, DT_LINE);
            if let Some(o) = &e.orig {
                let x = x + g.text_w(subject, font) + self.s(8);
                if x < right {
                    g.text_in(&rect(x, y, right, b), &format!("\u{2190} {o}"), self.fonts.small, self.t.fg_dim, DT_LINE);
                }
            }
        }
        if h.more {
            let rr = line(h.entries.len());
            if rr.top < r.bottom {
                if self.hover == Hit::HistMore {
                    g.fill(&rr, self.t.hover);
                }
                g.text_in(&rect(rr.left + self.s(36), rr.top, rr.right, rr.bottom), if h.loading { "Loading..." } else { "Load More..." }, self.fonts.ui, self.t.link, DT_LINE);
                self.hits.push((rr, Hit::HistMore));
            }
        }
    }

    fn paint_hist_info(&mut self, g: &Gfx, h: &HistView, r: RECT) {
        g.fill(&r, self.t.sidebar);
        g.hline(r.left, r.right, r.top, self.t.border);
        g.hline(r.left, r.right, r.bottom - 1, self.t.border);
        let Some(e) = h.entries.get(h.sel) else { return };
        let named = |e: &Entry| format!("{} ({})", short(&e.commit.hash), win::fmt_date(e.commit.date));
        let (text, buttons): (String, &[(&str, u8)]) = if let Some((old, new)) = h.compared() {
            (format!("Comparing {}  \u{2194}  {}", named(old), new.map_or_else(|| "working tree".into(), named)), &[("End Comparison", H_UNCOMPARE)])
        } else if e.is_wt() {
            ("Uncommitted changes, compared with the last commit".into(), &[("Open Changes", H_COMMIT), ("Open File", H_FILE)])
        } else {
            let c = &e.commit;
            let mut s = format!("{}  \u{2022}  {}  \u{2022}  {}", short(&c.hash), c.author, win::fmt_date(c.date));
            if let Some(o) = &e.orig {
                s += &format!("  \u{2022}  renamed from {o}");
            } else if e.path != h.path {
                s += &format!("  \u{2022}  as {}", e.path);
            }
            (s, &[("Open Commit", H_COMMIT), ("View File", H_VIEW)])
        };
        let mut right = r.right - self.s(10);
        for (label, b) in buttons {
            right = self.text_button(g, right, r.top + self.s(4), rh(&r) - self.s(8), label, Hit::HistBtn(*b)) - self.s(2);
        }
        g.text_in(&rect(r.left + self.s(12), r.top, right - self.s(8), r.bottom), &text, self.fonts.small, self.t.fg_dim, DT_LINE);
    }

    pub fn hist_tooltip(&self, h: Hit) -> Option<String> {
        Some(match h {
            Hit::HistRow(i) => {
                let e = self.hist()?.entries.get(i)?;
                if e.is_wt() {
                    return Some("Changes of the file that aren't committed".into());
                }
                let c = &e.commit;
                let msg: Vec<&str> = c.message.trim_end().lines().take(12).collect();
                let mut s = format!("{}\n\n{} <{}>\n{} ({})  \u{2022}  {}", msg.join("\n"), c.author, c.email, win::fmt_date(c.date), win::fmt_age(c.date), &c.hash[..10.min(c.hash.len())]);
                s += &format!("\n{} \u{2022} {}", e.path, e.change().tooltip().trim_start_matches("Index "));
                if let Some(o) = &e.orig {
                    s += &format!(" from {o}");
                }
                if !c.refs.is_empty() {
                    s += &format!("\n{}", c.refs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", "));
                }
                s
            }
            Hit::HistMore => "Load More Commits".into(),
            Hit::HistBtn(b) => match b {
                H_OPEN => format!("File History ({})", cmd_key(Cmd::FileHistory)),
                H_SEARCH => "Search Commits (Ctrl+F)".into(),
                H_CLEAR => "Clear Search (Escape)".into(),
                H_FILE => "Open File".into(),
                H_MENU => "More Actions...".into(),
                H_COMMIT if self.hist().and_then(|h| h.entries.get(h.sel)).is_some_and(|e| e.is_wt()) => "Open the change in the Changes view's diff, to stage or discard it".into(),
                H_COMMIT => "Show every file the commit changed (Enter)".into(),
                H_VIEW => "Show the whole file as it was in this commit".into(),
                H_UNCOMPARE => "Show the selected commit's own changes (Escape)".into(),
                _ => return None,
            },
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(std::path::PathBuf);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Tmp {
        fn new(name: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("devdeck-filehist-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join("src")).unwrap();
            let t = Tmp(p);
            t.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Alice"), ("user.email", "alice@example.com"), ("core.autocrlf", "false"), ("commit.gpgsign", "false"), ("tag.gpgsign", "false")] {
                t.git(&["config", k, v]);
            }
            t
        }
        fn git(&self, a: &[&str]) -> String {
            git::exec(&self.0, a).unwrap()
        }
        fn write(&self, f: &str, text: &str) {
            std::fs::write(self.0.join(f), text).unwrap();
        }
        /// Commits everything, a day after the commit before (`day`).
        fn commit(&self, day: u32, msg: &str, author: &str) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", msg, "--author", &format!("{author} <{author}@example.com>"), "--date", &format!("2024-01-{day:02}T12:00:00Z")]);
        }
        fn query(&self, path: &str) -> Query {
            Query { path: path.into(), follow: true, limit: 100, search: None, want: None, rev: None }
        }
        fn subjects(&self, q: &Query) -> Vec<String> {
            load(&self.0, q).unwrap().entries.iter().map(|e| e.commit.subject().to_string()).collect()
        }
        /// The diff of the selection, as (kind, text) of its changed lines.
        fn diff(&self, h: &HistView) -> Vec<String> {
            let a = h.diff_args("-U3", self.0.join(&h.path).is_file(), true).unwrap();
            let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
            let fd = crate::diff::parse(&self.git(&a));
            fd.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind != crate::diff::LK::Ctx).map(|l| format!("{}{}", if l.kind == crate::diff::LK::Add { "+" } else { "-" }, l.text)).collect()
        }
    }

    fn numbers(change: &[(usize, &str)]) -> String {
        (1..=30).map(|i| change.iter().find(|(n, _)| *n == i).map_or(format!("{i}\n"), |(_, s)| format!("{s}\n"))).collect()
    }

    /// first, five, rename (and seven), nine: `src/old.txt` became `src/new.txt`.
    fn renamed() -> Tmp {
        let t = Tmp::new(&format!("renamed-{:?}", std::thread::current().id()).replace(['(', ')'], ""));
        t.write("src/old.txt", &numbers(&[]));
        t.commit(1, "first", "alice");
        t.write("src/old.txt", &numbers(&[(5, "five")]));
        t.write("other.txt", "x\n");
        t.commit(2, "add five\n\nA longer text\nwith Details", "bob");
        t.git(&["mv", "src/old.txt", "src/new.txt"]);
        t.write("src/new.txt", &numbers(&[(5, "five"), (7, "seven")]));
        t.commit(3, "rename it", "alice");
        t.write("src/new.txt", &numbers(&[(5, "five"), (7, "seven"), (9, "nine")]));
        t.commit(4, "nine", "alice");
        t.write("other.txt", "y\n");
        t.commit(5, "unrelated", "alice");
        t
    }

    fn view(t: &Tmp, path: &str) -> HistView {
        let mut h = HistView::new(path.into(), None);
        h.set_entries(load(&t.0, &t.query(path)).unwrap().entries);
        h
    }

    #[test]
    fn follows_renames() {
        let t = renamed();
        let p = load(&t.0, &t.query("src/new.txt")).unwrap();
        let v: Vec<String> = p.entries.iter().map(|e| format!("{} {:?} {} {:?} {:?}", e.commit.subject(), e.kind, e.path, e.orig, e.lines)).collect();
        assert_eq!(
            v,
            [
                "nine Modified src/new.txt None Some((1, 1))",
                "rename it Renamed src/new.txt Some(\"src/old.txt\") Some((1, 1))",
                "add five Modified src/old.txt None Some((1, 1))",
                "first Added src/old.txt None Some((30, 0))"
            ]
        );
        assert!(!p.more && p.rev.is_none());
        assert_eq!(p.entries[2].commit.message, "add five\n\nA longer text\nwith Details");
        assert_eq!(p.entries[0].commit.refs.len(), 0);
        // without following, the history ends at the rename
        assert_eq!(t.subjects(&Query { follow: false, ..t.query("src/new.txt") }), ["nine", "rename it"]);
        // a limit says that there is more
        let p = load(&t.0, &Query { limit: 2, ..t.query("src/new.txt") }).unwrap();
        assert_eq!((p.entries.len(), p.more), (2, true));
        let p = load(&t.0, &Query { limit: 4, ..t.query("src/new.txt") }).unwrap();
        assert_eq!((p.entries.len(), p.more), (4, false));
        // the old name still has the commits up to the rename, which deleted it
        let p = load(&t.0, &t.query("src/old.txt")).unwrap();
        assert_eq!(p.entries.len(), 3);
        assert_eq!(p.entries[0].kind, Kind::Deleted);
        assert_eq!(p.entries[0].text_at().unwrap().0, p.entries[1].commit.hash);
        assert!(load(&t.0, &t.query("src/none.txt")).unwrap().entries.is_empty());
    }

    #[test]
    fn searches() {
        let t = renamed();
        let find = |s: Search| t.subjects(&Query { search: Some(s), limit: 1, ..t.query("src/new.txt") });
        // commits before the rename are found too, in the message's body and by author
        assert_eq!(find(Search::Commits("details".into())), ["add five"]);
        assert_eq!(find(Search::Commits("BOB".into())), ["add five"]);
        assert_eq!(find(Search::Commits("i".into())).len(), 4);
        assert!(find(Search::Commits("unrelated".into())).is_empty());
        let first = t.git(&["rev-list", "--max-parents=0", "HEAD"]);
        assert_eq!(find(Search::Commits(first[..7].into())), ["first"]);
        // the commits that brought a text in, also before the rename
        assert_eq!(find(Search::Text("SEVEN".into())), ["rename it"]);
        assert_eq!(find(Search::Text("five".into())), ["add five"]);
        assert!(find(Search::Text("(".into())).is_empty());
    }

    #[test]
    fn other_branches_and_merges() {
        let t = Tmp::new("branches");
        t.write("a.txt", &numbers(&[]));
        t.commit(1, "first", "alice");
        t.git(&["checkout", "-q", "-b", "side"]);
        t.write("a.txt", &numbers(&[(20, "twenty")]));
        t.commit(2, "side", "bob");
        let side = t.git(&["rev-parse", "HEAD"]).trim().to_string();
        t.git(&["checkout", "-q", "main"]);
        t.write("a.txt", &numbers(&[(2, "two")]));
        t.commit(3, "main", "alice");
        assert_eq!(t.subjects(&t.query("a.txt")), ["main", "first"]);
        // a commit HEAD doesn't have shows its own history
        let p = load(&t.0, &Query { want: Some(side.clone()), ..t.query("a.txt") }).unwrap();
        assert_eq!(p.rev.as_deref(), Some(side.as_str()));
        assert_eq!(p.entries[0].commit.subject(), "side");
        // merged, both sides are listed; without following also the merge, which has no diff
        t.git(&["merge", "-q", "side", "-m", "merge side"]);
        let p = load(&t.0, &Query { want: Some(side), ..t.query("a.txt") }).unwrap();
        assert!(p.rev.is_none());
        assert_eq!(p.entries.len(), 3);
        let p = load(&t.0, &Query { follow: false, ..t.query("a.txt") }).unwrap();
        let m = p.entries.iter().find(|e| e.commit.parents.len() == 2).unwrap();
        assert_eq!((m.path.as_str(), m.kind, m.lines), ("a.txt", Kind::Modified, None));
    }

    #[test]
    fn diffs_and_comparisons() {
        let t = renamed();
        let mut h = view(&t, "src/new.txt");
        assert_eq!(t.diff(&h), ["-9", "+nine"]);
        // the commit that renamed the file shows its changes, not a new file
        h.sel = 1;
        assert_eq!(t.diff(&h), ["-7", "+seven"]);
        // the first commit has no parent
        h.sel = 3;
        assert_eq!(t.diff(&h).len(), 30);
        // two commits, the older one on the left whichever was selected first, across the rename
        let want = ["-7", "-9", "+seven", "+nine"];
        for (sel, vs) in [(0, 2), (2, 0)] {
            (h.sel, h.vs) = (sel, Some(Versus::Row(vs)));
            let mut d = t.diff(&h);
            d.sort_by_key(|l| l.starts_with('+'));
            assert_eq!(d, want);
        }
        // with the working tree, across the rename and not
        t.write("src/new.txt", &numbers(&[(5, "five"), (7, "seven"), (9, "NINE")]));
        (h.sel, h.vs) = (0, Some(Versus::WorkingTree));
        assert_eq!(t.diff(&h), ["-nine", "+NINE"]);
        h.sel = 2;
        assert_eq!(t.diff(&h).len(), 4);
        // the uncommitted changes
        h.vs = None;
        h.wt = Some(FileChange { path: "src/new.txt".into(), orig: None, kind: Kind::Modified, group: Group::Changes, xy: ".M".into() });
        h.place_wt();
        assert_eq!((h.sel, h.entries.len()), (3, 5));
        h.sel = 0;
        assert_eq!(t.diff(&h), ["-nine", "+NINE"]);
        // the deleted file: compared under both names, though it is gone
        std::fs::remove_file(t.0.join("src/new.txt")).unwrap();
        (h.sel, h.vs) = (3, Some(Versus::WorkingTree));
        assert_eq!(t.diff(&h).len(), 30);
    }

    #[test]
    fn selection_follows_its_commit() {
        let t = renamed();
        let mut h = view(&t, "src/new.txt");
        let commits = h.entries.clone();
        (h.sel, h.vs) = (1, Some(Versus::Row(3)));
        // a new commit on top
        let mut more = commits.clone();
        more.insert(0, Entry { commit: Commit { hash: "f00".into(), ..commits[0].commit.clone() }, ..commits[0].clone() });
        h.set_entries(more);
        assert_eq!((h.sel, h.vs), (2, Some(Versus::Row(4))));
        // uncommitted changes come and go
        h.wt = Some(commits[0].change());
        h.place_wt();
        assert_eq!((h.sel, h.vs), (3, Some(Versus::Row(5))));
        h.wt = None;
        h.place_wt();
        assert_eq!((h.sel, h.vs), (2, Some(Versus::Row(4))));
        // the commit compared with is gone from the list, then the selected one
        h.set_entries(commits[..3].to_vec());
        assert_eq!((h.sel, h.vs), (1, None));
        h.set_entries(commits[2..].to_vec());
        assert_eq!(h.sel, 0);
        // the first load selects the commit asked for
        let mut h = HistView::new("src/new.txt".into(), Some(commits[2].commit.hash.clone()));
        h.wt = Some(commits[0].change());
        h.set_entries(commits.clone());
        assert_eq!((h.sel, h.entries.len()), (3, 5));
        // else the first row, which is the uncommitted changes when there are some
        let mut h = HistView::new("src/new.txt".into(), None);
        h.wt = Some(commits[0].change());
        h.set_entries(commits);
        assert!(h.sel == 0 && h.entries[0].is_wt());
        // a list that got empty and has no selection
        h.wt = None;
        h.set_entries(Vec::new());
        assert!(h.wanted().is_none() && h.compared().is_none() && h.diff_args("-U3", true, true).is_none());
    }

    #[test]
    fn restores_a_version() {
        let t = renamed();
        let p = load(&t.0, &t.query("src/new.txt")).unwrap();
        let (rev, src) = p.entries[3].text_at().unwrap();
        restore(&t.0, &rev, &src, "src/new.txt").unwrap();
        assert_eq!(std::fs::read_to_string(t.0.join("src/new.txt")).unwrap(), numbers(&[]));
        // the working tree only; the last version back leaves nothing changed
        assert_eq!(t.git(&["status", "--porcelain"]).trim_end(), " M src/new.txt");
        restore(&t.0, "HEAD", "src/new.txt", "src/new.txt").unwrap();
        assert_eq!(t.git(&["status", "--porcelain"]), "");
        // line endings as a checkout writes them
        t.git(&["config", "core.autocrlf", "true"]);
        restore(&t.0, "HEAD", "src/new.txt", "src/new.txt").unwrap();
        assert!(std::fs::read_to_string(t.0.join("src/new.txt")).unwrap().starts_with("1\r\n"));
        // a folder that is gone; a version that isn't there leaves the file alone
        std::fs::remove_dir_all(t.0.join("src")).unwrap();
        restore(&t.0, "HEAD", "src/new.txt", "src/new.txt").unwrap();
        let before = std::fs::read(t.0.join("src/new.txt")).unwrap();
        assert!(restore(&t.0, "HEAD", "none", "src/new.txt").is_err());
        assert_eq!(std::fs::read(t.0.join("src/new.txt")).unwrap(), before);
    }

    #[test]
    fn revisions_binary_and_odd_names() {
        let t = Tmp::new("odd");
        t.write("b.bin", "x\0y");
        t.write("[a] \u{e9}.txt", "one\n");
        t.write("a.txt", "a\n");
        t.commit(1, "add", "alice");
        let p = load(&t.0, &t.query("b.bin")).unwrap();
        assert_eq!((p.entries[0].kind, p.entries[0].lines), (Kind::Added, None));
        // the name is no pattern
        let p = load(&t.0, &t.query("[a] \u{e9}.txt")).unwrap();
        assert_eq!((p.entries.len(), p.entries[0].path.as_str()), (1, "[a] \u{e9}.txt"));
        let rev = p.entries[0].commit.hash.clone();
        assert!(matches!(load_revision(&t.0, &rev, "b.bin"), MainView::Message(..)));
        match load_revision(&t.0, &rev, "[a] \u{e9}.txt") {
            MainView::File(f) => assert!(!f.ed.editable && f.lines[0] == "one" && f.path.is_empty()),
            _ => panic!("expected a file"),
        }
    }

    #[test]
    fn web_pages() {
        let url = |u: &str| web_of(&format!("origin\t{u} (fetch)\norigin\t{u} (push)\n")).map(|w| format!("{}{}", w.commit, "abc"));
        assert_eq!(url("https://github.com/o/r.git").as_deref(), Some("https://github.com/o/r/commit/abc"));
        assert_eq!(url("https://user:token@github.com/o/r").as_deref(), Some("https://github.com/o/r/commit/abc"));
        assert_eq!(url("git@github.com:o/r.git").as_deref(), Some("https://github.com/o/r/commit/abc"));
        assert_eq!(url("ssh://git@gitlab.com:22/g/s/r.git").as_deref(), Some("https://gitlab.com/g/s/r/-/commit/abc"));
        assert_eq!(url("git@bitbucket.org:o/r.git").as_deref(), Some("https://bitbucket.org/o/r/commits/abc"));
        assert_eq!(url("https://org@dev.azure.com/org/p/_git/r").as_deref(), Some("https://dev.azure.com/org/p/_git/r/commit/abc"));
        for other in ["https://example.com/o/r.git", "C:/repos/r", "file:///C:/r", "../r", "https://github.com/"] {
            assert_eq!(url(other), None, "{other}");
        }
        assert_eq!(web_of("up\thttps://github.com/u/r (fetch)\norigin\thttps://github.com/o/r (fetch)\n").unwrap().commit, "https://github.com/o/r/commit/");
        assert_eq!(web_of(""), None);
    }
}
