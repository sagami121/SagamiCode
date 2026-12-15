//! Git連携モジュール。
//!
//! 外部クレートには依存せず、`git` コマンドを子プロセスとして呼び出す。
//! git がインストールされていない場合や、ファイルがリポジトリ外にある場合は
//! [`tab_git`] が `None` を返し、その他の関数は `Err` を返す。
//!
//! パスはファイルのパスを渡すことを想定している。相対パスも受け付ける。

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// ファイルが属するGitリポジトリの情報。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    /// リポジトリルートの絶対パス。
    pub root: PathBuf,
    /// リポジトリルートからの相対パス（`/` 区切り）。
    pub rel_path: String,
    /// 現在のブランチ名。detached HEAD の場合は短縮コミットハッシュ。
    /// どちらも取得できない場合は空文字列。
    pub branch: String,
    /// そのファイルに未コミットの変更があるか（未追跡ファイルも含む）。
    pub dirty: bool,
    /// そのファイルが未追跡（untracked）か。
    pub untracked: bool,
}

/// コミット履歴の1件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// フルコミットハッシュ（[`show_at`] にそのまま渡せる）。
    pub hash: String,
    /// 作者日時（ローカル時刻、`YYYY-MM-DD HH:MM` 形式）。
    pub date: String,
    /// コミットメッセージの1行目。
    pub subject: String,
}

/// 差分行の種別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Added,
    Modified,
    Deleted,
}

/// ファイルのGit情報を取得する。
///
/// リポジトリ外のファイル、存在しない親ディレクトリ配下でリポジトリが
/// 見つからない場合、git 未インストールの場合は `None`。
/// 現在はテストでのみ使用（本体は [`tab_git`]）。
#[cfg(test)]
pub fn info_for(path: &Path) -> Option<GitInfo> {
    let repo = locate(path)?;
    let (branch, dirty, untracked) = file_status(&repo)?;
    Some(GitInfo {
        branch,
        root: repo.root,
        rel_path: repo.rel_path,
        dirty,
        untracked,
    })
}

/// タブ表示用のgit情報＋差分ガターをまとめて取得する。
///
/// 以前は info_for（rev-parse + status + symbolic-ref）と diff_lines
/// （rev-parse + rev-parse + diff）で計6〜7プロセスを同期実行していた。
/// ここでは `.git` 探索（プロセスなし）＋ `status --branch` 1回＋
/// 必要な場合のみ `diff` 1回に統合する。`want_diff=false`（巨大ファイル等）
/// や未追跡ファイルでは diff を実行しない。`line_count` は現在のファイルの
/// 行数（削除マーカーのクランプ用、ファイル再読込を避けるため呼び出し側が渡す）。
pub fn tab_git(
    path: &Path,
    line_count: Option<usize>,
    want_diff: bool,
) -> Option<(GitInfo, HashMap<usize, DiffKind>)> {
    let repo = locate(path)?;
    let (branch, dirty, untracked) = file_status(&repo)?;
    let diff = if want_diff && !untracked && repo.rel_path != "." {
        diff_lines_in(&repo, line_count)
    } else {
        HashMap::new()
    };
    Some((
        GitInfo {
            branch,
            root: repo.root,
            rel_path: repo.rel_path,
            dirty,
            untracked,
        },
        diff,
    ))
}

/// `git status --porcelain=v1 -z --branch -- <file>` 1回で
/// (ブランチ名, dirty, untracked) を返す。
fn file_status(repo: &Repo) -> Option<(String, bool, bool)> {
    let spec = literal_pathspec(&repo.rel_path);
    let (branch_line, entries) = status_entries(&repo.root, Some(&spec)).ok()?;
    let branch = branch_line
        .as_deref()
        .and_then(parse_branch_name)
        .unwrap_or_else(|| branch_name(&repo.root));
    let dirty = !entries.is_empty();
    let untracked = entries.iter().any(|e| e.x == '?' && e.y == '?');
    Some((branch, dirty, untracked))
}

/// porcelain のブランチ行からブランチ名を取り出す。
/// 例: `main...origin/main [ahead 1]` / `main` / `No commits yet on main` /
/// `HEAD (no branch)`（detached は None で HEAD ファイル読みに任せる）。
fn parse_branch_name(branch_line: &str) -> Option<String> {
    let line = branch_line.trim();
    if let Some(name) = line.strip_prefix("No commits yet on ") {
        return Some(name.trim().to_string());
    }
    if line.starts_with("HEAD") {
        return None;
    }
    let name = line
        .split("...")
        .next()
        .unwrap_or(line)
        .split_whitespace()
        .next()
        .unwrap_or("");
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// そのファイルだけを add + commit する。他のファイルの変更は巻き込まない。
///
/// 変更がなければ `Ok("変更なし")`。成功時は短縮ハッシュを含む文字列を返す。
/// `message` が空（空白のみ）の場合は [`default_commit_message`] を使う。
pub fn auto_commit(path: &Path, message: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;

    let (dirty, _) = status_flags(&repo)?;
    if !dirty {
        return Ok("変更なし".to_string());
    }

    let spec = literal_pathspec(&repo.rel_path);
    run_git_ok(&repo.root, &["add", "--", &spec])?;

    // add 後も HEAD と差がなければ（作業ツリーが HEAD と同じに戻っていた等）何もしない。
    let staged = run_git(&repo.root, &["diff", "--cached", "--quiet", "--", &spec])?;
    match staged.status.code() {
        Some(0) => return Ok("変更なし".to_string()),
        Some(1) => {}
        _ => return Err(summarize_output(&staged)),
    }

    let message = if message.trim().is_empty() {
        let name = repo
            .abs_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        default_commit_message(&name)
    } else {
        message.trim().to_string()
    };

    // pathspec 付き commit はそのパスの変更だけをコミットし、
    // 他のファイルのステージ済み変更を巻き込まない。
    run_git_ok(&repo.root, &["commit", "-m", &message, "--", &spec])?;

    match run_git_ok(&repo.root, &["rev-parse", "--short", "HEAD"]) {
        Ok(hash) if !hash.is_empty() => Ok(format!("コミットしました: {hash}")),
        _ => Ok("コミットしました".to_string()),
    }
}

/// そのファイルのコミット履歴を新しい順に最大 `limit` 件返す（リネーム追跡あり）。
///
/// まだコミットが1件もないリポジトリでは空の `Vec` を返す。
pub fn history(path: &Path, limit: usize) -> Result<Vec<Commit>, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    if limit == 0 {
        return Ok(Vec::new());
    }

    let limit = limit.to_string();
    let spec = literal_pathspec(&repo.rel_path);
    let output = run_git(
        &repo.root,
        &[
            "log",
            "--follow",
            "-n",
            &limit,
            "--date=format:%Y-%m-%d %H:%M",
            "--format=%H%x1f%ad%x1f%s",
            "--",
            &spec,
        ],
    )?;
    if !output.status.success() {
        // 初回コミット前（HEADなし）は空として扱う
        if !head_exists(&repo.root) {
            return Ok(Vec::new());
        }
        return Err(summarize_output(&output));
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut commits = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.splitn(3, '\u{1f}');
        let (Some(hash), Some(date), Some(subject)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        commits.push(Commit {
            hash: hash.to_string(),
            date: date.to_string(),
            subject: subject.to_string(),
        });
    }
    Ok(commits)
}

/// 指定コミット時点のファイル内容を返す。
///
/// そのコミットにファイルが存在しない場合や、内容がバイナリ
/// （NULバイトを含む、またはUTF-8でない）場合は `Err`。
pub fn show_at(path: &Path, hash: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    validate_revision(hash)?;

    let object = format!("{hash}:{}", repo.rel_path);
    let output = run_git(&repo.root, &["show", &object])?;
    if !output.status.success() {
        let summary = summarize_output(&output);
        return Err(if summary.is_empty() {
            "指定したコミットにファイルがありません".to_string()
        } else {
            summary
        });
    }
    if output.stdout.contains(&0) {
        return Err("バイナリファイルのため表示できません".to_string());
    }
    String::from_utf8(output.stdout)
        .map_err(|_| "UTF-8のテキストではないため表示できません".to_string())
}

/// HEAD との差分を行単位で返す。キーは現在のファイルの行番号（0始まり）。
///
/// `git diff -U0 HEAD` のハンクを解釈する。置換ハンクでは、旧行数と
/// 新行数の小さい方までを [`DiffKind::Modified`]、余った新行を
/// [`DiffKind::Added`] とし、余った旧行（削除）は直後の行に
/// [`DiffKind::Deleted`] として付ける。純粋な削除も同様に直後の行
/// （なければ最終行）に付ける。直後の行自体に追加・変更がある場合は
/// そちらを優先する。
///
/// HEAD がない（初回コミット前）、リポジトリ外、未追跡ファイルの場合は空。
/// 現在はテストでのみ使用（本体は [`tab_git`]）。
#[cfg(test)]
pub fn diff_lines(path: &Path) -> HashMap<usize, DiffKind> {
    let Some(repo) = locate(path) else {
        return HashMap::new();
    };
    if repo.rel_path == "." {
        return HashMap::new();
    }
    let total_lines = current_line_count(&repo.abs_path);
    diff_lines_in(&repo, total_lines)
}

/// 特定済みリポジトリで差分ガターを取得する（git diff 1回のみ）。
/// HEADがない場合は diff が失敗して空になる。
fn diff_lines_in(repo: &Repo, total_lines: Option<usize>) -> HashMap<usize, DiffKind> {
    let mut result = HashMap::new();
    let spec = literal_pathspec(&repo.rel_path);
    let Ok(output) = run_git(&repo.root, &["diff", "-U0", "HEAD", "--", &spec]) else {
        return result;
    };
    if !output.status.success() {
        return result;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let Some((_old_start, old_count, new_start, new_count)) = parse_hunk_header(line) else {
            continue;
        };
        if new_count == 0 {
            // 純粋な削除。+c,0 の c は「削除位置の直前の行番号」なので、
            // 直後の行の0始まりインデックスは c そのもの。
            if old_count > 0 {
                mark_deleted(&mut result, new_start, total_lines);
            }
            continue;
        }
        let start_idx = new_start.saturating_sub(1);
        let modified = old_count.min(new_count);
        for i in 0..modified {
            result.insert(start_idx + i, DiffKind::Modified);
        }
        for i in modified..new_count {
            result.insert(start_idx + i, DiffKind::Added);
        }
        if old_count > new_count {
            // 置換で余った旧行の削除は、新行の直後の行に付ける。
            mark_deleted(&mut result, start_idx + new_count, total_lines);
        }
    }
    result
}

/// 指定フォルダで `git init` を実行する（新規プロジェクト作成用）。
///
/// 初期ブランチは `main` を優先し、古い git で `-b` が使えない場合は
/// 通常の `git init` にフォールバックする。既にリポジトリのフォルダで
/// 実行しても git 側は再初期化として扱う（既存の履歴は壊れない）。
pub fn init_repo(dir: &Path) -> Result<String, String> {
    match run_git_ok(dir, &["init", "-b", "main"]) {
        Ok(message) => Ok(message),
        Err(_) => run_git_ok(dir, &["init"]),
    }
}

/// リポジトリルートで `git push` を実行し、出力の要約を返す。
///
/// 上流ブランチが設定されていない場合は git のエラー要約を `Err` で返す。
pub fn push(path: &Path) -> Result<String, String> {
    run_remote(path, "push", "pushが完了しました")
}

/// リポジトリルートで `git pull` を実行し、出力の要約を返す。
pub fn pull(path: &Path) -> Result<String, String> {
    run_remote(path, "pull", "pullが完了しました")
}

/// 既定のコミットメッセージを作る。
///
/// ローカル日時（UTC+9固定）＋ファイル名。例: `2026-12-14 18:50 memo.txt を更新`。
/// `file_name` が空の場合は `無題` を使う。
pub fn default_commit_message(file_name: &str) -> String {
    let secs = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    format_jst(secs, file_name)
}

/// リポジトリ全体の変更1件（ソース管理パネル用）。
///
/// 同じファイルにステージ済み変更と未ステージ変更の両方がある場合は、
/// `staged` の異なる2件として現れる。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    /// リポジトリルートからの相対パス（`/` 区切り）。
    pub rel_path: String,
    /// 変更種別。`M`（変更）/`A`（追加）/`D`（削除）/`R`（リネーム）/
    /// `C`（競合）/`U`（未追跡）など。未追跡は常に `U`、競合は常に `C`。
    pub status: char,
    /// ステージ済み（インデックス側）の変更なら `true`、
    /// 作業ツリー側の変更・未追跡・競合なら `false`。
    pub staged: bool,
    /// 追加行数（`git diff --numstat`）。バイナリ・取得不能なら `None`。
    /// 未追跡ファイルは全行数（大きすぎる場合は `None`）。
    pub added: Option<usize>,
    /// 削除行数。バイナリ・取得不能なら `None`。
    pub deleted: Option<usize>,
    /// リネーム／コピーの旧パス（ルート相対）。それ以外は `None`。
    /// diff取得時に全体statusを再実行せずに済むよう保持する。
    pub orig_path: Option<String>,
}

/// リポジトリ全体の状態（ソース管理パネル用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoStatus {
    /// リポジトリルートの絶対パス。
    pub root: PathBuf,
    /// 現在のブランチ名。detached HEAD の場合は短縮コミットハッシュ。
    pub branch: String,
    /// 変更一覧（ステージ済みと未ステージを分けたもの）。
    pub changes: Vec<ChangeEntry>,
    /// 上流ブランチより進んでいるコミット数（上流がなければ0）。
    pub ahead: usize,
    /// 上流ブランチより遅れているコミット数（上流がなければ0）。
    pub behind: usize,
    /// HEADのコミットハッシュ（初回コミット前・取得不能なら `None`）。
    /// pull（fast-forward）やコミットでは変更一覧・ahead/behindが
    /// 変わらないことがあるため、履歴グラフのキャッシュ判定に使う。
    pub head: Option<String>,
    /// HEAD・全ref・indexの状態を表すスタンプ（[`repo_stamp`] と同じ値）。
    /// fetchでリモート追跡ブランチだけが動いた場合も変わる。
    pub stamp: u64,
}

/// リポジトリ全体の状態を取得する。
///
/// `path` はリポジトリ内の任意のファイル／ディレクトリでよい。
/// `git status --porcelain=v1 -z --branch --untracked-files=all` を解析する
/// （`-z` と `core.quotepath=false` により日本語ファイル名が壊れない）。
/// リポジトリ外・git 未インストールの場合は `None`。
pub fn repo_status(path: &Path) -> Option<RepoStatus> {
    let repo = locate(path)?;
    let (branch_line, entries) = status_entries(&repo.root, None).ok()?;
    // 追加/削除行数は numstat をステージ済み・未ステージで各1回だけ取る
    // （ファイルごとに git を呼ばない）。その側に変更がなければ省略し、
    // 両方必要なときは並列に実行する。失敗しても一覧自体は返す。
    let need_staged = entries.iter().any(|e| !matches!(e.x, ' ' | '?' | '!'));
    let need_work = entries
        .iter()
        .any(|e| e.y != ' ' && !matches!((e.x, e.y), ('?', '?') | ('!', '!')));
    let (staged_stats, work_stats) = match (need_staged, need_work) {
        (true, true) => std::thread::scope(|scope| {
            let root = &repo.root;
            let staged = scope.spawn(move || numstat(root, true));
            let work = scope.spawn(move || numstat(root, false));
            (
                staged.join().unwrap_or_default(),
                work.join().unwrap_or_default(),
            )
        }),
        (true, false) => (numstat(&repo.root, true), HashMap::new()),
        (false, true) => (HashMap::new(), numstat(&repo.root, false)),
        (false, false) => (HashMap::new(), HashMap::new()),
    };
    let (ahead, behind) = branch_line
        .as_deref()
        .map(parse_ahead_behind)
        .unwrap_or((0, 0));
    let mut changes = Vec::new();
    for entry in entries {
        if entry.x == '?' && entry.y == '?' {
            let added = count_file_lines(&repo.root.join(&entry.path));
            changes.push(ChangeEntry {
                rel_path: entry.path,
                status: 'U',
                staged: false,
                added,
                deleted: added.map(|_| 0),
                orig_path: None,
            });
        } else if entry.x == '!' && entry.y == '!' {
            // ignored は通常表示されないが、念のため除外する。
            continue;
        } else if is_conflict(entry.x, entry.y) {
            let (added, deleted) = stats_for(&work_stats, &entry.path);
            changes.push(ChangeEntry {
                rel_path: entry.path,
                status: 'C',
                staged: false,
                added,
                deleted,
                orig_path: entry.orig_path.clone(),
            });
        } else {
            if entry.x != ' ' {
                let (added, deleted) = stats_for(&staged_stats, &entry.path);
                changes.push(ChangeEntry {
                    rel_path: entry.path.clone(),
                    status: entry.x,
                    staged: true,
                    added,
                    deleted,
                    orig_path: entry.orig_path.clone(),
                });
            }
            if entry.y != ' ' {
                let (added, deleted) = stats_for(&work_stats, &entry.path);
                changes.push(ChangeEntry {
                    rel_path: entry.path,
                    status: entry.y,
                    staged: false,
                    added,
                    deleted,
                    orig_path: entry.orig_path.clone(),
                });
            }
        }
    }
    Some(RepoStatus {
        branch: branch_line
            .as_deref()
            .and_then(parse_branch_name)
            .unwrap_or_else(|| branch_name(&repo.root)),
        head: head_hash(&repo.root),
        stamp: stamp_for_root(&repo.root),
        root: repo.root,
        changes,
        ahead,
        behind,
    })
}

/// リポジトリのgit状態スタンプを、gitプロセスなしで取得する。
///
/// `.git/HEAD`・`packed-refs`・`refs/` 配下の全refの内容と、
/// `.git/index` の更新時刻・サイズをハッシュする。外部（ターミナル等）で
/// pull / commit / checkout / stage / fetch が行われると値が変わるので、
/// 定期ポーリングで変化を検知してパネルを再取得する用途に使う。
/// リポジトリ外・`.git` が読めない場合は `None`。
pub fn repo_stamp(path: &Path) -> Option<u64> {
    let root = repo_root_for(path)?;
    Some(stamp_for_root(&root))
}

/// gitディレクトリの共通部分（worktreeでは `commondir` の先）。
fn common_git_dir(dir: &Path) -> PathBuf {
    if let Ok(text) = std::fs::read_to_string(dir.join("commondir")) {
        let target = PathBuf::from(text.trim());
        return if target.is_absolute() {
            target
        } else {
            dir.join(target)
        };
    }
    dir.to_path_buf()
}

/// HEADのコミットハッシュをファイル読みだけで解決する。
fn head_hash(root: &Path) -> Option<String> {
    let dir = git_dir(root)?;
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        let common = common_git_dir(&dir);
        if let Ok(hash) = std::fs::read_to_string(common.join(reference)) {
            let hash = hash.trim();
            if !hash.is_empty() {
                return Some(hash.to_string());
            }
        }
        if let Ok(packed) = std::fs::read_to_string(common.join("packed-refs")) {
            for line in packed.lines() {
                let mut parts = line.split_whitespace();
                if let (Some(hash), Some(name)) = (parts.next(), parts.next())
                    && name == reference
                {
                    return Some(hash.to_string());
                }
            }
        }
        return None;
    }
    if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(head.to_string());
    }
    None
}

/// ルートに対するスタンプ計算本体（[`repo_stamp`] 参照）。
fn stamp_for_root(root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let Some(dir) = git_dir(root) else {
        return 0;
    };
    let common = common_git_dir(&dir);
    // HEAD（ブランチ切替・detached化）
    if let Ok(head) = std::fs::read(dir.join("HEAD")) {
        head.hash(&mut hasher);
    }
    // packed-refs（fetch・gc等でrefがまとめられた場合）
    if let Ok(packed) = std::fs::read(common.join("packed-refs")) {
        packed.hash(&mut hasher);
    }
    // loose refs（ブランチ・タグ・リモート追跡ブランチの移動）
    let mut refs = Vec::new();
    collect_ref_files(&common.join("refs"), &mut refs);
    refs.sort();
    for path in refs {
        path.hash(&mut hasher);
        if let Ok(content) = std::fs::read(&path) {
            content.hash(&mut hasher);
        }
    }
    // index（ステージ操作）。内容は大きいので更新時刻とサイズだけ見る。
    // worktreeではindexは各worktreeのgitディレクトリ側にある。
    if let Ok(meta) = std::fs::metadata(dir.join("index")) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified()
            && let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            elapsed.as_nanos().hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// `refs/` 配下のファイルパスを再帰的に集める（深さ・件数は通常小さい）。
fn collect_ref_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_ref_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// コミット履歴の1件（リポジトリ全体、ソース管理パネル用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// フルコミットハッシュ。
    pub hash: String,
    /// コミットメッセージの1行目。
    pub subject: String,
    /// 作者名。
    pub author: String,
    /// 作者日時（ローカル時刻、`YYYY-MM-DD HH:MM` 形式）。
    pub date: String,
    /// このコミットを指す参照（例: `HEAD -> main`、`tag: v1`）。
    /// 参照がなければ空の `Vec`。
    pub refs: Vec<String>,
}

/// リポジトリ全体のコミット履歴を新しい順に最大 `limit` 件返す。
///
/// ファイル限定ではない。まだコミットが1件もないリポジトリでは空の `Vec`。
/// リポジトリ外の場合は `Err`。
pub fn repo_log(path: &Path, limit: usize) -> Result<Vec<LogEntry>, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let limit = limit.to_string();
    let output = run_git(
        &repo.root,
        &[
            "log",
            "-n",
            &limit,
            "--date=format:%Y-%m-%d %H:%M",
            "--format=%H%x1f%s%x1f%an%x1f%ad%x1f%D%x1e",
        ],
    )?;
    if !output.status.success() {
        if !head_exists(&repo.root) {
            return Ok(Vec::new());
        }
        return Err(summarize_output(&output));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut entries = Vec::new();
    for record in text.split('\u{1e}') {
        let record = record.trim_matches(|c| c == '\n' || c == '\r');
        if record.is_empty() {
            continue;
        }
        let fields: Vec<&str> = record.splitn(5, '\u{1f}').collect();
        if fields.len() < 5 {
            continue;
        }
        let refs = fields[4]
            .split(',')
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .collect();
        entries.push(LogEntry {
            hash: fields[0].to_string(),
            subject: fields[1].to_string(),
            author: fields[2].to_string(),
            date: fields[3].to_string(),
            refs,
        });
    }
    Ok(entries)
}

/// ファイルをステージする（`git add`）。
///
/// `path` はリポジトリ内の任意のファイル／ディレクトリ、`rel_path` は
/// リポジトリルート相対パス（`/` 区切り）。`rel_path` が `..` などで
/// リポジトリ外を指す場合は `Err`。削除された追跡ファイルもステージできる。
pub fn stage_file(path: &Path, rel_path: &str) -> Result<String, String> {
    let (repo, rel_path) = locate_for_rel(path, rel_path)?;
    let spec = literal_pathspec(&rel_path);
    run_git_ok(&repo.root, &["add", "--", &spec])?;
    Ok(format!("ステージしました: {rel_path}"))
}

/// ファイルのステージを解除する（`git restore --staged`）。
///
/// 初回コミット前（HEAD がない）場合は `git reset -- <path>` に切り替える。
/// `rel_path` の検証は [`stage_file`] と同じ。
pub fn unstage_file(path: &Path, rel_path: &str) -> Result<String, String> {
    let (repo, rel_path) = locate_for_rel(path, rel_path)?;
    // リネームは新旧両パスを解除しないと旧パスの削除だけステージに残る。
    let literal_specs: Vec<String> = rename_counterparts(&repo.root, &rel_path)
        .iter()
        .map(|s| literal_pathspec(s))
        .collect();
    let spec_refs: Vec<&str> = literal_specs.iter().map(|s| s.as_str()).collect();
    if head_exists(&repo.root) {
        let mut args: Vec<&str> = vec!["restore", "--staged", "--"];
        args.extend(&spec_refs);
        if let Err(original) = run_git_ok(&repo.root, &args) {
            // restore がない古い git 向けのフォールバック。
            let mut fallback: Vec<&str> = vec!["reset", "-q", "HEAD", "--"];
            fallback.extend(&spec_refs);
            run_git_ok(&repo.root, &fallback).map_err(|_| original)?;
        }
    } else {
        let mut args: Vec<&str> = vec!["reset", "-q", "--"];
        args.extend(&spec_refs);
        run_git_ok(&repo.root, &args)?;
    }
    Ok(format!("ステージを解除しました: {rel_path}"))
}

/// ファイルの変更を破棄する。
///
/// - 追跡ファイル（HEAD にあるもの）はステージ済み・未ステージの両方を
///   HEAD の状態に戻す（リネームの場合は旧パスも戻す）。
/// - ステージ済みの新規追加ファイル（HEAD になくインデックスにあるもの）は、
///   インデックスから外して作業ツリーのファイルも削除する。
/// - 未追跡ファイルは削除する（削除先がリポジトリ内であることを検証する）。
/// - 競合中のファイルは `Err`。
pub fn discard_file(path: &Path, rel_path: &str) -> Result<String, String> {
    let (repo, rel_path) = locate_for_rel(path, rel_path)?;
    let spec = literal_pathspec(&rel_path);
    // pathspec で限定するとリネームが単なる追加に見えてしまうため全体を見る。
    let (_, entries) = status_entries(&repo.root, None)?;

    let mut specs: Vec<String> = vec![rel_path.clone()];
    let mut untracked = false;
    for entry in &entries {
        let is_rename_source = entry.x == 'R' && entry.orig_path.as_deref() == Some(&rel_path);
        if entry.path != rel_path && !is_rename_source {
            continue;
        }
        if is_conflict(entry.x, entry.y) {
            return Err(format!("競合中のため破棄できません: {rel_path}"));
        }
        if entry.x == '?' && entry.y == '?' && entry.path == rel_path {
            untracked = true;
        }
        // リネームは新旧両パスを戻さないと片側だけ残る。
        if entry.x == 'R' {
            for candidate in std::iter::once(&entry.path).chain(entry.orig_path.iter()) {
                if !specs.contains(candidate) {
                    specs.push(candidate.clone());
                }
            }
        }
    }

    if untracked {
        remove_worktree_file(&repo.root, &rel_path)?;
        return Ok(format!("未追跡ファイルを削除しました: {rel_path}"));
    }

    if specs.iter().any(|s| path_in_head(&repo.root, s)) {
        let literal_specs: Vec<String> = specs.iter().map(|s| literal_pathspec(s)).collect();
        let mut args: Vec<&str> = vec!["restore", "--staged", "--worktree", "--source=HEAD", "--"];
        args.extend(literal_specs.iter().map(|s| s.as_str()));
        if let Err(original) = run_git_ok(&repo.root, &args) {
            // restore がない古い git 向けのフォールバック（index と作業ツリーを戻す）。
            let mut fallback: Vec<&str> = vec!["checkout", "HEAD", "--"];
            fallback.extend(literal_specs.iter().map(|s| s.as_str()));
            run_git_ok(&repo.root, &fallback).map_err(|_| original)?;
        }
        return Ok(format!("変更を破棄しました: {rel_path}"));
    }

    if path_in_index(&repo.root, &rel_path) {
        // ステージ済み新規追加。消す前にディレクトリでないことを確かめる
        // （インデックスだけ外れてファイルが残る中途半端な状態を避ける）。
        let target = repo.root.join(&rel_path);
        if let Ok(metadata) = std::fs::symlink_metadata(&target)
            && metadata.is_dir()
        {
            return Err(format!("ディレクトリは破棄できません: {rel_path}"));
        }
        if head_exists(&repo.root) {
            run_git_ok(&repo.root, &["reset", "-q", "HEAD", "--", &spec])?;
        } else {
            run_git_ok(&repo.root, &["rm", "--cached", "-q", "-f", "--", &spec])?;
        }
        remove_worktree_file(&repo.root, &rel_path)?;
        return Ok(format!("変更を破棄しました: {rel_path}"));
    }

    Err(format!("破棄できる変更がありません: {rel_path}"))
}

/// 変更をコミットする（VSCode の既定挙動）。
///
/// ステージ済み変更があればそれだけをコミットし、なければ全変更
/// （未追跡・削除を含む）を `git add -A` してからコミットする。
/// `message` が空（空白のみ）の場合は `Err`。
/// コミットすべき変更がまったくない場合は `Ok("変更なし")`。
/// 成功時は短縮ハッシュを含む文字列を返す。競合中は `Err`。
pub fn commit_changes(path: &Path, message: &str) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("コミットメッセージが空です".to_string());
    }
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;

    let (_, entries) = status_entries(&repo.root, None)?;
    if entries.iter().any(|e| is_conflict(e.x, e.y)) {
        return Err("競合を解決してからコミットしてください".to_string());
    }
    if entries.is_empty() {
        return Ok("変更なし".to_string());
    }

    if !has_staged_changes(&repo.root)? {
        run_git_ok(&repo.root, &["add", "-A"])?;
        if !has_staged_changes(&repo.root)? {
            return Ok("変更なし".to_string());
        }
    }

    run_git_ok(&repo.root, &["commit", "-m", message])?;
    match run_git_ok(&repo.root, &["rev-parse", "--short", "HEAD"]) {
        Ok(hash) if !hash.is_empty() => Ok(format!("コミットしました: {hash}")),
        _ => Ok("コミットしました".to_string()),
    }
}

/// `git pull` してから `git push` する（VSCode の同期）。
///
/// どちらかが失敗したら、どちらで失敗したかを含む要約を `Err` で返す
/// （pull が失敗した場合は push しない）。
pub fn sync(path: &Path) -> Result<String, String> {
    // pull でマージコミットが必要になってもエディタを開かない。
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let output = run_git(&repo.root, &["pull", "--no-edit"])?;
    let pulled = if output.status.success() {
        let summary = summarize_combined(&output);
        if summary.is_empty() {
            "pullが完了しました".to_string()
        } else {
            summary
        }
    } else {
        let summary = summarize_combined(&output);
        return Err(if summary.is_empty() {
            "pullに失敗しました".to_string()
        } else {
            format!("pullに失敗しました: {summary}")
        });
    };
    let pushed = push(path).map_err(|e| format!("pushに失敗しました: {e}"))?;
    Ok(format!("pull: {pulled}\npush: {pushed}"))
}

/// そのファイルの HEAD との unified diff テキストを返す。
///
/// ステージ済み・未ステージの両方の変更を含む。未追跡ファイルは
/// 全行追加の diff として自前で生成する（`/dev/null` に依存しない）。
/// バイナリファイルは注記文字列を返す。変更がなければ空文字列。
/// 長すぎる diff は 200KB で切り詰め、末尾に注記を付ける。
pub fn diff_text(path: &Path) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    let spec = literal_pathspec(&repo.rel_path);
    // pathspec で限定するとリネームが単なる追加に見えてしまうため全体を見る。
    let (_, entries) = status_entries(&repo.root, None)?;
    let relevant: Vec<&RawStatusEntry> =
        entries.iter().filter(|e| e.path == repo.rel_path).collect();
    let only_untracked = relevant.len() == 1 && relevant[0].x == '?' && relevant[0].y == '?';
    // リネームの場合は旧パスも diff の対象に含める。
    let mut diff_specs: Vec<String> = vec![spec];
    for entry in &relevant {
        if entry.x == 'R'
            && let Some(orig) = &entry.orig_path
        {
            diff_specs.push(literal_pathspec(orig));
        }
    }
    let diff_spec_refs: Vec<&str> = diff_specs.iter().map(|s| s.as_str()).collect();

    if only_untracked || !head_exists(&repo.root) {
        // HEAD がない場合も、作業ツリーの内容を全行追加として見せる。
        // ただしステージ済みで作業ツリーから消えたファイルは index 側の diff を使う。
        match std::fs::read(&repo.abs_path) {
            Ok(bytes) => return Ok(generated_added_diff(&repo.rel_path, &bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !only_untracked => {}
            Err(e) => return Err(format!("ファイルを読み取れませんでした: {e}")),
        }
    }

    let mut args: Vec<&str> = vec!["diff", "--no-ext-diff", "--no-textconv"];
    if head_exists(&repo.root) {
        args.push("HEAD");
    } else {
        args.push("--cached");
    }
    args.push("--");
    args.extend(&diff_spec_refs);
    let output = run_git(&repo.root, &args)?;
    if !output.status.success() {
        return Err(summarize_output(&output));
    }
    if output.stdout.contains(&0) {
        return Ok("バイナリファイルのため差分を表示できません".to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text
        .lines()
        .any(|line| line.starts_with("Binary files ") && line.ends_with(" differ"))
    {
        return Ok("バイナリファイルのため差分を表示できません".to_string());
    }
    Ok(truncate_diff(text))
}

/// diff の対象側。ソース管理パネルの「ステージ済み」「変更」に対応する。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffSide {
    /// HEAD vs インデックス（ステージ済み変更）。
    Staged,
    /// インデックス vs 作業ツリー（未ステージ変更・未追跡・競合）。
    Worktree,
}

/// 指定した側の unified diff テキストを返す。
///
/// - `Staged`: `git diff --cached`（HEADがない場合は空ツリーとの差分）。
/// - `Worktree`: `git diff`（インデックスとの差分）。未追跡ファイルは
///   全行追加の diff を自前で生成する。
///
/// バイナリファイルは注記文字列、変更がなければ空文字列。
/// 長すぎる diff は 200KB で切り詰める。
pub fn diff_text_side(path: &Path, side: DiffSide) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    let spec = literal_pathspec(&repo.rel_path);
    // pathspec で限定するとリネームが単なる追加に見えてしまうため全体を見る。
    let (_, entries) = status_entries(&repo.root, None)?;
    let relevant: Vec<&RawStatusEntry> =
        entries.iter().filter(|e| e.path == repo.rel_path).collect();
    let only_untracked = relevant.len() == 1 && relevant[0].x == '?' && relevant[0].y == '?';
    if side == DiffSide::Worktree && only_untracked {
        let bytes = std::fs::read(&repo.abs_path)
            .map_err(|e| format!("ファイルを読み取れませんでした: {e}"))?;
        return Ok(generated_added_diff(&repo.rel_path, &bytes));
    }
    // リネームの場合は旧パスも diff の対象に含める。
    let mut diff_specs: Vec<String> = vec![spec];
    for entry in &relevant {
        if entry.x == 'R'
            && let Some(orig) = &entry.orig_path
        {
            diff_specs.push(literal_pathspec(orig));
        }
    }
    run_diff(&repo.root, side, &diff_specs)
}

/// 状態が既知の場合の高速版 diff 取得（全体 status を実行しない）。
///
/// ソース管理パネルが保持している変更一覧から、未追跡かどうかと
/// リネーム旧パスが分かっているときに使う。git プロセスは
/// `git diff` の1回だけ（未追跡はファイル読み取りのみ）になる。
/// 状態が古い可能性がある場面では [`diff_text_side`] を使うこと。
pub fn diff_text_known(
    root: &Path,
    rel_path: &str,
    side: DiffSide,
    untracked: bool,
    orig_path: Option<&str>,
) -> Result<String, String> {
    let rel_path = validate_rel_path(rel_path)?;
    if side == DiffSide::Worktree && untracked {
        let bytes = std::fs::read(root.join(&rel_path))
            .map_err(|e| format!("ファイルを読み取れませんでした: {e}"))?;
        return Ok(generated_added_diff(&rel_path, &bytes));
    }
    let mut diff_specs = vec![literal_pathspec(&rel_path)];
    if let Some(orig) = orig_path {
        let orig = validate_rel_path(orig)?;
        diff_specs.push(literal_pathspec(&orig));
    }
    run_diff(root, side, &diff_specs)
}

/// `git diff` を実行し、バイナリ注記・切り詰めまで行う。
fn run_diff(root: &Path, side: DiffSide, diff_specs: &[String]) -> Result<String, String> {
    let mut args: Vec<&str> = vec!["diff", "--no-ext-diff", "--no-textconv"];
    if side == DiffSide::Staged {
        args.push("--cached");
    }
    args.push("--");
    args.extend(diff_specs.iter().map(|s| s.as_str()));
    let output = run_git(root, &args)?;
    if !output.status.success() {
        return Err(summarize_output(&output));
    }
    if output.stdout.contains(&0) {
        return Ok("バイナリファイルのため差分を表示できません".to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text
        .lines()
        .any(|line| line.starts_with("Binary files ") && line.ends_with(" differ"))
    {
        return Ok("バイナリファイルのため差分を表示できません".to_string());
    }
    Ok(truncate_diff(text))
}

/// unified diff の1行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    /// 旧ファイル側の行番号（1始まり）。追加行・ヘッダーは `None`。
    pub old_no: Option<usize>,
    /// 新ファイル側の行番号（1始まり）。削除行・ヘッダーは `None`。
    pub new_no: Option<usize>,
    /// 表示テキスト（先頭の `+`/`-`/空白は取り除き済み。
    /// ハンクヘッダー・ファイルヘッダーは原文のまま）。
    pub text: String,
}

/// unified diff 行の種別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Deleted,
    /// `@@ -a,b +c,d @@` のハンクヘッダー。
    Hunk,
    /// `diff --git` / `index` / `---` / `+++` 等のファイルヘッダー。
    Header,
    /// `\ No newline at end of file` 等の注記。
    Note,
}

/// unified diff テキストを表示用行に分解する。
///
/// ハンク内では行頭文字で種別を判定し、旧/新の行番号を進める。
/// ハンク外の行はヘッダーとしてそのまま保持する（バイナリ注記等の
/// diff でないテキストもヘッダー行として返る）。
pub fn parse_unified_diff(text: &str) -> Vec<DiffLine> {
    parse_unified_diff_limited(text, usize::MAX).0
}

/// [`parse_unified_diff`] の上限付き版。先頭 `limit` 行だけを保持し、
/// 総行数と追加／削除行数は全体分を1回の走査で数える
/// （大きな diff で全行分の文字列確保をしないため）。
/// 戻り値は (保持した行, 総行数, 追加行数, 削除行数)。
pub fn parse_unified_diff_limited(
    text: &str,
    limit: usize,
) -> (Vec<DiffLine>, usize, usize, usize) {
    let mut lines = Vec::new();
    let mut total = 0usize;
    let mut added = 0usize;
    let mut deleted = 0usize;
    // 上限を超えた行は数えるだけで保持しない（文字列確保もしない）
    macro_rules! push_line {
        ($kind:expr, $old_no:expr, $new_no:expr, $text:expr) => {{
            total += 1;
            if lines.len() < limit {
                lines.push(DiffLine {
                    kind: $kind,
                    old_no: $old_no,
                    new_no: $new_no,
                    text: $text.to_string(),
                });
            }
        }};
    }
    let mut old_no = 0usize;
    let mut new_no = 0usize;
    let mut in_hunk = false;
    // ハンクで残っている旧/新の行数（0になったらハンク終了）
    let mut old_left = 0usize;
    let mut new_left = 0usize;
    for raw in text.lines() {
        if let Some((old_start, old_count, new_start, new_count)) = parse_hunk_header(raw) {
            old_no = old_start;
            new_no = new_start;
            old_left = old_count;
            new_left = new_count;
            in_hunk = true;
            push_line!(DiffLineKind::Hunk, None, None, raw);
            continue;
        }
        if raw.starts_with('\\') {
            // ハンク行数を消費し終えた直後にも現れるので先に判定する
            push_line!(DiffLineKind::Note, None, None, raw);
            continue;
        }
        if in_hunk {
            if let Some(rest) = raw.strip_prefix('+') {
                added += 1;
                push_line!(DiffLineKind::Added, None, Some(new_no), rest);
                new_no += 1;
                new_left = new_left.saturating_sub(1);
            } else if let Some(rest) = raw.strip_prefix('-') {
                deleted += 1;
                push_line!(DiffLineKind::Deleted, Some(old_no), None, rest);
                old_no += 1;
                old_left = old_left.saturating_sub(1);
            } else {
                // 文脈行（先頭空白）。空行は空白が省略された文脈行として扱う。
                let rest = raw.strip_prefix(' ').unwrap_or(raw);
                push_line!(DiffLineKind::Context, Some(old_no), Some(new_no), rest);
                old_no += 1;
                new_no += 1;
                old_left = old_left.saturating_sub(1);
                new_left = new_left.saturating_sub(1);
            }
            if old_left == 0 && new_left == 0 {
                in_hunk = false;
            }
            continue;
        }
        push_line!(DiffLineKind::Header, None, None, raw);
    }
    (lines, total, added, deleted)
}

/// `git diff --numstat -z`（ステージ済みは `--cached`）を
/// パス → (追加, 削除) に分解する。バイナリは (None, None)。
/// 失敗時は空（統計なしで一覧だけ表示する）。
fn numstat(root: &Path, cached: bool) -> HashMap<String, (Option<usize>, Option<usize>)> {
    let mut args: Vec<&str> = vec!["diff", "--numstat", "-z", "--no-ext-diff", "--no-textconv"];
    if cached {
        args.push("--cached");
    }
    let Ok(output) = run_git(root, &args) else {
        return HashMap::new();
    };
    if !output.status.success() {
        return HashMap::new();
    }
    parse_numstat_z(&output.stdout)
}

/// numstat `-z` 出力の解析。通常は `追加\t削除\tパス\0`、
/// リネームは `追加\t削除\t\0旧パス\0新パス\0`（新パスをキーにする）、
/// バイナリは `-\t-\tパス\0`。
fn parse_numstat_z(stdout: &[u8]) -> HashMap<String, (Option<usize>, Option<usize>)> {
    let text = String::from_utf8_lossy(stdout);
    let mut tokens = text.split('\0');
    let mut map = HashMap::new();
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let mut parts = token.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let stats = (added.parse().ok(), deleted.parse().ok());
        if path.is_empty() {
            // リネーム: 次の2トークンが旧パス・新パス
            let _old = tokens.next();
            if let Some(new_path) = tokens.next()
                && !new_path.is_empty()
            {
                map.insert(new_path.to_string(), stats);
            }
        } else {
            map.insert(path.to_string(), stats);
        }
    }
    map
}

fn stats_for(
    map: &HashMap<String, (Option<usize>, Option<usize>)>,
    path: &str,
) -> (Option<usize>, Option<usize>) {
    map.get(path).copied().unwrap_or((None, None))
}

/// 未追跡ファイルの行数（全行追加として表示する用）。
/// バイナリ（NUL含む）・大きすぎるファイル・読み取り失敗は `None`。
fn count_file_lines(path: &Path) -> Option<usize> {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    if bytes.is_empty() {
        return Some(0);
    }
    let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
    Some(if bytes.ends_with(b"\n") {
        newlines
    } else {
        newlines + 1
    })
}

// ---------------------------------------------------------------------------
// 内部ヘルパー
// ---------------------------------------------------------------------------

struct Repo {
    root: PathBuf,
    rel_path: String,
    abs_path: PathBuf,
}

/// ファイルの属するリポジトリを特定する。リポジトリ外・git不在なら `None`。
///
/// まず祖先ディレクトリの `.git`（ディレクトリ／worktreeのファイル）を
/// 自前で探す（プロセス起動なしで速い）。見つからなければ
/// `git rev-parse --show-toplevel` にフォールバックする
/// （GIT_DIR指定や core.worktree 等の特殊構成用）。
fn locate(path: &Path) -> Option<Repo> {
    let abs_path = absolutize(path)?;
    if let Some(root) = find_git_root(&abs_path) {
        let rel_path = relative_slash_path(&root, &abs_path)?;
        return Some(Repo {
            root,
            rel_path,
            abs_path,
        });
    }
    let dir = existing_dir(&abs_path)?;
    let output = run_git(&dir, &["rev-parse", "--show-toplevel"]).ok()?;
    if !output.status.success() {
        return None;
    }
    let root_text = String::from_utf8_lossy(&output.stdout);
    let root_line = root_text.lines().next()?.trim();
    if root_line.is_empty() {
        return None;
    }
    let root = PathBuf::from(root_line);
    let rel_path = relative_slash_path(&root, &abs_path)?;
    Some(Repo {
        root,
        rel_path,
        abs_path,
    })
}

/// ファイル／フォルダが属するリポジトリのルート（プロセス起動なし）。
/// エクスプローラーの起点決定用。
pub fn repo_root_for(path: &Path) -> Option<PathBuf> {
    let abs_path = absolutize(path)?;
    find_git_root(&abs_path)
}

/// 渡されたパス群のうち、`.gitignore` 等で無視対象になっているものを返す。
///
/// エクスプローラーで灰色表示するための判定。`git check-ignore --stdin -z`
/// にまとめて渡すので、階層ごとの `.gitignore`・否定パターン・
/// グローバルignore（`core.excludesFile`）・`.git/info/exclude` まで
/// git 本体の判定そのままになる。追跡済みファイルは（パターンに一致しても）
/// 返らない。リポジトリ外のパスや git 未インストール時は空になる。
///
/// パスはリポジトリごとにグループ化して判定するので、リポジトリの
/// サブフォルダを起点にしていても、親フォルダ配下にリポジトリが
/// あってもよい。戻り値は入力した `PathBuf` そのもの（表記を変えない）。
pub fn ignored_paths(paths: &[PathBuf]) -> HashSet<PathBuf> {
    // リポジトリルート → (gitへ渡す相対パス, 元のパス) の一覧。
    // 同じ親フォルダの探索結果はキャッシュする（表示件数が多い場合用）。
    let mut by_root: HashMap<PathBuf, Vec<(String, PathBuf)>> = HashMap::new();
    let mut root_cache: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    for path in paths {
        let Some(abs_path) = absolutize(path) else {
            continue;
        };
        let cache_key = if abs_path.is_dir() {
            abs_path.clone()
        } else {
            match abs_path.parent() {
                Some(parent) => parent.to_path_buf(),
                None => continue,
            }
        };
        let root = root_cache
            .entry(cache_key)
            .or_insert_with(|| find_git_root(&abs_path))
            .clone();
        let Some(root) = root else {
            continue;
        };
        let Some(rel) = relative_slash_path(&root, &abs_path) else {
            continue;
        };
        if rel == "." {
            // リポジトリルート自身は無視対象にしない。
            continue;
        }
        // フォルダは末尾に `/` を付け、`target/` のような
        // フォルダ限定パターンに確実に一致させる。
        let spec = if abs_path.is_dir() {
            format!("{rel}/")
        } else {
            rel
        };
        by_root.entry(root).or_default().push((spec, path.clone()));
    }

    let mut ignored = HashSet::new();
    for (root, entries) in by_root {
        let mut input = Vec::new();
        for (spec, _) in &entries {
            input.extend_from_slice(spec.as_bytes());
            input.push(0);
        }
        let Some(output) = run_git_stdin(&root, &["check-ignore", "--stdin", "-z"], &input) else {
            continue;
        };
        // 終了コード 0 = 一致あり、1 = 一致なし。128 等はエラーとして無視。
        if !matches!(output.status.code(), Some(0 | 1)) {
            continue;
        }
        let matched: HashSet<String> = output
            .stdout
            .split(|b| *b == 0)
            .filter(|chunk| !chunk.is_empty())
            .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
            .collect();
        for (spec, original) in entries {
            if matched.contains(&spec) {
                ignored.insert(original);
            }
        }
    }
    ignored
}

/// 祖先を遡って `.git` を持つディレクトリ（リポジトリルート）を探す。
fn find_git_root(abs_path: &Path) -> Option<PathBuf> {
    let mut dir = if abs_path.is_dir() {
        abs_path.to_path_buf()
    } else {
        abs_path.parent()?.to_path_buf()
    };
    loop {
        let git_marker = dir.join(".git");
        if git_marker.is_dir() {
            // HEAD がなければ壊れた／無関係な .git として扱わない
            if git_marker.join("HEAD").exists() {
                return Some(dir);
            }
        } else if git_marker.is_file() {
            // worktree / submodule: `gitdir: <path>` 形式
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// リポジトリの git ディレクトリ（`.git` 本体）を返す。
/// worktree の `.git` ファイル（`gitdir: ...`）も解決する。
fn git_dir(root: &Path) -> Option<PathBuf> {
    let marker = root.join(".git");
    if marker.is_dir() {
        return Some(marker);
    }
    let text = std::fs::read_to_string(&marker).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim();
    let target = PathBuf::from(target);
    Some(if target.is_absolute() {
        target
    } else {
        root.join(target)
    })
}

fn ensure_file(repo: &Repo) -> Result<(), String> {
    if repo.rel_path == "." {
        Err("ファイルを指定してください".to_string())
    } else {
        Ok(())
    }
}

/// 相対パスを絶対パス化し、存在する範囲でシンボリックリンクを解決する。
/// ファイル自体が存在しなくてもよい。
fn absolutize(path: &Path) -> Option<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };

    // 存在する最深の祖先を canonicalize し、残りを字句的に継ぎ足す。
    let mut ancestor: &Path = &joined;
    loop {
        if let Ok(canon) = std::fs::canonicalize(ancestor) {
            let mut result = strip_verbatim_prefix(canon);
            if let Ok(rest) = joined.strip_prefix(ancestor) {
                for component in rest.components() {
                    match component {
                        Component::Normal(name) => result.push(name),
                        Component::CurDir => {}
                        Component::ParentDir => {
                            result.pop();
                        }
                        Component::RootDir | Component::Prefix(_) => {}
                    }
                }
            }
            return Some(result);
        }
        ancestor = ancestor.parent()?;
    }
}

/// Windows の `\\?\` verbatim プレフィックスを取り除く（git の出力と揃えるため）。
#[cfg(windows)]
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

#[cfg(not(windows))]
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

/// git 実行の起点になる、実在するディレクトリを返す。
fn existing_dir(abs_path: &Path) -> Option<PathBuf> {
    let mut candidate = if abs_path.is_dir() {
        abs_path.to_path_buf()
    } else {
        abs_path.parent()?.to_path_buf()
    };
    loop {
        if candidate.is_dir() {
            return Some(candidate);
        }
        candidate = candidate.parent()?.to_path_buf();
    }
}

/// `root` から `abs_path` への相対パスを `/` 区切りで返す。
/// `abs_path` がルート自身なら `"."`、ルート配下でなければ `None`。
fn relative_slash_path(root: &Path, abs_path: &Path) -> Option<String> {
    let root_text = slash_text(root);
    let root_text = root_text.trim_end_matches('/');
    let abs_text = slash_text(abs_path);

    if root_text.is_empty() {
        // ルートが "/" の場合。
        let rel = abs_text.trim_start_matches('/');
        return Some(if rel.is_empty() {
            ".".to_string()
        } else {
            rel.to_string()
        });
    }
    if path_eq(&abs_text, root_text) {
        return Some(".".to_string());
    }
    let prefix = format!("{root_text}/");
    if let Some(rest) = strip_path_prefix(&abs_text, &prefix) {
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
    }
    None
}

#[cfg(windows)]
fn slash_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(not(windows))]
fn slash_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// パス文字列の等価判定（Windowsでは大文字小文字を区別しない）。
#[cfg(windows)]
fn path_eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(not(windows))]
fn path_eq(a: &str, b: &str) -> bool {
    a == b
}

#[cfg(windows)]
fn strip_path_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    // ASCII範囲のプレフィックス（ドライブレター等）を想定した単純な判定。
    // 非ASCII部分はバイト列が一致する場合のみ通る。
    let (text_bytes, prefix_bytes) = (text.as_bytes(), prefix.as_bytes());
    if text_bytes.len() < prefix_bytes.len() {
        return None;
    }
    if text_bytes[..prefix_bytes.len()].eq_ignore_ascii_case(prefix_bytes) {
        // プレフィックス末尾は '/' なので文字境界になる。
        text.get(prefix.len()..)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn strip_path_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.strip_prefix(prefix)
}

/// glob として解釈されないよう literal pathspec にする。
fn literal_pathspec(rel_path: &str) -> String {
    format!(":(literal){rel_path}")
}

/// `git status --porcelain=v1 -z` の1エントリ。
struct RawStatusEntry {
    /// インデックス側の状態文字。
    x: char,
    /// 作業ツリー側の状態文字。
    y: char,
    /// リポジトリルート相対パス（リネーム／コピーでは新しいパス）。
    path: String,
    /// リネーム／コピーの旧パス。
    orig_path: Option<String>,
}

/// `git status --porcelain=v1 -z --branch --untracked-files=all` を実行して解析する。
/// `spec` を渡すとそのパスに限定する。
fn status_entries(
    root: &Path,
    spec: Option<&str>,
) -> Result<(Option<String>, Vec<RawStatusEntry>), String> {
    let mut args: Vec<&str> = vec![
        "status",
        "--porcelain=v1",
        "-z",
        "--branch",
        "--untracked-files=all",
    ];
    if let Some(spec) = spec {
        args.push("--");
        args.push(spec);
    }
    let output = run_git(root, &args)?;
    if !output.status.success() {
        return Err(summarize_output(&output));
    }
    Ok(parse_status_z(&output.stdout))
}

/// リネームの新旧両パスを返す（リネームでなければそのパスだけ）。
/// pathspec で限定した status ではリネームが追加に見えるため全体を見る。
fn rename_counterparts(root: &Path, rel_path: &str) -> Vec<String> {
    let mut paths = vec![rel_path.to_string()];
    if let Ok((_, entries)) = status_entries(root, None) {
        for entry in entries {
            if entry.x != 'R' {
                continue;
            }
            let Some(orig) = entry.orig_path else {
                continue;
            };
            if entry.path == rel_path && !paths.contains(&orig) {
                paths.push(orig);
            } else if orig == rel_path && !paths.contains(&entry.path) {
                paths.push(entry.path);
            }
        }
    }
    paths
}

/// porcelain v1 `-z` 出力を (ブランチ行, エントリ一覧) に分解する。
///
/// `-z` ではパスはクォートされず NUL 区切りになり、リネーム／コピーは
/// `XY <新しいパス>\0<旧パス>\0` の順（`->` なし）で現れる。
fn parse_status_z(stdout: &[u8]) -> (Option<String>, Vec<RawStatusEntry>) {
    let text = String::from_utf8_lossy(stdout);
    let mut tokens = text.split('\0');
    let mut branch_line = None;
    let mut entries = Vec::new();
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        if let Some(rest) = token.strip_prefix("## ") {
            branch_line = Some(rest.to_string());
            continue;
        }
        let bytes = token.as_bytes();
        if bytes.len() < 4 || bytes[2] != b' ' {
            continue;
        }
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let path = token[3..].to_string();
        let orig_path = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            tokens.next().map(|s| s.to_string())
        } else {
            None
        };
        entries.push(RawStatusEntry {
            x,
            y,
            path,
            orig_path,
        });
    }
    (branch_line, entries)
}

/// ブランチ行（例: `main...origin/main [ahead 1, behind 2]`）から
/// (ahead, behind) を取り出す。記載がなければ0。
fn parse_ahead_behind(branch_line: &str) -> (usize, usize) {
    // ブランチ名・上流名には空白が含まれないため、[...] の中だけを見る。
    let bracket = branch_line.split('[').nth(1).unwrap_or("");
    let count_after = |label: &str| -> usize {
        bracket
            .find(label)
            .and_then(|i| {
                let digits: String = bracket[i + label.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                digits.parse().ok()
            })
            .unwrap_or(0)
    };
    (count_after("ahead "), count_after("behind "))
}

/// porcelain の XY が競合状態か。
fn is_conflict(x: char, y: char) -> bool {
    matches!(
        (x, y),
        ('D', 'D') | ('A', 'U') | ('U', 'D') | ('U', 'A') | ('D', 'U') | ('A', 'A') | ('U', 'U')
    )
}

/// リポジトリを特定し、`rel_path` がリポジトリ内を指すことを検証する。
fn locate_for_rel(path: &Path, rel_path: &str) -> Result<(Repo, String), String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let rel_path = validate_rel_path(rel_path)?;
    Ok((repo, rel_path))
}

/// ルート相対パス（`/` 区切り）を検証する。
/// 絶対パス、`..` や `.` の成分、空の成分（`//`・先頭／末尾の `/`）は `Err`。
fn validate_rel_path(rel_path: &str) -> Result<String, String> {
    let invalid = rel_path.is_empty()
        || rel_path.contains('\0')
        || rel_path
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..");
    #[cfg(windows)]
    let invalid = invalid || rel_path.contains('\\') || rel_path.as_bytes().get(1) == Some(&b':');
    if invalid {
        Err(format!("不正な相対パスです: {rel_path}"))
    } else {
        Ok(rel_path.to_string())
    }
}

/// そのパスが HEAD のツリーに存在するか。
fn path_in_head(root: &Path, rel_path: &str) -> bool {
    if !head_exists(root) {
        return false;
    }
    let spec = literal_pathspec(rel_path);
    run_git(root, &["ls-tree", "-z", "--name-only", "HEAD", "--", &spec])
        .map(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .split('\0')
                    .any(|p| p == rel_path)
        })
        .unwrap_or(false)
}

/// そのパスがインデックスに存在するか（ステージ済み削除では存在しない）。
fn path_in_index(root: &Path, rel_path: &str) -> bool {
    let spec = literal_pathspec(rel_path);
    run_git(root, &["ls-files", "-z", "--", &spec])
        .map(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .split('\0')
                    .any(|p| p == rel_path)
        })
        .unwrap_or(false)
}

/// ステージ済み変更があるか。
fn has_staged_changes(root: &Path) -> Result<bool, String> {
    let output = run_git(root, &["diff", "--cached", "--quiet"])?;
    match output.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(summarize_output(&output)),
    }
}

/// 作業ツリーのファイルを削除する。対象の親ディレクトリが
/// シンボリックリンク等でリポジトリ外を指している場合は `Err`。
/// ファイルが既にない場合は何もしない。ディレクトリは削除しない。
fn remove_worktree_file(root: &Path, rel_path: &str) -> Result<(), String> {
    let target = root.join(rel_path);
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_dir() => {
            return Err(format!("ディレクトリは削除できません: {rel_path}"));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("ファイルを確認できませんでした: {e}")),
    }
    let root_canon = strip_verbatim_prefix(
        std::fs::canonicalize(root)
            .map_err(|e| format!("リポジトリを確認できませんでした: {e}"))?,
    );
    let parent = target
        .parent()
        .ok_or_else(|| format!("不正な相対パスです: {rel_path}"))?;
    let parent_canon = strip_verbatim_prefix(
        std::fs::canonicalize(parent)
            .map_err(|e| format!("ファイルを確認できませんでした: {e}"))?,
    );
    if parent_canon != root_canon && !parent_canon.starts_with(&root_canon) {
        return Err(format!(
            "リポジトリ外のファイルは削除できません: {rel_path}"
        ));
    }
    std::fs::remove_file(&target).map_err(|e| format!("ファイルを削除できませんでした: {e}"))
}

/// diff テキストの上限（バイト）。
const DIFF_MAX_BYTES: usize = 200 * 1024;

/// 未追跡ファイル用の「全行追加」unified diff を自前で生成する。
fn generated_added_diff(rel_path: &str, bytes: &[u8]) -> String {
    if bytes.contains(&0) {
        return "バイナリファイルのため差分を表示できません".to_string();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return "バイナリファイルのため差分を表示できません".to_string();
    };
    let ends_with_newline = text.ends_with('\n');
    let mut lines: Vec<&str> = text.split('\n').collect();
    if ends_with_newline || text.is_empty() {
        lines.pop();
    }
    let new_start = if lines.is_empty() { 0 } else { 1 };
    let mut out = format!(
        "diff --git a/{rel_path} b/{rel_path}\n--- /dev/null\n+++ b/{rel_path}\n@@ -0,0 +{new_start},{} @@\n",
        lines.len()
    );
    for line in &lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    if !ends_with_newline && !lines.is_empty() {
        out.push_str("\\ No newline at end of file\n");
    }
    truncate_diff(out)
}

/// 長すぎる diff を上限で切り詰め、注記を付ける。
fn truncate_diff(text: String) -> String {
    if text.len() <= DIFF_MAX_BYTES {
        return text;
    }
    let mut end = DIFF_MAX_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n…（差分が長すぎるため {DIFF_MAX_BYTES} バイトで切り詰めました）\n",
        &text[..end]
    )
}

/// ブランチ名。detached HEAD では短縮ハッシュ、取得不能なら空文字列。
/// `.git/HEAD` を直接読む（プロセス起動なし。初回コミット前でも読める）。
fn branch_name(root: &Path) -> String {
    if let Some(dir) = git_dir(root)
        && let Ok(head) = std::fs::read_to_string(dir.join("HEAD"))
    {
        let head = head.trim();
        if let Some(reference) = head.strip_prefix("ref:") {
            let reference = reference.trim();
            return reference
                .strip_prefix("refs/heads/")
                .unwrap_or(reference)
                .to_string();
        }
        if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) {
            return head[..7].to_string();
        }
    }
    // 特殊構成（.git が読めない等）だけ git に聞く
    if let Ok(name) = run_git_ok(root, &["symbolic-ref", "--short", "-q", "HEAD"])
        && !name.is_empty()
    {
        return name;
    }
    run_git_ok(root, &["rev-parse", "--short", "HEAD"]).unwrap_or_default()
}

/// そのファイルの (dirty, untracked) を返す。
fn status_flags(repo: &Repo) -> Result<(bool, bool), String> {
    let spec = literal_pathspec(&repo.rel_path);
    let output = run_git(&repo.root, &["status", "--porcelain", "--", &spec])?;
    if !output.status.success() {
        return Err(summarize_output(&output));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut dirty = false;
    let mut untracked = false;
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        dirty = true;
        if line.starts_with("??") {
            untracked = true;
        }
    }
    Ok((dirty, untracked))
}

fn head_exists(root: &Path) -> bool {
    if let Some(dir) = git_dir(root)
        && let Ok(head) = std::fs::read_to_string(dir.join("HEAD"))
    {
        let head = head.trim();
        if let Some(reference) = head.strip_prefix("ref:") {
            let reference = reference.trim();
            // worktree では参照が commondir 側にある
            let common = std::fs::read_to_string(dir.join("commondir"))
                .map(|text| {
                    let target = PathBuf::from(text.trim());
                    if target.is_absolute() {
                        target
                    } else {
                        dir.join(target)
                    }
                })
                .unwrap_or_else(|_| dir.clone());
            if common.join(reference).exists() {
                return true;
            }
            if let Ok(packed) = std::fs::read_to_string(common.join("packed-refs")) {
                return packed
                    .lines()
                    .any(|line| line.split_whitespace().nth(1) == Some(reference));
            }
            return false;
        }
        return head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit());
    }
    run_git(root, &["rev-parse", "--verify", "-q", "HEAD"])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn validate_revision(hash: &str) -> Result<(), String> {
    let invalid = hash.is_empty()
        || hash.starts_with('-')
        || hash.contains("..")
        || hash.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, ':' | '?' | '*' | '[' | '\\')
        });
    if invalid {
        Err(format!("不正なコミット指定です: {hash}"))
    } else {
        Ok(())
    }
}

fn run_remote(path: &Path, command: &str, done_message: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let output = run_git(&repo.root, &[command])?;
    let summary = summarize_combined(&output);
    if output.status.success() {
        Ok(if summary.is_empty() {
            done_message.to_string()
        } else {
            summary
        })
    } else if summary.is_empty() {
        Err(format!("git {command} に失敗しました"))
    } else {
        Err(summary)
    }
}

/// 共通設定済みの git コマンドを組み立てる。
fn git_command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        // 日本語ファイル名が "\346\227..." のようにクォートされるのを防ぐ。
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .current_dir(dir)
        // 認証プロンプトで固まらないようにする（push/pull が失敗として返る）。
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // GUIから呼んだときにコンソールウィンドウを出さない。
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// git コマンドを実行する。起動自体に失敗した場合（git未インストール等）は `Err`。
fn run_git(dir: &Path, args: &[&str]) -> Result<Output, String> {
    git_command(dir, args)
        .output()
        .map_err(|e| format!("gitコマンドを実行できませんでした: {e}"))
}

/// 標準入力へ `input` を流し込んで git コマンドを実行する。
/// 起動・書き込みに失敗した場合は `None`（check-ignore 用、失敗は無視してよい）。
fn run_git_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Option<Output> {
    let mut child = git_command(dir, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    // 入力がパイプバッファを超えても詰まらないよう、書き込みは別スレッドで。
    let mut stdin = child.stdin.take()?;
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let output = child.wait_with_output().ok()?;
    let _ = writer.join();
    Some(output)
}

/// git コマンドを実行し、成功時は標準出力（前後の空白を除去）を返す。
fn run_git_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = run_git(dir, args)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(summarize_output(&output))
    }
}

/// 失敗時の要約。stderr を優先し、なければ stdout を使う。
fn summarize_output(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let summary = summarize_text(&stderr);
    if !summary.is_empty() {
        return summary;
    }
    summarize_text(&String::from_utf8_lossy(&output.stdout))
}

/// stdout と stderr を合わせた要約（push/pull の成功時など）。
fn summarize_combined(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}");
    summarize_text(&combined)
}

/// 空行を除き、末尾15行・最大1500文字程度に切り詰める。
fn summarize_text(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(|line| line.trim_end())
        .filter(|line| !line.trim().is_empty())
        .collect();
    let tail = &lines[lines.len().saturating_sub(15)..];
    let joined = tail.join("\n");
    let char_count = joined.chars().count();
    if char_count > 1500 {
        let skipped: String = joined.chars().skip(char_count - 1500).collect();
        format!("…{skipped}")
    } else {
        joined
    }
}

/// `@@ -a,b +c,d @@` 形式のハンクヘッダーを (旧開始, 旧行数, 新開始, 新行数) に分解する。
fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, new) = rest.split_once(" +")?;
    let new = new.split(" @@").next()?;
    let (old_start, old_count) = parse_range(old)?;
    let (new_start, new_count) = parse_range(new)?;
    Some((old_start, old_count, new_start, new_count))
}

fn parse_range(text: &str) -> Option<(usize, usize)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// 削除マーカーを付ける。`next_idx` は削除位置の直後の行の0始まりインデックス。
fn mark_deleted(
    result: &mut HashMap<usize, DiffKind>,
    next_idx: usize,
    total_lines: Option<usize>,
) {
    let idx = match total_lines {
        Some(0) => return,
        Some(total) => next_idx.min(total - 1),
        None => next_idx,
    };
    // 追加・変更が既に付いている行はそちらを優先する。
    result.entry(idx).or_insert(DiffKind::Deleted);
}

/// 現在のファイルの行数。ファイルがなければ `Some(0)`、読めなければ `None`。
/// テスト専用の `diff_lines` からのみ使用。
#[cfg(test)]
fn current_line_count(path: &Path) -> Option<usize> {
    match std::fs::read(path) {
        Ok(bytes) => {
            if bytes.is_empty() {
                Some(0)
            } else {
                let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
                Some(if bytes.ends_with(b"\n") {
                    newlines
                } else {
                    newlines + 1
                })
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(0),
        Err(_) => None,
    }
}

/// Unix秒を UTC+9 の日時文字列にして既定コミットメッセージを作る。
fn format_jst(unix_secs: i64, file_name: &str) -> String {
    let jst = unix_secs + 9 * 3600;
    let days = jst.div_euclid(86_400);
    let secs_of_day = jst.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let name = if file_name.trim().is_empty() {
        "無題"
    } else {
        file_name.trim()
    };
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} {name} を更新")
}

/// 1970-01-01 からの日数を (年, 月, 日) に変換する（うるう年対応）。
/// Howard Hinnant の civil_from_days アルゴリズム。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097); // [0, 146096]
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153; // [0, 11]、3月始まり
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// テスト用の一時ディレクトリ（Dropで削除）。
    struct TempDir {
        dir: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "sagami-code-git-test-{}-{n}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("一時ディレクトリを作成できる");
            Self { dir }
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.dir.join(rel)
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let path = self.path(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("親ディレクトリを作成できる");
            }
            std::fs::write(&path, content).expect("ファイルを書ける");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// テスト用に git を実行し、成功を前提に標準出力を返す。
    fn exec_git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("gitを実行できる");
        assert!(
            output.status.success(),
            "git {args:?} が失敗: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// ローカル設定済みの git リポジトリを初期化する。
    fn init_repo(dir: &Path) {
        exec_git(dir, &["init", "-b", "main"]);
        exec_git(dir, &["config", "user.email", "test@example.com"]);
        exec_git(dir, &["config", "user.name", "Test User"]);
        exec_git(dir, &["config", "commit.gpgsign", "false"]);
        exec_git(dir, &["config", "core.autocrlf", "false"]);
    }

    #[test]
    fn info_auto_commit_history_show() {
        // リポジトリ外では None / Err / 空。
        let plain = TempDir::new();
        let outside = plain.write("memo.txt", "hello\n");
        assert_eq!(info_for(&outside), None);
        assert!(auto_commit(&outside, "x").is_err());
        assert!(history(&outside, 10).is_err());
        assert!(diff_lines(&outside).is_empty());

        let repo = TempDir::new();
        init_repo(&repo.dir);
        let memo = repo.write("notes/memo.txt", "one\ntwo\nthree\n");

        // 初回コミット前: ブランチ名が取れ、未追跡で dirty。
        let info = info_for(&memo).expect("リポジトリ内");
        assert_eq!(
            info.root,
            std::fs::canonicalize(&repo.dir).expect("canonicalize")
        );
        assert_eq!(info.rel_path, "notes/memo.txt");
        assert_eq!(info.branch, "main");
        assert!(info.dirty);
        assert!(info.untracked);
        assert!(history(&memo, 10).expect("履歴").is_empty());
        assert!(diff_lines(&memo).is_empty());

        // 初回コミット。
        let result = auto_commit(&memo, "初回コミット").expect("コミットできる");
        let short = exec_git(&repo.dir, &["rev-parse", "--short", "HEAD"]);
        assert!(result.contains(&short), "結果に短縮ハッシュ: {result}");
        let info = info_for(&memo).expect("リポジトリ内");
        assert!(!info.dirty);
        assert!(!info.untracked);

        // 変更なし。
        assert_eq!(
            auto_commit(&memo, "何も変わっていない").expect("変更なし"),
            "変更なし"
        );

        // 他のファイルの変更を巻き込まない。
        let other = repo.write("other.txt", "other v1\n");
        auto_commit(&other, "other追加").expect("otherをコミット");
        repo.write("other.txt", "other v2\n");
        repo.write("notes/memo.txt", "one\nTWO\nthree\n");
        auto_commit(&memo, "twoを更新").expect("memoだけコミット");
        assert!(info_for(&other).expect("リポジトリ内").dirty);
        assert!(!info_for(&memo).expect("リポジトリ内").dirty);
        let committed_other = exec_git(&repo.dir, &["show", "HEAD:other.txt"]);
        assert_eq!(committed_other, "other v1");

        // 履歴（新しい順、limit適用）。
        let commits = history(&memo, 10).expect("履歴");
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "twoを更新");
        assert_eq!(commits[1].subject, "初回コミット");
        assert_eq!(commits[0].date.len(), "2026-12-14 18:50".len());
        assert_eq!(history(&memo, 1).expect("履歴").len(), 1);
        assert!(history(&memo, 0).expect("履歴").is_empty());

        // 過去の内容の取得。
        assert_eq!(
            show_at(&memo, &commits[1].hash).expect("初回内容"),
            "one\ntwo\nthree\n"
        );
        assert_eq!(
            show_at(&memo, &commits[0].hash).expect("最新内容"),
            "one\nTWO\nthree\n"
        );
        // 存在しないハッシュ・その時点で無いファイルは Err。
        assert!(show_at(&memo, "0000000000000000000000000000000000000000").is_err());
        let later = repo.write("later.txt", "later\n");
        auto_commit(&later, "later追加").expect("laterをコミット");
        assert!(show_at(&later, &commits[1].hash).is_err());
        // オプション注入のような指定も Err。
        assert!(show_at(&memo, "--upload-pack=touch pwned").is_err());
    }

    #[test]
    fn diff_lines_kinds() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let memo = repo.write("memo.txt", "a\nb\nc\nd\ne\nf\ng\nh\n");
        auto_commit(&memo, "初回").expect("コミット");
        assert!(diff_lines(&memo).is_empty());

        // b を変更、d の後に X を追加、f を削除。
        repo.write("memo.txt", "a\nB\nc\nd\nX\ne\ng\nh\n");
        let diff = diff_lines(&memo);
        assert_eq!(diff.len(), 3, "{diff:?}");
        assert_eq!(diff.get(&1), Some(&DiffKind::Modified));
        assert_eq!(diff.get(&4), Some(&DiffKind::Added));
        // 削除された f は直後の行 g（インデックス6）に付く。
        assert_eq!(diff.get(&6), Some(&DiffKind::Deleted));

        // 末尾の行を削除した場合は最終行に付く。
        auto_commit(&memo, "更新").expect("コミット");
        repo.write("memo.txt", "a\nB\nc\nd\nX\ne\ng\n");
        let diff = diff_lines(&memo);
        assert_eq!(diff.len(), 1, "{diff:?}");
        assert_eq!(diff.get(&6), Some(&DiffKind::Deleted));

        // 先頭の行を削除した場合は先頭行に付く。
        auto_commit(&memo, "末尾削除").expect("コミット");
        repo.write("memo.txt", "B\nc\nd\nX\ne\ng\n");
        let diff = diff_lines(&memo);
        assert_eq!(diff.len(), 1, "{diff:?}");
        assert_eq!(diff.get(&0), Some(&DiffKind::Deleted));

        // ファイル自体が削除されたら空（付ける行がない）。
        std::fs::remove_file(&memo).expect("削除できる");
        assert!(diff_lines(&memo).is_empty());
        let info = info_for(&memo).expect("リポジトリ内");
        assert!(info.dirty);
        assert!(!info.untracked);
        // 削除も auto_commit できる。
        auto_commit(&memo, "memo削除").expect("削除をコミット");
        assert!(!info_for(&memo).expect("リポジトリ内").dirty);
    }

    #[test]
    fn detached_head_branch_is_short_hash() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let memo = repo.write("memo.txt", "hello\n");
        auto_commit(&memo, "初回").expect("コミット");
        exec_git(&repo.dir, &["checkout", "--detach", "HEAD"]);
        let short = exec_git(&repo.dir, &["rev-parse", "--short", "HEAD"]);
        assert_eq!(info_for(&memo).expect("リポジトリ内").branch, short);
    }

    #[test]
    fn show_at_binary_is_error() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let bin = repo.path("data.bin");
        std::fs::write(&bin, [0x00_u8, 0x01, 0x02, 0x00]).expect("バイナリを書ける");
        exec_git(&repo.dir, &["add", "--", "data.bin"]);
        exec_git(&repo.dir, &["commit", "-m", "binary"]);
        let hash = exec_git(&repo.dir, &["rev-parse", "HEAD"]);
        assert!(show_at(&bin, &hash).is_err());
    }

    #[test]
    fn push_and_pull_with_local_remote() {
        let base = TempDir::new();
        let bare = base.path("remote.git");
        std::fs::create_dir_all(&bare).expect("bare用ディレクトリ");
        exec_git(&bare, &["init", "--bare", "-b", "main"]);

        let repo = TempDir::new();
        init_repo(&repo.dir);
        let memo = repo.write("memo.txt", "v1\n");
        auto_commit(&memo, "v1").expect("コミット");
        exec_git(
            &repo.dir,
            &["remote", "add", "origin", &bare.to_string_lossy()],
        );
        exec_git(&repo.dir, &["push", "-u", "origin", "main"]);

        // push: ローカルの新コミットがリモートへ届く。
        repo.write("memo.txt", "v2\n");
        auto_commit(&memo, "v2").expect("コミット");
        let pushed = push(&memo).expect("pushできる");
        assert!(!pushed.is_empty());
        assert_eq!(exec_git(&bare, &["show", "main:memo.txt"]), "v2");

        // pull: 別クローンの変更を取り込める。
        let clone_dir = base.path("clone");
        exec_git(
            &base.dir,
            &[
                "clone",
                &bare.to_string_lossy(),
                &clone_dir.to_string_lossy(),
            ],
        );
        exec_git(&clone_dir, &["config", "user.email", "test@example.com"]);
        exec_git(&clone_dir, &["config", "user.name", "Test User"]);
        exec_git(&clone_dir, &["config", "commit.gpgsign", "false"]);
        std::fs::write(clone_dir.join("memo.txt"), "v3\n").expect("書ける");
        exec_git(&clone_dir, &["commit", "-am", "v3"]);
        exec_git(&clone_dir, &["push"]);

        let pulled = pull(&memo).expect("pullできる");
        assert!(!pulled.is_empty());
        assert_eq!(std::fs::read_to_string(&memo).expect("読める"), "v3\n");

        // リポジトリ外は Err。
        let plain = TempDir::new();
        let outside = plain.write("memo.txt", "x\n");
        assert!(push(&outside).is_err());
        assert!(pull(&outside).is_err());
    }

    fn has_change(status: &RepoStatus, rel_path: &str, kind: char, staged: bool) -> bool {
        status
            .changes
            .iter()
            .any(|c| c.rel_path == rel_path && c.status == kind && c.staged == staged)
    }

    #[test]
    fn repo_stamp_and_head_change_on_commit_and_stage() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let file = repo.write("a.txt", "v1\n");
        exec_git(&repo.dir, &["add", "-A"]);
        exec_git(&repo.dir, &["commit", "-m", "初回"]);

        let status = repo_status(&file).expect("リポジトリ内");
        assert!(status.head.is_some(), "{status:?}");
        assert_eq!(repo_stamp(&file), Some(status.stamp));
        let stamp = status.stamp;
        let head = status.head.clone();

        // ステージ操作（index変化）でスタンプが変わる。
        repo.write("a.txt", "v2\n");
        stage_file(&repo.dir, "a.txt").expect("ステージできる");
        let staged_stamp = repo_stamp(&file).expect("スタンプ取得");
        assert_ne!(staged_stamp, stamp);

        // コミット（HEAD移動）でheadとスタンプが変わる。
        // 変更一覧・ahead/behindが同じでも履歴グラフを再取得できる。
        exec_git(&repo.dir, &["commit", "-m", "v2"]);
        let status = repo_status(&file).expect("リポジトリ内");
        assert_ne!(status.head, head);
        assert_ne!(status.stamp, staged_stamp);
        assert!(status.changes.is_empty(), "{status:?}");
        assert_eq!((status.ahead, status.behind), (0, 0));

        // リポジトリ外は None。
        let plain = TempDir::new();
        let outside = plain.write("memo.txt", "x\n");
        assert_eq!(repo_stamp(&outside), None);
    }

    #[test]
    fn repo_status_stage_unstage_discard() {
        // リポジトリ外。
        let plain = TempDir::new();
        let outside = plain.write("memo.txt", "hello\n");
        assert_eq!(repo_status(&outside), None);
        assert!(repo_log(&outside, 10).is_err());
        assert!(stage_file(&outside, "memo.txt").is_err());
        assert!(sync(&outside).is_err());
        assert!(diff_text(&outside).is_err());

        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "a v1\n");
        repo.write("b.txt", "b v1\n");
        repo.write("日本語.txt", "jp v1\n");
        exec_git(&repo.dir, &["add", "-A"]);
        exec_git(&repo.dir, &["commit", "-m", "初回"]);

        // a: 未ステージ変更 / b: ステージ済み+未ステージ / 日本語: 削除 / 新規: 未追跡。
        repo.write("a.txt", "a v2\n");
        repo.write("b.txt", "b v2\n");
        stage_file(&repo.dir, "b.txt").expect("ステージできる");
        repo.write("b.txt", "b v3\n");
        std::fs::remove_file(repo.path("日本語.txt")).expect("削除できる");
        repo.write("新規.txt", "new\n");

        // path はリポジトリ内のファイルでもディレクトリでもよい。
        let status = repo_status(&repo.path("a.txt")).expect("リポジトリ内");
        assert_eq!(
            status.root,
            std::fs::canonicalize(&repo.dir).expect("canonicalize")
        );
        assert_eq!(status.branch, "main");
        assert_eq!((status.ahead, status.behind), (0, 0));
        assert!(has_change(&status, "a.txt", 'M', false), "{status:?}");
        assert!(!has_change(&status, "a.txt", 'M', true), "{status:?}");
        // 同じファイルがステージ済みと未ステージの両方に出る。
        assert!(has_change(&status, "b.txt", 'M', true), "{status:?}");
        assert!(has_change(&status, "b.txt", 'M', false), "{status:?}");
        assert!(has_change(&status, "日本語.txt", 'D', false), "{status:?}");
        assert!(has_change(&status, "新規.txt", 'U', false), "{status:?}");

        // unstage すると未ステージだけになる。
        unstage_file(&repo.dir, "b.txt").expect("ステージ解除できる");
        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(!has_change(&status, "b.txt", 'M', true), "{status:?}");
        assert!(has_change(&status, "b.txt", 'M', false), "{status:?}");

        // stage / unstage の往復。
        stage_file(&repo.dir, "a.txt").expect("ステージできる");
        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(has_change(&status, "a.txt", 'M', true), "{status:?}");
        assert!(!has_change(&status, "a.txt", 'M', false), "{status:?}");
        unstage_file(&repo.dir, "a.txt").expect("ステージ解除できる");

        // discard: 追跡ファイルの変更・削除を HEAD に戻す。
        discard_file(&repo.dir, "a.txt").expect("破棄できる");
        assert_eq!(
            std::fs::read_to_string(repo.path("a.txt")).expect("読める"),
            "a v1\n"
        );
        discard_file(&repo.dir, "日本語.txt").expect("削除を破棄できる");
        assert_eq!(
            std::fs::read_to_string(repo.path("日本語.txt")).expect("読める"),
            "jp v1\n"
        );
        // discard: ステージ済み変更も含めて戻す。
        stage_file(&repo.dir, "b.txt").expect("ステージできる");
        discard_file(&repo.dir, "b.txt").expect("破棄できる");
        assert_eq!(
            std::fs::read_to_string(repo.path("b.txt")).expect("読める"),
            "b v1\n"
        );
        // discard: 未追跡ファイルは削除する。
        discard_file(&repo.dir, "新規.txt").expect("未追跡を削除できる");
        assert!(!repo.path("新規.txt").exists());
        // discard: ステージ済み新規追加はファイルごと消える。
        repo.write("staged_new.txt", "new v1\n");
        stage_file(&repo.dir, "staged_new.txt").expect("ステージできる");
        repo.write("staged_new.txt", "new v2\n");
        discard_file(&repo.dir, "staged_new.txt").expect("破棄できる");
        assert!(!repo.path("staged_new.txt").exists());
        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(status.changes.is_empty(), "{status:?}");

        // リネームは R として出て、discard で旧パスに戻る。
        exec_git(&repo.dir, &["mv", "a.txt", "renamed.txt"]);
        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(has_change(&status, "renamed.txt", 'R', true), "{status:?}");
        // unstage は新旧両方を解除する（旧パスの削除がステージに残らない）。
        unstage_file(&repo.dir, "renamed.txt").expect("ステージ解除できる");
        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(has_change(&status, "a.txt", 'D', false), "{status:?}");
        assert!(has_change(&status, "renamed.txt", 'U', false), "{status:?}");
        stage_file(&repo.dir, "renamed.txt").expect("ステージできる");
        stage_file(&repo.dir, "a.txt").expect("削除をステージできる");
        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(has_change(&status, "renamed.txt", 'R', true), "{status:?}");
        discard_file(&repo.dir, "renamed.txt").expect("リネームを破棄できる");
        assert!(repo.path("a.txt").exists());
        assert!(!repo.path("renamed.txt").exists());
        assert!(
            repo_status(&repo.dir)
                .expect("リポジトリ内")
                .changes
                .is_empty()
        );

        // リポジトリ外を指す rel_path は Err。
        for bad in [
            "../outside.txt",
            "a/../../outside.txt",
            "/abs.txt",
            "",
            "./a.txt",
            "a//b.txt",
        ] {
            assert!(stage_file(&repo.dir, bad).is_err(), "{bad}");
            assert!(unstage_file(&repo.dir, bad).is_err(), "{bad}");
            assert!(discard_file(&repo.dir, bad).is_err(), "{bad}");
        }

        // 初回コミット前でも stage / unstage / discard が動く。
        let fresh = TempDir::new();
        init_repo(&fresh.dir);
        fresh.write("x.txt", "x\n");
        stage_file(&fresh.dir, "x.txt").expect("ステージできる");
        let status = repo_status(&fresh.dir).expect("リポジトリ内");
        assert_eq!(status.branch, "main");
        assert!(has_change(&status, "x.txt", 'A', true), "{status:?}");
        unstage_file(&fresh.dir, "x.txt").expect("ステージ解除できる");
        let status = repo_status(&fresh.dir).expect("リポジトリ内");
        assert!(has_change(&status, "x.txt", 'U', false), "{status:?}");
        stage_file(&fresh.dir, "x.txt").expect("ステージできる");
        discard_file(&fresh.dir, "x.txt").expect("破棄できる");
        assert!(!fresh.path("x.txt").exists());
        assert!(repo_log(&fresh.dir, 10).expect("履歴").is_empty());
    }

    #[test]
    fn commit_changes_log_and_diff_text() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "a v1\n");
        repo.write("b.txt", "b v1\n");

        // 空メッセージは Err。
        assert!(commit_changes(&repo.dir, "").is_err());
        assert!(commit_changes(&repo.dir, "   ").is_err());

        // ステージなし → 全変更を add -A してコミット。
        let result = commit_changes(&repo.dir, "初回コミット").expect("コミットできる");
        let short = exec_git(&repo.dir, &["rev-parse", "--short", "HEAD"]);
        assert!(result.contains(&short), "{result}");
        assert!(
            repo_status(&repo.dir)
                .expect("リポジトリ内")
                .changes
                .is_empty()
        );
        // 変更なし。
        assert_eq!(
            commit_changes(&repo.dir, "何もない").expect("変更なし"),
            "変更なし"
        );
        exec_git(&repo.dir, &["tag", "v0"]);

        // ステージ済みがあればそれだけコミットする。
        repo.write("a.txt", "a v2\n");
        repo.write("b.txt", "b v2\n");
        stage_file(&repo.dir, "a.txt").expect("ステージできる");
        commit_changes(&repo.dir, "aだけ更新").expect("コミットできる");
        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(!has_change(&status, "a.txt", 'M', true), "{status:?}");
        assert!(has_change(&status, "b.txt", 'M', false), "{status:?}");
        assert_eq!(exec_git(&repo.dir, &["show", "HEAD:b.txt"]), "b v1");

        // 履歴: refs に現在のブランチとタグが含まれる。
        let log = repo_log(&repo.dir, 10).expect("履歴");
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].subject, "aだけ更新");
        assert_eq!(log[0].author, "Test User");
        assert_eq!(log[0].date.len(), "2026-12-14 18:50".len());
        assert_eq!(log[0].hash.len(), 40);
        assert!(
            log[0].refs.iter().any(|r| r.contains("main")),
            "{:?}",
            log[0].refs
        );
        assert_eq!(log[1].subject, "初回コミット");
        assert!(
            log[1].refs.iter().any(|r| r.contains("v0")),
            "{:?}",
            log[1].refs
        );
        assert_eq!(repo_log(&repo.dir, 1).expect("履歴").len(), 1);
        assert!(repo_log(&repo.dir, 0).expect("履歴").is_empty());

        // 未追跡も含めて全変更コミット。
        repo.write("c.txt", "c v1\n");
        commit_changes(&repo.dir, "bとc").expect("コミットできる");
        assert!(
            repo_status(&repo.dir)
                .expect("リポジトリ内")
                .changes
                .is_empty()
        );
        assert_eq!(exec_git(&repo.dir, &["show", "HEAD:c.txt"]), "c v1");

        // diff_text: 追跡ファイル（ステージ済み+未ステージを含む）。
        assert_eq!(diff_text(&repo.path("a.txt")).expect("差分"), "");
        repo.write("a.txt", "a v3\n");
        stage_file(&repo.dir, "a.txt").expect("ステージできる");
        repo.write("a.txt", "a v4\n");
        let diff = diff_text(&repo.path("a.txt")).expect("差分");
        assert!(diff.contains("-a v2"), "{diff}");
        assert!(diff.contains("+a v4"), "{diff}");
        discard_file(&repo.dir, "a.txt").expect("破棄できる");

        // diff_text: 未追跡は全行追加として生成される。
        let new_file = repo.write("new.txt", "hello\nworld");
        let diff = diff_text(&new_file).expect("差分");
        assert!(diff.contains("--- /dev/null"), "{diff}");
        assert!(diff.contains("+++ b/new.txt"), "{diff}");
        assert!(diff.contains("+hello"), "{diff}");
        assert!(diff.contains("+world"), "{diff}");
        assert!(diff.contains("\\ No newline at end of file"), "{diff}");

        // diff_text: バイナリは注記（未追跡・追跡の両方）。
        let bin = repo.path("data.bin");
        std::fs::write(&bin, [0x00_u8, 0x01, 0x02]).expect("書ける");
        assert!(diff_text(&bin).expect("差分").contains("バイナリ"));
        exec_git(&repo.dir, &["add", "--", "data.bin"]);
        exec_git(&repo.dir, &["commit", "-m", "binary"]);
        std::fs::write(&bin, [0x00_u8, 0x09, 0x09, 0x00]).expect("書ける");
        assert!(diff_text(&bin).expect("差分").contains("バイナリ"));

        // diff_text: 長すぎる場合は切り詰めて注記が付く。
        let big = repo.write("big.txt", &format!("{}\n", "x".repeat(100)).repeat(3000));
        let diff = diff_text(&big).expect("差分");
        assert!(diff.len() <= DIFF_MAX_BYTES + 200, "{}", diff.len());
        assert!(
            diff.contains("切り詰めました"),
            "末尾: {}",
            &diff[diff.len() - 200..]
        );
    }

    #[test]
    fn ahead_behind_and_sync_with_local_remote() {
        let base = TempDir::new();
        let bare = base.path("remote.git");
        std::fs::create_dir_all(&bare).expect("bare用ディレクトリ");
        exec_git(&bare, &["init", "--bare", "-b", "main"]);

        let repo = TempDir::new();
        init_repo(&repo.dir);
        exec_git(&repo.dir, &["config", "pull.rebase", "false"]);
        let memo = repo.write("memo.txt", "v1\n");
        commit_changes(&repo.dir, "v1").expect("コミットできる");
        exec_git(
            &repo.dir,
            &["remote", "add", "origin", &bare.to_string_lossy()],
        );
        exec_git(&repo.dir, &["push", "-u", "origin", "main"]);

        // ローカルだけ1コミット進める（ahead 1）。
        repo.write("local.txt", "local\n");
        commit_changes(&repo.dir, "local").expect("コミットできる");

        // 別クローンから1コミット push する（fetch 後 behind 1）。
        let clone_dir = base.path("clone");
        exec_git(
            &base.dir,
            &[
                "clone",
                &bare.to_string_lossy(),
                &clone_dir.to_string_lossy(),
            ],
        );
        exec_git(&clone_dir, &["config", "user.email", "test@example.com"]);
        exec_git(&clone_dir, &["config", "user.name", "Test User"]);
        exec_git(&clone_dir, &["config", "commit.gpgsign", "false"]);
        std::fs::write(clone_dir.join("remote.txt"), "remote\n").expect("書ける");
        exec_git(&clone_dir, &["add", "-A"]);
        exec_git(&clone_dir, &["commit", "-m", "remote"]);
        exec_git(&clone_dir, &["push"]);
        exec_git(&repo.dir, &["fetch"]);

        let status = repo_status(&memo).expect("リポジトリ内");
        assert_eq!((status.ahead, status.behind), (1, 1), "{status:?}");

        // sync: pull（マージ）して push すると両方0になり、両方のファイルがある。
        let result = sync(&memo).expect("syncできる");
        assert!(result.contains("pull:"), "{result}");
        assert!(result.contains("push:"), "{result}");
        let status = repo_status(&memo).expect("リポジトリ内");
        assert_eq!((status.ahead, status.behind), (0, 0), "{status:?}");
        assert!(repo.path("local.txt").exists());
        assert!(repo.path("remote.txt").exists());
        assert_eq!(exec_git(&bare, &["show", "main:local.txt"]), "local");

        // 上流がないリポジトリでは pull で失敗する。
        let lonely = TempDir::new();
        init_repo(&lonely.dir);
        lonely.write("x.txt", "x\n");
        commit_changes(&lonely.dir, "x").expect("コミットできる");
        let err = sync(&lonely.dir).expect_err("上流なしは失敗する");
        assert!(err.contains("pull"), "{err}");
    }

    #[test]
    fn conflict_status_and_discard_error() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "base\n");
        commit_changes(&repo.dir, "base").expect("コミットできる");
        exec_git(&repo.dir, &["checkout", "-b", "other"]);
        repo.write("a.txt", "other\n");
        commit_changes(&repo.dir, "other").expect("コミットできる");
        exec_git(&repo.dir, &["checkout", "main"]);
        repo.write("a.txt", "main\n");
        commit_changes(&repo.dir, "main").expect("コミットできる");
        // マージは競合して失敗する（exec_git は成功前提なので直接実行）。
        let output = Command::new("git")
            .args(["merge", "other"])
            .current_dir(&repo.dir)
            .output()
            .expect("gitを実行できる");
        assert!(!output.status.success());

        let status = repo_status(&repo.dir).expect("リポジトリ内");
        assert!(has_change(&status, "a.txt", 'C', false), "{status:?}");
        assert!(discard_file(&repo.dir, "a.txt").is_err());
        assert!(commit_changes(&repo.dir, "競合中").is_err());
    }

    #[test]
    fn ignored_paths_check_ignore() {
        // リポジトリ外では空。
        let plain = TempDir::new();
        let outside = plain.write("x.log", "x\n");
        assert!(ignored_paths(&[outside]).is_empty());
        assert!(ignored_paths(&[]).is_empty());

        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write(".gitignore", "build/\n*.log\n!important.log\n");
        repo.write("sub/.gitignore", "generated.txt\n");
        let build_dir = repo.path("build");
        let build_file = repo.write("build/a.txt", "a\n");
        let log = repo.write("x.log", "x\n");
        let important = repo.write("important.log", "i\n");
        let tracked = repo.write("tracked.log", "t\n");
        let main_rs = repo.write("src/main.rs", "fn main() {}\n");
        let generated = repo.write("sub/generated.txt", "g\n");
        let sub_keep = repo.write("sub/keep.txt", "k\n");
        // tracked.log はパターンに一致しても追跡済みなら無視対象にならない。
        exec_git(&repo.dir, &["add", "-f", "tracked.log", ".gitignore"]);
        exec_git(&repo.dir, &["commit", "-m", "init"]);

        let paths = vec![
            build_dir.clone(),
            build_file.clone(),
            log.clone(),
            important.clone(),
            tracked.clone(),
            main_rs.clone(),
            generated.clone(),
            sub_keep.clone(),
            repo.dir.clone(),
        ];
        let ignored = ignored_paths(&paths);
        assert!(ignored.contains(&build_dir), "{ignored:?}");
        assert!(ignored.contains(&build_file), "{ignored:?}");
        assert!(ignored.contains(&log), "{ignored:?}");
        assert!(ignored.contains(&generated), "{ignored:?}");
        assert!(!ignored.contains(&important), "否定パターン: {ignored:?}");
        assert!(!ignored.contains(&tracked), "追跡済み: {ignored:?}");
        assert!(!ignored.contains(&main_rs), "{ignored:?}");
        assert!(!ignored.contains(&sub_keep), "{ignored:?}");
        assert!(!ignored.contains(&repo.dir), "ルート自身: {ignored:?}");
    }

    #[test]
    fn default_commit_message_format() {
        let message = default_commit_message("memo.txt");
        assert!(message.ends_with(" memo.txt を更新"), "{message}");
        // "YYYY-MM-DD HH:MM memo.txt を更新" の形か。
        let bytes = message.as_bytes();
        assert_eq!(bytes.len(), "2026-12-14 18:50 memo.txt を更新".len());
        assert_eq!(bytes[4], b'-');
        assert_eq!(bytes[7], b'-');
        assert_eq!(bytes[10], b' ');
        assert_eq!(bytes[13], b':');

        // うるう日: 2024-02-29 12:34 JST。
        assert_eq!(
            format_jst(1_709_177_640, "memo.txt"),
            "2024-02-29 12:34 memo.txt を更新"
        );
        // 年の切り替わり: 2025-01-01 00:00 JST。
        assert_eq!(
            format_jst(1_735_657_200, "memo.txt"),
            "2025-01-01 00:00 memo.txt を更新"
        );
        // うるう年でない年の2月末: 2023-03-01 00:00 JST
        // (= 2023-02-28 15:00 UTC)。
        assert_eq!(
            format_jst(1_677_596_400, "memo.txt"),
            "2023-03-01 00:00 memo.txt を更新"
        );
        // 空のファイル名。
        assert_eq!(
            format_jst(1_735_657_200, ""),
            "2025-01-01 00:00 無題 を更新"
        );
    }

    #[test]
    fn parse_numstat_z_cases() {
        // 通常・バイナリ・リネーム・日本語ファイル名
        let out = "12\t3\tsrc/main.rs\0-\t-\tbin.dat\0\
                   0\t0\t\0旧.txt\0新.txt\0\
                   2\t1\t日本語 ファイル.txt\0";
        let map = parse_numstat_z(out.as_bytes());
        assert_eq!(map.get("src/main.rs"), Some(&(Some(12), Some(3))));
        assert_eq!(map.get("bin.dat"), Some(&(None, None)));
        assert_eq!(map.get("新.txt"), Some(&(Some(0), Some(0))));
        assert!(!map.contains_key("旧.txt"));
        assert_eq!(map.get("日本語 ファイル.txt"), Some(&(Some(2), Some(1))));
        assert!(parse_numstat_z(b"").is_empty());
    }

    #[test]
    fn parse_unified_diff_cases() {
        let text = "diff --git a/a.txt b/a.txt\n\
                    index 111..222 100644\n\
                    --- a/a.txt\n\
                    +++ b/a.txt\n\
                    @@ -1,3 +1,4 @@ fn main\n\
                     one\n\
                    -two\n\
                    +TWO\n\
                    +extra\n\
                     three\n\
                    \\ No newline at end of file\n";
        let lines = parse_unified_diff(text);
        let kinds: Vec<DiffLineKind> = lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DiffLineKind::Header,
                DiffLineKind::Header,
                DiffLineKind::Header,
                DiffLineKind::Header,
                DiffLineKind::Hunk,
                DiffLineKind::Context,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
                DiffLineKind::Added,
                DiffLineKind::Context,
                DiffLineKind::Note,
            ]
        );
        // 行番号: 文脈(1,1) 削除(2,-) 追加(-,2) 追加(-,3) 文脈(3,4)
        assert_eq!((lines[5].old_no, lines[5].new_no), (Some(1), Some(1)));
        assert_eq!((lines[6].old_no, lines[6].new_no), (Some(2), None));
        assert_eq!((lines[7].old_no, lines[7].new_no), (None, Some(2)));
        assert_eq!((lines[8].old_no, lines[8].new_no), (None, Some(3)));
        assert_eq!((lines[9].old_no, lines[9].new_no), (Some(3), Some(4)));
        assert_eq!(lines[6].text, "two");
        assert_eq!(lines[7].text, "TWO");
        // ハンク終了後の + 行はヘッダー扱い（次のファイルの +++ 等）
        let lines = parse_unified_diff("@@ -1 +1 @@\n-a\n+b\n+++ b/other\n");
        assert_eq!(lines[3].kind, DiffLineKind::Header);
        // diffでないテキストはヘッダー行
        let lines = parse_unified_diff("バイナリファイルのため差分を表示できません");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind, DiffLineKind::Header);
        assert!(parse_unified_diff("").is_empty());
    }

    #[test]
    fn repo_status_stats_and_diff_sides() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let memo = repo.write("memo.txt", "one\ntwo\nthree\n");
        let del = repo.write("del.txt", "x\ny\n");
        exec_git(&repo.dir, &["add", "-A"]);
        exec_git(&repo.dir, &["commit", "-m", "init"]);

        // ステージ済み変更（two→TWO、+1 -1）と未ステージ変更（four追加 +1）
        repo.write("memo.txt", "one\nTWO\nthree\n");
        exec_git(&repo.dir, &["add", "memo.txt"]);
        repo.write("memo.txt", "one\nTWO\nthree\nfour\n");
        // 未ステージ削除（-2）と未追跡（+2、末尾改行なし）
        std::fs::remove_file(&del).expect("削除できる");
        repo.write("new.txt", "n1\nn2");
        // バイナリのステージ済み追加（統計なし）
        std::fs::write(repo.path("bin.dat"), [0x00_u8, 0x01]).expect("書ける");
        exec_git(&repo.dir, &["add", "bin.dat"]);

        let status = repo_status(&memo).expect("状態");
        let find = |rel: &str, staged: bool| {
            status
                .changes
                .iter()
                .find(|c| c.rel_path == rel && c.staged == staged)
                .unwrap_or_else(|| panic!("{rel} staged={staged} がない: {:?}", status.changes))
        };
        let staged = find("memo.txt", true);
        assert_eq!((staged.added, staged.deleted), (Some(1), Some(1)));
        let work = find("memo.txt", false);
        assert_eq!((work.added, work.deleted), (Some(1), Some(0)));
        let deleted = find("del.txt", false);
        assert_eq!((deleted.added, deleted.deleted), (Some(0), Some(2)));
        let untracked = find("new.txt", false);
        assert_eq!((untracked.added, untracked.deleted), (Some(2), Some(0)));
        let binary = find("bin.dat", true);
        assert_eq!((binary.added, binary.deleted), (None, None));

        // 側ごとのdiff: ステージ済みはTWOだけ、未ステージはfourだけ
        let staged_diff = diff_text_side(&memo, DiffSide::Staged).expect("staged diff");
        assert!(staged_diff.contains("+TWO"), "{staged_diff}");
        assert!(!staged_diff.contains("four"), "{staged_diff}");
        let work_diff = diff_text_side(&memo, DiffSide::Worktree).expect("work diff");
        assert!(work_diff.contains("+four"), "{work_diff}");
        assert!(!work_diff.contains("+TWO"), "{work_diff}");
        // 未追跡は全行追加
        let new_path = repo.path("new.txt");
        let untracked_diff = diff_text_side(&new_path, DiffSide::Worktree).expect("untracked diff");
        assert!(untracked_diff.contains("+n1"), "{untracked_diff}");
        assert!(untracked_diff.contains("+n2"), "{untracked_diff}");
        // 削除ファイルの未ステージdiff
        let del_diff = diff_text_side(&del, DiffSide::Worktree).expect("deleted diff");
        assert!(del_diff.contains("-x"), "{del_diff}");

        // 高速版（全体statusなし）も同じ結果になる
        let root = &status.root;
        assert_eq!(
            diff_text_known(root, "memo.txt", DiffSide::Staged, false, None).expect("known staged"),
            staged_diff
        );
        assert_eq!(
            diff_text_known(root, "memo.txt", DiffSide::Worktree, false, None).expect("known work"),
            work_diff
        );
        assert_eq!(
            diff_text_known(root, "new.txt", DiffSide::Worktree, true, None)
                .expect("known untracked"),
            untracked_diff
        );
        assert_eq!(
            diff_text_known(root, "del.txt", DiffSide::Worktree, false, None)
                .expect("known deleted"),
            del_diff
        );
        // 不正な相対パスは弾く
        assert!(diff_text_known(root, "../memo.txt", DiffSide::Worktree, false, None).is_err());
    }

    #[test]
    fn parse_unified_diff_limited_counts_all() {
        let text =
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,3 @@\n ctx\n-old\n+new1\n+new2\n";
        let (lines, total, added, deleted) = parse_unified_diff_limited(text, 3);
        assert_eq!(lines.len(), 3);
        assert_eq!(total, 8);
        assert_eq!((added, deleted), (2, 1));
        // 上限なし版と保持内容が一致する
        let (all, total_all, _, _) = parse_unified_diff_limited(text, usize::MAX);
        assert_eq!(all, parse_unified_diff(text));
        assert_eq!(total_all, 8);
    }
}
