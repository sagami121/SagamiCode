//! Git連携モジュール。
//!
//! 外部クレートには依存せず、`git` コマンドを子プロセスとして呼び出す
//! （Shift_JISデコード表だけ [`sjis`] に埋め込んでいる）。
//! git がインストールされていない場合や、ファイルがリポジトリ外にある場合は
//! [`tab_git`] が `None` を返し、その他の関数は `Err` を返す。
//! git未インストールは [`git_available`] / [`git_version`] で区別できる。
//!
//! パスはファイルのパスを渡すことを想定している。相対パスも受け付ける。
//!
//! # 安全側の既定値
//!
//! - [`commit_changes`] はステージ済み変更だけをコミットする。
//!   全変更（未追跡含む）をコミットするのは明示的な [`commit_all_changes`] のみ。
//! - detached HEAD・マージ等の操作中は、孤児コミットや部分コミットを
//!   作らないようコミット系を拒否する（マージ完了のためのステージ済み
//!   コミットだけは許可する）。
//! - スタッシュ適用（[`apply_stash`]）が競合してもスタッシュは
//!   削除されずに残る。参照は `stash@{N}` の正規形だけを受け付け、
//!   一覧取得時のハッシュ照合で index のずれによる取り違えを防ぐ。
//! - [`discard_file`] はステージ済み・未ステージ両方を破棄する破壊的操作。
//!   範囲を限定したい場合は [`discard_file_scoped`] を使う。
//! - すべての git 実行にタイムアウトと出力上限があり、親プロセスの
//!   `GIT_DIR` 等のリポジトリ差し替え系環境変数は子へ渡さない。
//!   git実行ファイルは PATH から絶対パスで解決し、カレント／
//!   リポジトリ内の同名実行ファイルは使わない。

mod sjis;

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

/// ファイルが属するGitリポジトリの情報。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    /// リポジトリルートの絶対パス。
    pub root: PathBuf,
    /// リポジトリルートからの相対パス（`/` 区切り）。
    /// 不正なUTF-8を含むファイル名では置換文字入りの表示用文字列になる。
    /// その場合は [`GitInfo::rel_path_bytes`] が正確なバイト列を持つ。
    pub rel_path: String,
    /// 相対パスの正確なバイト列（`/` 区切り、Unixでは生バイト、
    /// WindowsではUTF-8）。通常は `rel_path` のUTF-8バイト列と一致する。
    pub rel_path_bytes: Vec<u8>,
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
    /// そのコミット時点でのファイルの相対パス（リネーム追跡結果）。
    /// リネーム前のコミットでは旧パスになる。内容取得は
    /// [`show_at_path`] にこのパスを渡すか、[`show_at`]（自動解決）を使う。
    pub path_at_commit: String,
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
    let status = file_status(&repo)?;
    Some(GitInfo {
        branch: status.branch,
        root: repo.root,
        rel_path: repo.rel_path,
        rel_path_bytes: repo.rel_path_bytes,
        dirty: status.dirty,
        untracked: status.untracked,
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
    let status = file_status(&repo)?;
    // 未追跡でも、リネーム先として検出できた場合は差分ガターを出す
    // （全行追加ではなく旧ファイルとの差分になる）。
    let diff =
        if want_diff && repo.rel_path != "." && (!status.untracked || status.orig_path.is_some()) {
            diff_lines_in(&repo, line_count, status.orig_path.as_deref())
        } else {
            HashMap::new()
        };
    Some((
        GitInfo {
            branch: status.branch,
            root: repo.root,
            rel_path: repo.rel_path,
            rel_path_bytes: repo.rel_path_bytes,
            dirty: status.dirty,
            untracked: status.untracked,
        },
        diff,
    ))
}

/// 対象ファイル1件の状態（[`file_status`] の結果）。
struct FileStatus {
    branch: String,
    dirty: bool,
    untracked: bool,
    /// ステージ済みリネーム／未ステージリネームの旧パス（検出できた場合）。
    orig_path: Option<Vec<u8>>,
}

/// `git status --porcelain=v1 -z --branch -- <file>` 1回で状態を返す。
///
/// pathspecで限定したstatusではステージ済みリネームが単なる追加に
/// 見えるため、追加・未追跡のときだけ全体status（上限付き）で
/// リネームの旧パスを探す。全体statusが上限で打ち切られた場合は
/// 旧パスなしとして扱う（表示が全行追加になるだけ）。
fn file_status(repo: &Repo) -> Option<FileStatus> {
    let spec = literal_pathspec_bytes(&repo.rel_path_bytes);
    let (branch_line, entries, _) =
        status_entries_limited(&repo.root, Some(&spec), MAX_STATUS_ENTRIES).ok()?;
    let branch = branch_line
        .as_deref()
        .and_then(parse_branch_name)
        .unwrap_or_else(|| branch_name(&repo.root));
    let dirty = !entries.is_empty();
    let untracked = entries.iter().any(|e| e.x == '?' && e.y == '?');
    let staged_add = entries.iter().any(|e| e.x == 'A');
    let orig_path = if staged_add || untracked {
        rename_orig_for(&repo.root, &repo.rel_path_bytes)
    } else {
        None
    };
    Some(FileStatus {
        branch,
        dirty,
        untracked,
        orig_path,
    })
}

/// 全体status（上限付き）から、対象パスへのステージ済みリネームの旧パスを探す。
fn rename_orig_for(root: &Path, rel_path_bytes: &[u8]) -> Option<Vec<u8>> {
    let (_, entries, truncated) =
        status_entries_mode(root, None, MAX_STATUS_ENTRIES, false).ok()?;
    if truncated {
        return None;
    }
    entries
        .iter()
        .find(|e| e.x == 'R' && e.path_bytes == rel_path_bytes)
        .and_then(|e| e.orig_path_bytes.clone())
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
/// - リネーム（ステージ済み／未ステージどちらも）は新旧両パスを
///   1コミットに含める。旧パスの削除だけが残る分割コミットは作らない。
/// - detached HEAD、マージ／リベース等の操作中、未解決の競合がある場合は
///   孤児コミット・部分コミットを避けるため `Err`。
/// - 変更がなければ `Ok("変更なし")`。成功時は短縮ハッシュを含む文字列を返す。
/// - `message` が空（空白のみ）の場合は [`default_commit_message`] を使う。
pub fn auto_commit(path: &Path, message: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    ensure_committable(&repo.root, false)?;

    if has_unmerged(&repo.root, None)? {
        return Err("競合を解決してからコミットしてください".to_string());
    }
    let target = repo.rel_path_bytes.clone();
    // まず対象限定statusを見る。通常の変更（M）なら全体statusは不要。
    // 追加・削除・未追跡のときだけ、リネーム判定のため全体statusを見る
    // （pathspec限定ではリネームが追加＋削除に分かれて見える）。
    // 上限で打ち切られたら、分割コミットを作らないよう拒否する。
    let target_spec = literal_pathspec_bytes(&target);
    let (_, targeted, _) = status_entries_limited(&repo.root, Some(&target_spec), 16)?;
    let rename_possible = targeted
        .iter()
        .any(|e| e.x == '?' || e.x == 'D' || e.y == 'D' || e.x == 'A');
    let entries = if rename_possible {
        let (_, entries, truncated) = status_entries_limited(&repo.root, None, MAX_STATUS_ENTRIES)?;
        if truncated {
            return Err(
                "変更が多すぎるため自動コミットできません（ソース管理パネルで手動コミットしてください）"
                    .to_string(),
            );
        }
        entries
    } else {
        targeted
    };
    let mut specs: Vec<Vec<u8>> = vec![target.clone()];
    let involved: Vec<&RawStatusEntry> = entries
        .iter()
        .filter(|e| {
            e.path_bytes == target || e.orig_path_bytes.as_deref() == Some(target.as_slice())
        })
        .collect();
    for entry in &involved {
        if entry.x == 'R' {
            for candidate in std::iter::once(&entry.path_bytes).chain(entry.orig_path_bytes.iter())
            {
                if !specs.contains(candidate) {
                    specs.push(candidate.clone());
                }
            }
        }
    }
    // 未ステージ／部分ステージのリネーム（削除＋未追跡追加）は
    // 一時インデックスで git 本体のリネーム検出に掛けて相手パスを特定する。
    let needs_rename_search = involved
        .iter()
        .any(|e| (e.x == '?' && e.y == '?') || e.x == 'D' || e.y == 'D' || e.x == 'A');
    if needs_rename_search
        && specs.len() == 1
        && let Some(counterpart) = detect_rename_counterpart(&repo.root, &target, &entries)?
    {
        specs.push(counterpart);
    }

    let dirty = entries.iter().any(|e| {
        specs.contains(&e.path_bytes)
            || e.orig_path_bytes
                .as_ref()
                .is_some_and(|orig| specs.contains(orig))
    });
    if !dirty {
        // 追跡も変更もないのに存在するファイルは、ignore対象の可能性が高い。
        // 「変更なし」と誤魔化さず理由を返す。
        if repo.abs_path.exists()
            && !path_in_index_bytes(&repo.root, &target)
            && is_ignored(&repo.root, &target)
        {
            return Err(format!(
                ".gitignore等の対象のためコミットできません: {}",
                repo.rel_path
            ));
        }
        return Ok("変更なし".to_string());
    }

    let literal_specs: Vec<OsString> = specs.iter().map(|s| literal_pathspec_bytes(s)).collect();
    // add 対象は作業ツリーかインデックスに存在するパスだけにする。
    // ステージ済みリネームの旧パスはどちらにも無く、add すると
    // pathspec不一致で失敗する（削除は既にステージ済み）。
    let add_specs: Vec<OsString> = specs
        .iter()
        .filter(|spec| {
            join_rel_bytes(&repo.root, spec).symlink_metadata().is_ok()
                || path_in_index_bytes(&repo.root, spec)
        })
        .map(|s| literal_pathspec_bytes(s))
        .collect();
    if !add_specs.is_empty() {
        let mut add_args: Vec<OsString> = vec!["add".into(), "--".into()];
        add_args.extend(add_specs);
        run_git_ok_os(&repo.root, &add_args)?;
    }

    // add 後も HEAD と差がなければ（作業ツリーが HEAD と同じに戻っていた等）何もしない。
    let mut diff_args: Vec<OsString> = vec![
        "diff".into(),
        "--cached".into(),
        "--quiet".into(),
        "--".into(),
    ];
    diff_args.extend(literal_specs.iter().cloned());
    let staged = run_git_os(&repo.root, &diff_args, &RunOptions::query())?;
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
    // リネームは新旧両パスを渡さないと旧パスの削除がステージに残る。
    let mut commit_args: Vec<OsString> =
        vec!["commit".into(), "-m".into(), message.into(), "--".into()];
    commit_args.extend(literal_specs);
    run_git_ok_os(&repo.root, &commit_args)?;

    match run_git_ok(&repo.root, &["rev-parse", "--short", "HEAD"]) {
        Ok(hash) if !hash.is_empty() => Ok(format!("コミットしました: {hash}")),
        _ => Ok("コミットしました".to_string()),
    }
}

/// 未ステージ／部分ステージのリネーム相手を、一時インデックスで検出する。
///
/// 実インデックスのコピーに対して対象＋削除・未追跡・追加の候補だけを
/// add し、`git diff --cached -M --name-status` のリネーム判定に掛ける。
/// 実インデックスと作業ツリーには触れない。候補が多すぎる／大きすぎる
/// 場合は、誤って無関係な削除を巻き込まないよう `Err` にする。
fn detect_rename_counterpart(
    root: &Path,
    target: &[u8],
    entries: &[RawStatusEntry],
) -> Result<Option<Vec<u8>>, String> {
    const MAX_CANDIDATES: usize = 100;
    const MAX_CANDIDATE_BYTES: u64 = 64 * 1024 * 1024;
    let mut candidates: Vec<Vec<u8>> = Vec::new();
    let mut candidate_bytes: u64 = 0;
    for entry in entries {
        let is_candidate = (entry.x == '?' && entry.y == '?')
            || entry.x == 'D'
            || entry.y == 'D'
            || entry.x == 'A';
        if !is_candidate || entry.path_bytes == target {
            continue;
        }
        // 未追跡・追加候補は add 時にハッシュ化されるので総量を制限する。
        if entry.x == '?' || entry.x == 'A' {
            let size = std::fs::symlink_metadata(join_rel_bytes(root, &entry.path_bytes))
                .map(|m| m.len())
                .unwrap_or(0);
            candidate_bytes = candidate_bytes.saturating_add(size);
            if candidate_bytes > MAX_CANDIDATE_BYTES {
                return Err(
                    "未追跡ファイルが大きすぎるためリネーム判定ができません（手動でステージしてコミットしてください）"
                        .to_string(),
                );
            }
        }
        candidates.push(entry.path_bytes.clone());
        if candidates.len() > MAX_CANDIDATES {
            return Err(
                "削除・未追跡の候補が多すぎるためリネーム判定ができません（手動でステージしてコミットしてください）"
                    .to_string(),
            );
        }
    }
    if candidates.is_empty() {
        return Ok(None);
    }

    // 一時インデックス: 実インデックスをコピーしてから候補だけ add する。
    let temp_index = temp_index_path(root);
    let cleanup = TempIndexCleanup(temp_index.clone());
    if let Some(dir) = git_dir(root) {
        let real_index = dir.join("index");
        if real_index.exists() {
            std::fs::copy(&real_index, &temp_index)
                .map_err(|e| format!("一時インデックスを作成できませんでした: {e}"))?;
        }
    }
    let env = vec![(
        OsString::from("GIT_INDEX_FILE"),
        temp_index.clone().into_os_string(),
    )];
    let mut add_args: Vec<OsString> =
        vec!["add".into(), "--".into(), literal_pathspec_bytes(target)];
    add_args.extend(candidates.iter().map(|c| literal_pathspec_bytes(c)));
    let add_result = run_git_os(
        root,
        &add_args,
        &RunOptions {
            env: env.clone(),
            ..RunOptions::mutation()
        },
    )?;
    if !add_result.status.success() {
        // 候補側の add 失敗（ignore対象等）で全体を止めない。
        // リネーム相手なしとして進めるが、対象自体の add は本処理で行う。
        return Ok(None);
    }
    let output = run_git_os(
        root,
        &[
            "diff".into(),
            "--cached".into(),
            "-M".into(),
            "--name-status".into(),
            "-z".into(),
        ],
        &RunOptions {
            env,
            max_stdout: 1024 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )?;
    drop(cleanup);
    if !output.status.success() {
        return Ok(None);
    }
    // name-status -z: `R<score>\0旧パス\0新パス\0` / `M\0パス\0` 等。
    let mut tokens = output.stdout.split(|b| *b == 0);
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let status = token[0] as char;
        if status == 'R' || status == 'C' {
            let old = tokens.next().unwrap_or(&[]);
            let new = tokens.next().unwrap_or(&[]);
            if status == 'R' {
                if new == target {
                    return Ok(Some(old.to_vec()));
                }
                if old == target {
                    return Ok(Some(new.to_vec()));
                }
            }
        } else {
            let _ = tokens.next();
        }
    }
    Ok(None)
}

/// 一時インデックスのパス（衝突しない名前で一時ディレクトリに作る）。
fn temp_index_path(root: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let _ = root;
    std::env::temp_dir().join(format!("sagamicode-git-index-{}-{n}", std::process::id()))
}

/// 一時インデックスとそのロックファイルを Drop で消す。
struct TempIndexCleanup(PathBuf);
impl Drop for TempIndexCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

/// そのパスが ignore 対象か（`git check-ignore`）。
fn is_ignored(root: &Path, rel_path_bytes: &[u8]) -> bool {
    let spec = literal_pathspec_bytes(rel_path_bytes);
    run_git_os(
        root,
        &["check-ignore".into(), "-q".into(), "--".into(), spec],
        &RunOptions::query(),
    )
    .map(|o| o.status.success())
    .unwrap_or(false)
}

/// 履歴取得の上限件数（UIが大きな値を渡しても暴走しないため）。
pub const MAX_HISTORY_LIMIT: usize = 1000;

/// そのファイルのコミット履歴を新しい順に最大 `limit` 件返す（リネーム追跡あり）。
///
/// 各件の [`Commit::path_at_commit`] にその時点のパスが入るので、
/// リネーム前のコミットでも内容を取得できる。
/// まだコミットが1件もないリポジトリでは空の `Vec` を返す。
pub fn history(path: &Path, limit: usize) -> Result<Vec<Commit>, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    if !head_exists(&repo.root) {
        return Ok(Vec::new());
    }
    let limit = limit.min(MAX_HISTORY_LIMIT).to_string();
    let spec = literal_pathspec_bytes(&repo.rel_path_bytes);
    let output = run_git_os(
        &repo.root,
        &[
            "log".into(),
            "--follow".into(),
            "-M".into(),
            "-n".into(),
            limit.into(),
            "--date=format:%Y-%m-%d %H:%M".into(),
            "--format=%H%x1f%ad%x1f%s%x1e".into(),
            "--name-status".into(),
            "-z".into(),
            "--".into(),
            spec,
        ],
        &RunOptions {
            max_stdout: 4 * 1024 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )?;
    if !output.status.success() && !output.stdout_truncated {
        return Err(summarize_output(&output));
    }
    Ok(parse_history_z(&output.stdout, &repo.rel_path))
}

/// `git log --follow --name-status -z --format=%H%x1f%ad%x1f%s%x1e` の解析。
///
/// トークン列は `ヘッダ\x1e` `\n<状態>` `パス`（リネームは旧・新の2つ）
/// の繰り返し。リネーム行では新パスがそのコミット時点のパスになる。
fn parse_history_z(stdout: &[u8], current_rel_path: &str) -> Vec<Commit> {
    let mut commits = Vec::new();
    let mut tokens = stdout.split(|b| *b == 0).peekable();
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let Some(header_end) = token.iter().position(|b| *b == 0x1e) else {
            continue;
        };
        let header = decode_text_bytes(&token[..header_end]);
        let mut fields = header.splitn(3, '\u{1f}');
        let (Some(hash), Some(date), Some(subject)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // 次トークンが name-status の状態（先頭に改行が付く）。
        let mut path_at_commit = current_rel_path.to_string();
        if let Some(status_token) = tokens.peek() {
            let status_token: &[u8] = status_token;
            let trimmed: &[u8] = match status_token.first() {
                Some(b'\n') => &status_token[1..],
                _ => status_token,
            };
            let is_status = !trimmed.is_empty()
                && trimmed[0].is_ascii_alphabetic()
                && trimmed[1..].iter().all(|b| b.is_ascii_digit());
            if is_status {
                let status = trimmed[0] as char;
                let _ = tokens.next();
                if status == 'R' || status == 'C' {
                    let _old = tokens.next();
                    if let Some(new_path) = tokens.next() {
                        path_at_commit = String::from_utf8_lossy(new_path).into_owned();
                    }
                } else if let Some(path) = tokens.next() {
                    path_at_commit = String::from_utf8_lossy(path).into_owned();
                }
            }
        }
        commits.push(Commit {
            hash: hash.to_string(),
            date: date.to_string(),
            subject: subject.to_string(),
            path_at_commit,
        });
    }
    commits
}

/// 指定コミット時点のファイル内容を返す。
///
/// リネーム前のコミットでは旧パスを自動解決して取得する
/// （[`history`] の追跡範囲内。範囲外・別ブランチのコミットでは
/// 現在のパスで試みる）。そのコミットにファイルが存在しない場合、
/// 内容がバイナリ（NULバイトを含む）場合、[`SHOW_MAX_BYTES`] を
/// 超える場合は `Err`。Shift_JISのテキストはデコードして返す。
pub fn show_at(path: &Path, hash: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    validate_revision(hash)?;
    // リネーム前パスを履歴から解決する（見つからなければ現在のパス）。
    let rel_bytes = path_at_commit(&repo, hash).unwrap_or_else(|| repo.rel_path_bytes.clone());
    show_blob(&repo.root, hash, &rel_bytes)
}

/// 指定コミット時点の、指定した相対パスの内容を返す。
///
/// [`history`] の [`Commit::path_at_commit`] を渡す用途。
/// それ以外は [`show_at`] と同じ。
pub fn show_at_path(path: &Path, hash: &str, rel_path_at_commit: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    validate_revision(hash)?;
    let rel_path = validate_rel_path(rel_path_at_commit)?;
    show_blob(&repo.root, hash, rel_path.as_bytes())
}

/// `show_at` で返す内容の上限バイト数。
pub const SHOW_MAX_BYTES: usize = 2 * 1024 * 1024;

/// `<hash>:<path>` の blob を上限付きで取得してテキスト化する。
fn show_blob(root: &Path, hash: &str, rel_path_bytes: &[u8]) -> Result<String, String> {
    let mut object = OsString::from(format!("{hash}:"));
    object.push(os_str_from_bytes(rel_path_bytes));
    // 先にサイズと種別を確認し、巨大blobを丸ごとキャプチャしない。
    let size_output = run_git_os(
        root,
        &["cat-file".into(), "-s".into(), object.clone()],
        &RunOptions::query(),
    )?;
    if !size_output.status.success() {
        return Err("指定したコミットにファイルがありません".to_string());
    }
    let size: usize = String::from_utf8_lossy(&size_output.stdout)
        .trim()
        .parse()
        .map_err(|_| "ファイルサイズを取得できませんでした".to_string())?;
    if size > SHOW_MAX_BYTES {
        return Err(format!(
            "ファイルが大きすぎるため表示できません（{size} バイト、上限 {SHOW_MAX_BYTES} バイト）"
        ));
    }
    let output = run_git_os(
        root,
        &["show".into(), object],
        &RunOptions {
            max_stdout: SHOW_MAX_BYTES + 1,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )?;
    if output.stdout_truncated {
        return Err(format!(
            "ファイルが大きすぎるため表示できません（上限 {SHOW_MAX_BYTES} バイト）"
        ));
    }
    if !output.status.success() {
        return Err(summarize_output(&output));
    }
    if output.stdout.contains(&0) {
        return Err("バイナリファイルのため表示できません".to_string());
    }
    Ok(decode_text_bytes(&output.stdout))
}

/// 履歴追跡から、そのコミット時点のパス（バイト列）を解決する。
fn path_at_commit(repo: &Repo, hash: &str) -> Option<Vec<u8>> {
    if !head_exists(&repo.root) {
        return None;
    }
    let spec = literal_pathspec_bytes(&repo.rel_path_bytes);
    let output = run_git_os(
        &repo.root,
        &[
            "log".into(),
            "--follow".into(),
            "-M".into(),
            "-n".into(),
            MAX_HISTORY_LIMIT.to_string().into(),
            "--format=%H%x1e".into(),
            "--name-status".into(),
            "-z".into(),
            "--".into(),
            spec,
        ],
        &RunOptions {
            max_stdout: 4 * 1024 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )
    .ok()?;
    // parse_history_z と同じトークン列から hash 一致のパスだけ拾う。
    let mut tokens = output.stdout.split(|b| *b == 0).peekable();
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let Some(header_end) = token.iter().position(|b| *b == 0x1e) else {
            continue;
        };
        let this_hash = String::from_utf8_lossy(&token[..header_end]).into_owned();
        let mut path: Option<Vec<u8>> = None;
        if let Some(status_token) = tokens.peek() {
            let status_token: &[u8] = status_token;
            let trimmed: &[u8] = match status_token.first() {
                Some(b'\n') => &status_token[1..],
                _ => status_token,
            };
            let is_status = !trimmed.is_empty()
                && trimmed[0].is_ascii_alphabetic()
                && trimmed[1..].iter().all(|b| b.is_ascii_digit());
            if is_status {
                let status = trimmed[0] as char;
                let _ = tokens.next();
                if status == 'R' || status == 'C' {
                    let _old = tokens.next();
                    path = tokens.next().map(|p| p.to_vec());
                } else {
                    path = tokens.next().map(|p| p.to_vec());
                }
            }
        }
        if this_hash == hash || this_hash.starts_with(hash) {
            return path;
        }
    }
    None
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
    diff_lines_in(&repo, total_lines, None)
}

/// 特定済みリポジトリで差分ガターを取得する（git diff 1回のみ）。
/// HEADがない場合は diff が失敗して空になる。
/// 外部diff・textconvは無効化し、出力は上限で打ち切る
/// （ハンクヘッダーだけからマーカーを作るので、切り詰められても
/// 取得できた範囲のマーカーは正しい）。競合中の combined diff
/// （`@@@`）のハンクも解釈する。Shift_JIS等の非UTF-8行が混ざっても
/// ハンクヘッダーはASCIIなので影響を受けない。
fn diff_lines_in(
    repo: &Repo,
    total_lines: Option<usize>,
    orig_path: Option<&[u8]>,
) -> HashMap<usize, DiffKind> {
    let mut result = HashMap::new();
    if total_lines == Some(0) {
        return result;
    }
    let mut args: Vec<OsString> = vec![
        "diff".into(),
        "-U0".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
        "--find-renames".into(),
        "HEAD".into(),
        "--".into(),
        literal_pathspec_bytes(&repo.rel_path_bytes),
    ];
    if let Some(orig) = orig_path {
        args.push(literal_pathspec_bytes(orig));
    }
    let Ok(output) = run_git_os(
        &repo.root,
        &args,
        &RunOptions {
            max_stdout: 4 * 1024 * 1024,
            kill_on_stdout_overflow: true,
            timeout: Duration::from_secs(15),
            ..RunOptions::query()
        },
    ) else {
        return result;
    };
    if !output.status.success() && !output.stdout_truncated {
        return result;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        // 通常ハンクと combined ハンクの両方を受ける。
        let (old_count, new_start, new_count) =
            if let Some((_os, oc, ns, nc)) = parse_hunk_header(line) {
                (oc, ns, nc)
            } else if let Some((old_counts, ns, nc)) = parse_combined_hunk_header(line) {
                // どちらの親にも無い行は追加、両親にある行の置換は変更とみなす。
                (old_counts.iter().map(|r| r.1).min().unwrap_or(0), ns, nc)
            } else {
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
/// 初期ブランチは `main` を優先し、`-b` が使えない古い git の場合だけ
/// 通常の `git init` にフォールバックする（権限エラー等では
/// フォールバックで原因を隠さない）。既にリポジトリのフォルダで
/// 実行しても git 側は再初期化として扱う（既存の履歴は壊れない）。
pub fn init_repo(dir: &Path) -> Result<String, String> {
    if !dir.is_dir() {
        return Err(format!("フォルダがありません: {}", dir.display()));
    }
    match run_git(dir, &["init", "-b", "main"]) {
        Ok(output) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        Ok(output) => {
            let summary = summarize_output(&output);
            // -b 未対応（古いgit）のときだけフォールバックする。
            // git出力は C ロケールに固定してあるので英語判定でよい。
            if summary.contains("unknown option") || summary.contains("invalid option") {
                run_git_ok(dir, &["init"])
            } else {
                Err(summary)
            }
        }
        Err(e) => Err(e),
    }
}

/// リポジトリルートで `git push` を実行し、出力の要約を返す。
///
/// detached HEAD では push 先が定まらないため `Err`。
/// 上流ブランチが設定されていない場合は git のエラー要約を `Err` で返す。
pub fn push(path: &Path) -> Result<String, String> {
    run_remote(path, "push", "pushが完了しました")
}

/// リポジトリルートで `git pull --no-edit` を実行し、出力の要約を返す。
///
/// マージコミットが必要になってもエディタは開かない。
/// detached HEAD・マージ等の操作中は `Err`。
pub fn pull(path: &Path) -> Result<String, String> {
    run_remote(path, "pull", "pullが完了しました")
}

/// GitHubログインのアクセストークン（push/pullのHTTPS認証用）。
/// UI側がログイン／ログアウト時に設定する。トークンはコマンドライン
/// 引数やURLには入れず、git子プロセスの環境変数経由で
/// credential helper に渡す（プロセス一覧・ログに残さない）。
static GITHUB_TOKEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// push/pull認証に使うGitHubトークンを設定する（Noneで解除）。
pub fn set_github_token(token: Option<String>) {
    if let Ok(mut slot) = GITHUB_TOKEN.lock() {
        *slot = token.filter(|t| !t.is_empty());
    }
}

fn github_token() -> Option<String> {
    GITHUB_TOKEN.lock().ok().and_then(|slot| slot.clone())
}

/// origin のURLを返す（なければ None）。
pub fn remote_url(path: &Path) -> Option<String> {
    let repo = locate(path)?;
    let output = run_git_query(&repo.root, &["remote", "get-url", "origin"]).ok()?;
    if !output.status.success() {
        return None;
    }
    let url = decode_text_bytes(&output.stdout).trim().to_string();
    if url.is_empty() { None } else { Some(url) }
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
    /// 不正なUTF-8を含むファイル名では置換文字入りの表示用文字列。
    pub rel_path: String,
    /// 相対パスの正確なバイト列（`/` 区切り）。
    /// stage/discard等には `*_bytes` 系APIへこちらを渡すと正確に扱える。
    pub rel_path_bytes: Vec<u8>,
    /// 変更種別。`M`（変更）/`A`（追加）/`D`（削除）/`R`（リネーム）/
    /// `C`（競合）/`U`（未追跡）など。未追跡は常に `U`、競合は常に `C`。
    pub status: char,
    /// ステージ済み（インデックス側）の変更なら `true`、
    /// 作業ツリー側の変更・未追跡・競合なら `false`。
    pub staged: bool,
    /// 追加行数（`git diff --numstat`）。バイナリ・取得不能なら `None`。
    /// 未追跡ファイルは全行数（大きすぎる場合・件数上限超過時は `None`）。
    pub added: Option<usize>,
    /// 削除行数。バイナリ・取得不能なら `None`。
    pub deleted: Option<usize>,
    /// リネーム／コピーの旧パス（ルート相対）。それ以外は `None`。
    /// diff取得時に全体statusを再実行せずに済むよう保持する。
    pub orig_path: Option<String>,
    /// 旧パスの正確なバイト列。
    pub orig_path_bytes: Option<Vec<u8>>,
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
    /// 変更件数が上限（[`MAX_STATUS_ENTRIES`]）を超えて一覧が
    /// 切り詰められたか。`true` のとき `changes` は全体の一部でしかない。
    pub truncated: bool,
}

/// `git status` の変更エントリ取得上限。
/// 巨大な未追跡ツリーでも全列挙で固まらないよう、ここで打ち切る。
pub const MAX_STATUS_ENTRIES: usize = 5000;

/// リポジトリ全体の状態を取得する。
///
/// `path` はリポジトリ内の任意のファイル／ディレクトリでよい。
/// `git status --porcelain=v1 -z --branch --untracked-files=all` を解析する
/// （`-z` と `core.quotepath=false` により日本語ファイル名が壊れない）。
/// 変更が [`MAX_STATUS_ENTRIES`] 件を超える場合は打ち切り、
/// [`RepoStatus::truncated`] が `true` になる。
/// リポジトリ外・git 未インストールの場合は `None`。
pub fn repo_status(path: &Path) -> Option<RepoStatus> {
    repo_status_result(path).ok().flatten()
}

/// [`repo_status`] のエラー付き版。リポジトリはあるのに `git status` が
/// 失敗した場合は理由を返す（「リポジトリなし」と区別して表示するため）。
pub fn repo_status_result(path: &Path) -> Result<Option<RepoStatus>, String> {
    let Some(repo) = locate(path) else {
        return Ok(None);
    };
    let (branch_line, entries, status_truncated) =
        status_entries_limited(&repo.root, None, MAX_STATUS_ENTRIES)?;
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
    // 未追跡ファイルの行数集計は総量に上限を付ける
    // （1件8MBまで読む処理を数千件分繰り返さない）。
    const MAX_UNTRACKED_COUNTED: usize = 200;
    const MAX_UNTRACKED_COUNT_BYTES: u64 = 16 * 1024 * 1024;
    let mut untracked_counted = 0usize;
    let mut untracked_bytes: u64 = 0;
    let mut changes = Vec::new();
    for entry in entries {
        if entry.x == '?' && entry.y == '?' {
            let full = join_rel_bytes(&repo.root, &entry.path_bytes);
            let size = std::fs::symlink_metadata(&full)
                .map(|m| m.len())
                .unwrap_or(0);
            let added = if untracked_counted < MAX_UNTRACKED_COUNTED
                && untracked_bytes.saturating_add(size) <= MAX_UNTRACKED_COUNT_BYTES
            {
                untracked_counted += 1;
                untracked_bytes = untracked_bytes.saturating_add(size);
                count_file_lines(&full)
            } else {
                None
            };
            changes.push(ChangeEntry {
                rel_path: entry.path,
                rel_path_bytes: entry.path_bytes,
                status: 'U',
                staged: false,
                added,
                deleted: added.map(|_| 0),
                orig_path: None,
                orig_path_bytes: None,
            });
        } else if entry.x == '!' && entry.y == '!' {
            // ignored は通常表示されないが、念のため除外する。
            continue;
        } else if is_conflict(entry.x, entry.y) {
            let (added, deleted) = stats_for(&work_stats, &entry.path_bytes);
            changes.push(ChangeEntry {
                rel_path: entry.path,
                rel_path_bytes: entry.path_bytes,
                status: 'C',
                staged: false,
                added,
                deleted,
                orig_path: entry.orig_path,
                orig_path_bytes: entry.orig_path_bytes,
            });
        } else {
            if entry.x != ' ' {
                let (added, deleted) = stats_for(&staged_stats, &entry.path_bytes);
                changes.push(ChangeEntry {
                    rel_path: entry.path.clone(),
                    rel_path_bytes: entry.path_bytes.clone(),
                    status: entry.x,
                    staged: true,
                    added,
                    deleted,
                    orig_path: entry.orig_path.clone(),
                    orig_path_bytes: entry.orig_path_bytes.clone(),
                });
            }
            if entry.y != ' ' {
                let (added, deleted) = stats_for(&work_stats, &entry.path_bytes);
                changes.push(ChangeEntry {
                    rel_path: entry.path,
                    rel_path_bytes: entry.path_bytes,
                    status: entry.y,
                    staged: false,
                    added,
                    deleted,
                    orig_path: entry.orig_path,
                    orig_path_bytes: entry.orig_path_bytes,
                });
            }
        }
    }
    Ok(Some(RepoStatus {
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
        truncated: status_truncated,
    }))
}

/// リポジトリのgit状態スタンプを、gitプロセスなしで取得する。
///
/// `.git/HEAD`・操作状態ファイル（MERGE_HEAD等）・`packed-refs`・
/// `refs/` 配下のref・`.git/index`・サブモジュールのHEAD/indexの
/// メタデータ（サイズ・更新時刻）をハッシュする。内容の全読みはしない
/// ので、refやpacked-refsが巨大でもポーリングが重くならない
/// （件数にも上限がある）。外部（ターミナル等）で pull / commit /
/// checkout / stage / fetch / マージ開始が行われると値が変わるので、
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
        // 参照名が .git の外を指す細工を弾く。
        if !is_safe_ref_name(reference) {
            return None;
        }
        let common = common_git_dir(&dir);
        if let Ok(hash) = std::fs::read_to_string(common.join(reference)) {
            let hash = hash.trim();
            if !hash.is_empty() {
                return Some(hash.to_string());
            }
        }
        return packed_ref_hash(&common, reference);
    }
    if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(head.to_string());
    }
    None
}

/// packed-refs から参照のハッシュを探す（巨大でも全読みしない）。
fn packed_ref_hash(common: &Path, reference: &str) -> Option<String> {
    use std::io::BufRead;
    let file = std::fs::File::open(common.join("packed-refs")).ok()?;
    let reader = std::io::BufReader::new(file);
    for line in reader.lines().take(200_000) {
        let line = line.ok()?;
        let mut parts = line.split_whitespace();
        if let (Some(hash), Some(name)) = (parts.next(), parts.next())
            && name == reference
        {
            return Some(hash.to_string());
        }
    }
    None
}

/// 参照名が `refs/` 配下の通常の形か（`..` 等で外を指さないか）。
fn is_safe_ref_name(reference: &str) -> bool {
    reference.starts_with("refs/")
        && !reference.contains("..")
        && !reference.contains('\\')
        && reference
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

/// ファイルのメタデータ（サイズ・更新時刻）をハッシュへ混ぜる。
fn hash_file_meta(path: &Path, hasher: &mut std::collections::hash_map::DefaultHasher) {
    use std::hash::Hash;
    path.hash(hasher);
    match std::fs::metadata(path) {
        Ok(meta) => {
            meta.len().hash(hasher);
            if let Ok(modified) = meta.modified()
                && let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                elapsed.as_nanos().hash(hasher);
            }
        }
        Err(_) => {
            0u8.hash(hasher);
        }
    }
}

/// ルートに対するスタンプ計算本体（[`repo_stamp`] 参照）。
fn stamp_for_root(root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let Some(dir) = git_dir(root) else {
        return 0;
    };
    let common = common_git_dir(&dir);
    // HEAD（ブランチ切替・detached化）は小さいので内容も見る。
    if let Ok(head) = std::fs::read(dir.join("HEAD")) {
        head.hash(&mut hasher);
    }
    // 操作状態（マージ／リベース／cherry-pick等の開始・終了）。
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "BISECT_LOG",
        "sequencer",
        "rebase-merge",
        "rebase-apply",
    ] {
        hash_file_meta(&dir.join(name), &mut hasher);
    }
    // packed-refs（fetch・gc等）。巨大になり得るのでメタデータだけ見る。
    hash_file_meta(&common.join("packed-refs"), &mut hasher);
    // スタッシュの reflog（最新以外を削除しても refs/stash 自体は
    // 変わらないため、外部でのスタッシュ操作を検知できるよう見る）。
    hash_file_meta(&common.join("logs/refs/stash"), &mut hasher);
    // config（上流ブランチ変更等でahead/behindが変わる）。
    hash_file_meta(&common.join("config"), &mut hasher);
    // loose refs（ブランチ・タグ・リモート追跡ブランチの移動）。
    // 件数上限付きで、内容ではなくメタデータを見る。
    let mut refs = Vec::new();
    collect_ref_files(&common.join("refs"), &mut refs, 0);
    refs.sort();
    refs.len().hash(&mut hasher);
    for path in &refs {
        hash_file_meta(path, &mut hasher);
    }
    // index（ステージ操作）。worktreeでは各worktreeのgitディレクトリ側。
    hash_file_meta(&dir.join("index"), &mut hasher);
    // サブモジュール: 本体のindex（gitlink）が変わらなくても、
    // サブモジュール側のHEAD/indexが動いたら再取得させる。
    hash_file_meta(&root.join(".gitmodules"), &mut hasher);
    for submodule in submodule_paths(root) {
        if let Some(sub_dir) = git_dir(&root.join(&submodule)) {
            if let Ok(head) = std::fs::read(sub_dir.join("HEAD")) {
                head.hash(&mut hasher);
            }
            hash_file_meta(&sub_dir.join("index"), &mut hasher);
        }
    }
    hasher.finish()
}

/// `.gitmodules` からサブモジュールの相対パス一覧を読む（上限付き）。
fn submodule_paths(root: &Path) -> Vec<PathBuf> {
    const MAX_SUBMODULES: usize = 64;
    let Ok(bytes) = read_file_capped(&root.join(".gitmodules"), 256 * 1024) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes.0);
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("path")
            && let Some((_, value)) = rest.split_once('=')
        {
            let value = value.trim().trim_matches('"');
            // リポジトリ外を指すパスは無視する。
            if !value.is_empty()
                && !value.starts_with('/')
                && !value.split('/').any(|c| c == ".." || c.is_empty())
            {
                paths.push(PathBuf::from(value));
                if paths.len() >= MAX_SUBMODULES {
                    break;
                }
            }
        }
    }
    paths
}

/// `refs/` 配下のファイルパスを再帰的に集める（深さ・件数上限付き）。
fn collect_ref_files(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    const MAX_REFS: usize = 2000;
    const MAX_DEPTH: usize = 10;
    if depth > MAX_DEPTH || out.len() >= MAX_REFS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_REFS {
            return;
        }
        let path = entry.path();
        // シンボリックリンクのディレクトリは辿らない（循環・外部参照防止）。
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            collect_ref_files(&path, out, depth + 1);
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
    /// 作者メールアドレス。
    pub email: String,
    /// コミットメッセージ本文（件名を除く、なければ空）。
    pub body: String,
    /// 作者日時（ローカル時刻、`YYYY-MM-DD HH:MM` 形式）。
    pub date: String,
    /// このコミットを指す参照（例: `HEAD -> main`、`tag: v1`）。
    /// 参照がなければ空の `Vec`。カンマ入りブランチ名も1件として保つ。
    pub refs: Vec<String>,
}

/// リポジトリ全体のコミット履歴を新しい順に最大 `limit` 件返す。
///
/// ファイル限定ではない。まだコミットが1件もないリポジトリでは空の `Vec`。
/// リポジトリ外の場合は `Err`。`limit` は [`MAX_HISTORY_LIMIT`] で頭打ち。
///
/// 参照バッジは `git log --format=%D` のカンマ区切りを分割せず、
/// `git for-each-ref` を別に引いてハッシュで突き合わせる
/// （カンマ入りブランチ名が2件に割れるのを防ぐ）。
pub fn repo_log(path: &Path, limit: usize) -> Result<Vec<LogEntry>, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    if !head_exists(&repo.root) {
        return Ok(Vec::new());
    }
    let limit = limit.min(MAX_HISTORY_LIMIT).to_string();
    let output = run_git_os(
        &repo.root,
        &[
            "log".into(),
            "-n".into(),
            limit.into(),
            "--date=format:%Y-%m-%d %H:%M".into(),
            "--format=%H%x1f%s%x1f%an%x1f%ad%x1f%ae%x1f%b".into(),
            "-z".into(),
        ],
        &RunOptions {
            max_stdout: 4 * 1024 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )?;
    if !output.status.success() && !output.stdout_truncated {
        return Err(summarize_output(&output));
    }
    let refs_by_hash = refs_by_hash(&repo.root);
    let mut entries = Vec::new();
    for record in output.stdout.split(|b| *b == 0) {
        if record.is_empty() {
            continue;
        }
        let text = decode_text_bytes(record);
        let fields: Vec<&str> = text.splitn(6, '\u{1f}').collect();
        if fields.len() < 6 {
            continue;
        }
        let hash = fields[0].to_string();
        let refs = refs_by_hash.get(&hash).cloned().unwrap_or_default();
        entries.push(LogEntry {
            hash,
            subject: fields[1].to_string(),
            author: fields[2].to_string(),
            date: fields[3].trim().to_string(),
            email: fields[4].trim().to_string(),
            body: fields[5].trim().to_string(),
            refs,
        });
    }
    Ok(entries)
}

/// 全refをハッシュ → バッジ文字列一覧にまとめる。
///
/// `HEAD -> main` を先頭に、ローカルブランチ、リモートブランチ、
/// `tag: <名前>`、その他の参照の順。注釈付きタグは peel 先の
/// コミットに付ける。失敗時は空（バッジなしで履歴だけ表示する）。
fn refs_by_hash(root: &Path) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let head_branch = match head_state(root) {
        HeadState::Branch(name) | HeadState::Unborn(name) => Some(name),
        _ => None,
    };
    let head = head_hash(root);
    let output = run_git_os(
        root,
        &[
            "for-each-ref".into(),
            "--format=%(objectname)%00%(*objectname)%00%(refname)%00%(HEAD)".into(),
        ],
        &RunOptions {
            max_stdout: 4 * 1024 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    );
    if let Ok(output) = output
        && (output.status.success() || output.stdout_truncated)
    {
        let text = String::from_utf8_lossy(&output.stdout);
        // 種別順に並べるため (順位, バッジ) で集める。
        let mut ranked: HashMap<String, Vec<(usize, String)>> = HashMap::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\0').collect();
            if fields.len() < 4 {
                continue;
            }
            let (object, peeled, refname) = (fields[0], fields[1], fields[2]);
            let hash = if peeled.is_empty() { object } else { peeled };
            let (rank, badge) = if let Some(name) = refname.strip_prefix("refs/heads/") {
                if head_branch.as_deref() == Some(name) {
                    (0, format!("HEAD -> {name}"))
                } else {
                    (1, name.to_string())
                }
            } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
                (2, name.to_string())
            } else if let Some(name) = refname.strip_prefix("refs/tags/") {
                (3, format!("tag: {name}"))
            } else if let Some(name) = refname.strip_prefix("refs/") {
                (4, name.to_string())
            } else {
                continue;
            };
            ranked
                .entry(hash.to_string())
                .or_default()
                .push((rank, badge));
        }
        for (hash, mut badges) in ranked {
            badges.sort_by_key(|(rank, _)| *rank);
            map.insert(hash, badges.into_iter().map(|(_, b)| b).collect());
        }
    }
    // detached HEAD では HEAD バッジだけを付ける。
    if head_branch.is_none()
        && let Some(head) = head
    {
        map.entry(head).or_default().insert(0, "HEAD".to_string());
    }
    map
}

/// ブランチ一覧の1件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchEntry {
    /// ブランチ名。リモートブランチは `origin/main` のような
    /// リモート名込みの名前。
    pub name: String,
    /// 現在チェックアウト中のブランチか（ローカルのみ）。
    pub current: bool,
    /// リモート追跡ブランチか。
    pub remote: bool,
    /// 上流ブランチ（`origin/main` 等）。設定がなければ `None`。
    pub upstream: Option<String>,
}

/// ブランチ一覧と HEAD の状態。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchList {
    /// 現在のブランチ名。detached HEAD では `None`。
    pub current: Option<String>,
    /// detached HEAD の短縮ハッシュ。ブランチ上では `None`。
    pub detached: Option<String>,
    /// ローカルブランチ（現在→名前順）→リモートブランチ（名前順）。
    pub branches: Vec<BranchEntry>,
}

/// ブランチ名として安全に argv へ渡せるか検証する。
/// git の ref 名規則のうち、オプション誤認（先頭 `-`）と
/// パストラバーサル的な名前を弾く。最終判定は git 側でも行う。
fn validate_branch_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let invalid = name.is_empty()
        || name.starts_with('-')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.ends_with(".lock")
        || name.contains("..")
        || name.contains("@{")
        || name.contains("//")
        || name == "@"
        || name == "HEAD"
        || name.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, ':' | '?' | '*' | '[' | '\\' | '~' | '^')
        })
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"));
    if invalid {
        Err(format!("不正なブランチ名です: {name}"))
    } else {
        Ok(name.to_string())
    }
}

/// ローカル＋リモート追跡ブランチの一覧を返す。
///
/// `git for-each-ref` 1回で取得する。リモートの `HEAD` シンボリック
/// 参照（`origin/HEAD`）は一覧から除く。リポジトリ外・git 未導入は `Err`。
pub fn list_branches(path: &Path) -> Result<BranchList, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let output = run_git_query(
        &repo.root,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(HEAD)%09%(upstream:short)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    if !output.status.success() {
        return Err(format!(
            "ブランチ一覧を取得できませんでした: {}",
            summarize_output(&output)
        ));
    }
    let (current, detached) = match head_state(&repo.root) {
        HeadState::Branch(name) | HeadState::Unborn(name) => (Some(name), None),
        HeadState::Detached(short) => (None, Some(short)),
        HeadState::Unknown => {
            let name = branch_name(&repo.root);
            if name.is_empty() {
                (None, None)
            } else {
                (Some(name), None)
            }
        }
    };
    let text = decode_text_bytes(&output.stdout);
    let mut branches = Vec::new();
    for line in text.lines() {
        let mut fields = line.split('\t');
        let Some(refname) = fields.next() else {
            continue;
        };
        let head_mark = fields.next().unwrap_or("");
        let upstream = fields.next().unwrap_or("").trim();
        let (name, remote) = if let Some(name) = refname.strip_prefix("refs/heads/") {
            (name.to_string(), false)
        } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
            // origin/HEAD は既定ブランチへのシンボリック参照なので出さない
            if name.ends_with("/HEAD") {
                continue;
            }
            (name.to_string(), true)
        } else {
            continue;
        };
        branches.push(BranchEntry {
            current: !remote
                && (head_mark.trim() == "*" || current.as_deref() == Some(name.as_str())),
            name,
            remote,
            upstream: if upstream.is_empty() {
                None
            } else {
                Some(upstream.to_string())
            },
        });
    }
    // 現在のブランチを先頭に、ローカル→リモートの順で名前順
    branches.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then(a.remote.cmp(&b.remote))
            .then(a.name.cmp(&b.name))
    });
    Ok(BranchList {
        current,
        detached,
        branches,
    })
}

/// ブランチ切替の失敗を、データ損失を避ける案内付きの文にする。
fn checkout_error(output: &Output) -> String {
    let detail = summarize_output(output);
    let stderr = decode_text_bytes(&output.stderr);
    if stderr.contains("would be overwritten")
        || stderr.contains("local changes")
        || stderr.contains("untracked working tree files")
    {
        format!(
            "作業ツリーの変更と競合するため切り替えできませんでした。変更をコミットするか退避してから再試行してください: {detail}"
        )
    } else {
        format!("ブランチを切り替えできませんでした: {detail}")
    }
}

/// ブランチへ切り替える。`remote=true` の場合はリモート追跡ブランチ
/// （`origin/feature` 等）から同名のローカル追跡ブランチを作って
/// 切り替える（既にローカルがあればそちらへ切り替える）。
///
/// 作業ツリーの変更と競合する場合は git が拒否し、変更は失われない。
/// 未保存タブの扱いは呼び出し側（UI）の責任。
pub fn checkout_branch(path: &Path, name: &str, remote: bool) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let name = validate_branch_name(name)?;
    if remote {
        // origin/feature/x → ローカル feature/x
        let local = name
            .split_once('/')
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_else(|| name.clone());
        let local = validate_branch_name(&local)?;
        let exists = run_git_query(
            &repo.root,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{local}"),
            ],
        )
        .map(|output| output.status.success())
        .unwrap_or(false);
        let args: Vec<&str> = if exists {
            vec!["switch", &local]
        } else {
            vec!["switch", "--track", &name]
        };
        let mut output = run_git(&repo.root, &args)?;
        // リモート設定が消えている等で追跡設定だけ失敗する場合は、
        // 上流なしのローカルブランチとして作り直す
        if !exists
            && !output.status.success()
            && decode_text_bytes(&output.stderr).contains("cannot set up tracking")
        {
            output = run_git(&repo.root, &["switch", "-c", &local, &name])?;
        }
        if output.status.success() {
            Ok(format!("ブランチを切り替えました: {local}"))
        } else {
            Err(checkout_error(&output))
        }
    } else {
        let output = run_git(&repo.root, &["switch", &name])?;
        if output.status.success() {
            Ok(format!("ブランチを切り替えました: {name}"))
        } else {
            Err(checkout_error(&output))
        }
    }
}

/// 新しいブランチを作って切り替える（現在の HEAD から分岐）。
/// 同名ブランチが既にある場合や名前が不正な場合は `Err`。
pub fn create_branch(path: &Path, name: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let name = validate_branch_name(name)?;
    // git の ref 名規則で最終判定する（HEAD 等もここで弾かれる）
    let check = run_git_query(&repo.root, &["check-ref-format", "--branch", &name])?;
    if !check.status.success() {
        return Err(format!("不正なブランチ名です: {name}"));
    }
    let output = run_git(&repo.root, &["switch", "-c", &name])?;
    if output.status.success() {
        Ok(format!("ブランチを作成しました: {name}"))
    } else {
        let stderr = decode_text_bytes(&output.stderr);
        if stderr.contains("already exists") {
            Err(format!("同名のブランチが既にあります: {name}"))
        } else {
            Err(checkout_error(&output))
        }
    }
}

/// スタッシュ一覧の1件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashEntry {
    /// `stash@{index}` の index（0が最新）。
    pub index: usize,
    /// `stash@{0}` 形式の参照（[`apply_stash`] 等にそのまま渡せる）。
    pub reference: String,
    /// スタッシュコミットのフルハッシュ。一覧取得後に別のスタッシュが
    /// 追加／削除されると index がずれるため、操作時は
    /// [`apply_stash`] の `expected_hash` にこれを渡して取り違えを防ぐ。
    pub hash: String,
    /// 作成日時（ローカル時刻、`YYYY-MM-DD HH:MM` 形式）。
    pub date: String,
    /// メッセージ（`On main: …` の接頭辞を除いた部分）。
    /// メッセージなしで作成した場合は元のコミット件名を含む。
    pub message: String,
    /// 作成時のブランチ名。判定できない場合は `None`。
    pub branch: Option<String>,
}

/// スタッシュ一覧の取得上限（巨大な reflog でも固まらないよう打ち切る）。
pub const MAX_STASH_ENTRIES: usize = 500;

/// スタッシュ参照が `stash@{N}` の正規形か検証し、index を返す。
/// オプション誤認（`--index` 等）や reflog の別形式（`stash@{-1}` 等）を
/// argv に渡さないため、数字だけの正規形以外はすべて弾く。
fn validate_stash_reference(reference: &str) -> Result<usize, String> {
    let invalid = || format!("不正なスタッシュ参照です: {reference}");
    let digits = reference
        .strip_prefix("stash@{")
        .and_then(|rest| rest.strip_suffix('}'))
        .ok_or_else(invalid)?;
    // 先行ゼロ（stash@{01}）は git が別解釈し得るので正規形だけ許可する
    if digits.is_empty()
        || !digits.chars().all(|c| c.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return Err(invalid());
    }
    let index: usize = digits.parse().map_err(|_| invalid())?;
    if index > 100_000 {
        return Err(invalid());
    }
    Ok(index)
}

/// スタッシュの reflog 件名（`On main: msg` / `WIP on main: abc 件名`）を
/// ブランチ名とメッセージに分ける。ブランチ名に `:` は使えないので
/// 最初の `: ` で分けてよい。形式が違えば全体をメッセージにする。
fn parse_stash_subject(subject: &str) -> (Option<String>, String) {
    for prefix in ["On ", "WIP on "] {
        if let Some(rest) = subject.strip_prefix(prefix)
            && let Some((branch, message)) = rest.split_once(": ")
            && !branch.is_empty()
        {
            return (Some(branch.to_string()), message.to_string());
        }
    }
    (None, subject.to_string())
}

/// スタッシュ一覧を新しい順に返す（最大 [`MAX_STASH_ENTRIES`] 件）。
/// リポジトリ外・git 未導入は `Err`。スタッシュがなければ空の `Vec`。
pub fn list_stashes(path: &Path) -> Result<Vec<StashEntry>, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let output = run_git_query(
        &repo.root,
        &["stash", "list", "--format=%gd%x09%H%x09%ci%x09%gs"],
    )?;
    if !output.status.success() {
        return Err(format!(
            "スタッシュ一覧を取得できませんでした: {}",
            summarize_output(&output)
        ));
    }
    let text = decode_text_bytes(&output.stdout);
    let mut entries = Vec::new();
    for line in text.lines() {
        if entries.len() >= MAX_STASH_ENTRIES {
            break;
        }
        // メッセージにタブが含まれても壊れないよう4分割で止める
        let mut fields = line.splitn(4, '\t');
        let (Some(reference), Some(hash), Some(date), Some(subject)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(index) = validate_stash_reference(reference) else {
            continue;
        };
        let (branch, message) = parse_stash_subject(subject);
        entries.push(StashEntry {
            index,
            reference: reference.to_string(),
            hash: hash.trim().to_string(),
            // "2026-12-16 14:50:26 +0900" → "2026-12-16 14:50"
            date: date.chars().take(16).collect(),
            message,
            branch,
        });
    }
    Ok(entries)
}

/// スタッシュを作成・適用してよい状態か確認する。
/// マージ等の操作中・未解決の競合がある間は、競合状態をさらに
/// 壊さないよう拒否する（削除だけは [`drop_stash`] で許可する）。
fn ensure_stash_operable(root: &Path) -> Result<(), String> {
    if let Some(op) = operation_in_progress(root) {
        return Err(format!(
            "{op}の最中のためスタッシュを操作できません（操作を完了／中止してからにしてください）"
        ));
    }
    if has_unmerged(root, None)? {
        return Err(
            "未解決の競合があるためスタッシュを操作できません（競合を解決してからにしてください）"
                .to_string(),
        );
    }
    Ok(())
}

/// 対象スタッシュが存在し、`expected_hash` があれば内容が
/// 一覧取得時と同じか確認する。index のずれによる取り違え防止。
fn verify_stash_target(
    root: &Path,
    reference: &str,
    expected_hash: Option<&str>,
) -> Result<(), String> {
    if let Some(hash) = expected_hash
        && !((hash.len() == 40 || hash.len() == 64) && hash.chars().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(format!("不正なスタッシュ参照です: {reference}"));
    }
    let output = run_git_query(
        root,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("{reference}^{{commit}}"),
        ],
    )?;
    if !output.status.success() {
        return Err(format!(
            "スタッシュが見つかりません（既に削除／適用済みの可能性があります）: {reference}"
        ));
    }
    if let Some(expected) = expected_hash {
        let actual = decode_text_bytes(&output.stdout).trim().to_string();
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "スタッシュ一覧が古くなっています（{reference} の内容が変わりました）。一覧を更新してから再試行してください"
            ));
        }
    }
    Ok(())
}

/// 失敗出力から要点行（競合ファイル・error行）だけを抜き出す。
/// 全文は長く、要約の末尾切り捨てでは競合行が落ちるため。
fn stash_error_detail(output: &Output) -> String {
    let combined = format!(
        "{}\n{}",
        decode_text_bytes(&output.stdout),
        decode_text_bytes(&output.stderr)
    );
    let mut lines: Vec<&str> = Vec::new();
    for line in combined.lines() {
        let line = line.trim_end();
        let interesting = line.contains("CONFLICT")
            || line.starts_with("error:")
            || line.contains("already exists")
            || line.contains("would be overwritten")
            || line.contains("could not restore untracked")
            || line.contains("stash entry is kept");
        if interesting && !lines.contains(&line) {
            lines.push(line);
        }
        if lines.len() >= 10 {
            break;
        }
    }
    if lines.is_empty() {
        summarize_combined(output)
    } else {
        lines.join("\n")
    }
}

/// 現在の変更をスタッシュに退避する（`git stash push`）。
///
/// ステージ済み・未ステージの追跡ファイル変更が対象で、退避後は
/// 作業ツリーが HEAD の状態に戻る（ステージ状態も退避側に入る）。
/// `include_untracked=true` のときだけ未追跡ファイルも含める
/// （無視ファイルは含めない）。`message` は任意（空なら既定の件名）。
///
/// 退避する変更がない場合は成功扱いにせず `Err` を返す。
/// 初回コミット前・マージ等の操作中・未解決の競合がある場合は `Err`。
/// 未保存タブの扱いは呼び出し側（UI）の責任。
pub fn create_stash(
    path: &Path,
    message: Option<&str>,
    include_untracked: bool,
) -> Result<String, String> {
    let message = message.map(str::trim).filter(|m| !m.is_empty());
    if let Some(message) = message
        && (message.chars().count() > 1000 || message.chars().any(|c| c.is_control()))
    {
        return Err("スタッシュのメッセージが長すぎるか、改行・制御文字を含んでいます".to_string());
    }
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    if !head_exists(&repo.root) {
        return Err("初回コミット前はスタッシュを作成できません".to_string());
    }
    ensure_stash_operable(&repo.root)?;
    let mut args: Vec<&str> = vec!["stash", "push"];
    if include_untracked {
        args.push("--include-untracked");
    }
    if let Some(message) = message {
        // -m の値として渡すので、"-" で始まるメッセージでも
        // オプションとして解釈されない
        args.push("-m");
        args.push(message);
    }
    let output = run_git(&repo.root, &args)?;
    let stdout = decode_text_bytes(&output.stdout);
    if output.status.success() {
        // git は変更なしでも終了コード0で "No local changes to save"
        if stdout.contains("No local changes to save") {
            return Err(if include_untracked {
                "退避する変更がありません".to_string()
            } else {
                "退避する変更がありません（未追跡ファイルだけの場合は「未追跡ファイルも含める」を有効にしてください）"
                    .to_string()
            });
        }
        return Ok(match message {
            Some(message) => format!("変更をスタッシュに退避しました: {message}"),
            None => "変更をスタッシュに退避しました".to_string(),
        });
    }
    Err(format!(
        "スタッシュを作成できませんでした\n{}",
        stash_error_detail(&output)
    ))
}

/// スタッシュを作業ツリーに適用する（`git stash apply` / `pop`）。
///
/// `pop=true` は適用に成功したときだけスタッシュを削除する。
/// 競合した場合は競合マーカーが作業ツリーに残り、スタッシュは
/// 削除されずに残る（`pop` でも同様）ので、解決後に再適用や
/// 削除を選び直せる。作業ツリーの変更・未追跡ファイルと競合する
/// 場合は git が上書きを拒否し、どちらも失われない。
/// ステージ状態は復元されず、適用された変更は未ステージになる。
///
/// `expected_hash` に一覧取得時の [`StashEntry::hash`] を渡すと、
/// index のずれで別のスタッシュを適用する事故を防げる。
/// マージ等の操作中・未解決の競合がある場合は `Err`。
/// 未保存タブの扱いは呼び出し側（UI）の責任。
pub fn apply_stash(
    path: &Path,
    reference: &str,
    expected_hash: Option<&str>,
    pop: bool,
) -> Result<String, String> {
    validate_stash_reference(reference)?;
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    if !head_exists(&repo.root) {
        return Err("初回コミット前はスタッシュを適用できません".to_string());
    }
    ensure_stash_operable(&repo.root)?;
    verify_stash_target(&repo.root, reference, expected_hash)?;
    let output = run_git(
        &repo.root,
        &["stash", if pop { "pop" } else { "apply" }, reference],
    )?;
    if output.status.success() {
        return Ok(if pop {
            format!("スタッシュを適用して削除しました: {reference}")
        } else {
            format!("スタッシュを適用しました: {reference}")
        });
    }
    let combined = format!(
        "{}\n{}",
        decode_text_bytes(&output.stdout),
        decode_text_bytes(&output.stderr)
    );
    let detail = stash_error_detail(&output);
    if combined.contains("CONFLICT") || combined.contains("Automatic merge failed") {
        Err(format!(
            "競合が発生したためスタッシュを適用できませんでした。競合マーカーのあるファイルを解決してください（{reference}は削除されずに残っています）\n{detail}"
        ))
    } else if combined.contains("would be overwritten") {
        Err(format!(
            "作業ツリーの変更と競合するためスタッシュを適用できませんでした（変更もスタッシュもそのまま残っています。変更をコミットするか退避してから再試行してください）\n{detail}"
        ))
    } else if combined.contains("already exists, no checkout")
        || combined.contains("could not restore untracked")
    {
        Err(format!(
            "未追跡ファイルが既に存在するため、スタッシュ内の未追跡ファイルを復元できませんでした（既存ファイルは上書きされず、スタッシュも残っています。追跡ファイルの変更だけ適用されている場合があります）\n{detail}"
        ))
    } else if combined.contains("No stash entries found")
        || combined.contains("not a valid reference")
    {
        Err(format!(
            "スタッシュが見つかりません（既に削除／適用済みの可能性があります）: {reference}"
        ))
    } else {
        Err(format!(
            "スタッシュを適用できませんでした（スタッシュは残っています）\n{detail}"
        ))
    }
}

/// スタッシュを削除する（`git stash drop`）。元に戻せない。
/// 削除すると後続スタッシュの index が1つずつ繰り上がる。
/// マージ等の操作中でも削除だけは許可する（reflog操作のみのため）。
/// `expected_hash` の意味は [`apply_stash`] と同じ。
pub fn drop_stash(
    path: &Path,
    reference: &str,
    expected_hash: Option<&str>,
) -> Result<String, String> {
    validate_stash_reference(reference)?;
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    verify_stash_target(&repo.root, reference, expected_hash)?;
    let output = run_git(&repo.root, &["stash", "drop", reference])?;
    if output.status.success() {
        Ok(format!("スタッシュを削除しました: {reference}"))
    } else {
        Err(format!(
            "スタッシュを削除できませんでした\n{}",
            stash_error_detail(&output)
        ))
    }
}

/// ファイルをステージする（`git add`）。
///
/// `path` はリポジトリ内の任意のファイル／ディレクトリ、`rel_path` は
/// リポジトリルート相対パス（`/` 区切り）。`rel_path` が `..` などで
/// リポジトリ外を指す場合は `Err`。削除された追跡ファイルもステージできる。
///
/// 競合中のファイルは、競合マーカー（`<<<<<<<` 等）が残っている間は
/// ステージできない（`git add` が未解決のまま解決済みにしてしまうため）。
/// マーカーを消して解決した後はステージできる。
/// リネーム先だけをステージした場合、旧パスの削除は別途ステージが必要
/// （単一ファイル操作として範囲を広げない）。
pub fn stage_file(path: &Path, rel_path: &str) -> Result<String, String> {
    let rel_path = validate_rel_path(rel_path)?;
    stage_file_bytes(path, rel_path.as_bytes())
}

/// [`stage_file`] のバイト列版（不正なUTF-8のファイル名用）。
/// `rel_path_bytes` は [`ChangeEntry::rel_path_bytes`] をそのまま渡せる。
pub fn stage_file_bytes(path: &Path, rel_path_bytes: &[u8]) -> Result<String, String> {
    let (repo, rel_bytes) = locate_for_rel_bytes(path, rel_path_bytes)?;
    let rel_path = String::from_utf8_lossy(&rel_bytes).into_owned();
    ensure_no_conflict_markers(&repo.root, &rel_bytes)?;
    let spec = literal_pathspec_bytes(&rel_bytes);
    run_git_ok_os(&repo.root, &["add".into(), "--".into(), spec])?;
    if is_submodule_path(&repo.root, &rel_bytes) {
        return Ok(format!(
            "サブモジュールのコミット位置だけをステージしました: {rel_path}"
        ));
    }
    Ok(format!("ステージしました: {rel_path}"))
}

/// 競合中ファイルに競合マーカーが残っていれば `Err`。
fn ensure_no_conflict_markers(root: &Path, rel_bytes: &[u8]) -> Result<(), String> {
    if !has_unmerged(root, Some(rel_bytes))? {
        return Ok(());
    }
    let target = join_rel_bytes(root, rel_bytes);
    // 削除で解決した場合はファイルが無い。そのままステージしてよい。
    let Ok((bytes, _)) = read_file_capped(&target, 16 * 1024 * 1024) else {
        return Ok(());
    };
    if has_conflict_markers(&bytes) {
        return Err(format!(
            "競合マーカーが残っているためステージできません（解決してからステージしてください）: {}",
            String::from_utf8_lossy(rel_bytes)
        ));
    }
    Ok(())
}

/// 競合マーカー行（`<<<<<<<` / `=======` / `>>>>>>>` / `|||||||`）があるか。
fn has_conflict_markers(bytes: &[u8]) -> bool {
    bytes.split(|b| *b == b'\n').any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        [
            b"<<<<<<<".as_slice(),
            b">>>>>>>".as_slice(),
            b"|||||||".as_slice(),
        ]
        .iter()
        .any(|marker| {
            line.starts_with(marker) && (line.len() == marker.len() || line[marker.len()] == b' ')
        }) || line == b"======="
    })
}

/// そのパスがサブモジュール（gitlink）か。
fn is_submodule_path(root: &Path, rel_bytes: &[u8]) -> bool {
    let target = join_rel_bytes(root, rel_bytes);
    if target.join(".git").exists() {
        return true;
    }
    // チェックアウトされていないサブモジュールは index のモードで判定する。
    let spec = literal_pathspec_bytes(rel_bytes);
    run_git_os(
        root,
        &[
            "ls-files".into(),
            "-s".into(),
            "-z".into(),
            "--".into(),
            spec,
        ],
        &RunOptions::query(),
    )
    .map(|o| {
        o.status.success()
            && o.stdout
                .split(|b| *b == 0)
                .any(|entry| entry.starts_with(b"160000 "))
    })
    .unwrap_or(false)
}

/// ファイルのステージを解除する（`git restore --staged`）。
///
/// 初回コミット前（HEAD がない）場合は `git reset -- <path>` に切り替える。
/// リネームは新旧両パスを解除する。競合中のファイルは解除できない
/// （競合ステージを壊すため）。`rel_path` の検証は [`stage_file`] と同じ。
pub fn unstage_file(path: &Path, rel_path: &str) -> Result<String, String> {
    let rel_path = validate_rel_path(rel_path)?;
    unstage_file_bytes(path, rel_path.as_bytes())
}

/// [`unstage_file`] のバイト列版。
pub fn unstage_file_bytes(path: &Path, rel_path_bytes: &[u8]) -> Result<String, String> {
    let (repo, rel_bytes) = locate_for_rel_bytes(path, rel_path_bytes)?;
    let rel_path = String::from_utf8_lossy(&rel_bytes).into_owned();
    if has_unmerged(&repo.root, Some(&rel_bytes))? {
        return Err(format!("競合中のためステージを解除できません: {rel_path}"));
    }
    // リネームは新旧両パスを解除しないと旧パスの削除だけステージに残る。
    let literal_specs: Vec<OsString> = rename_counterparts_bytes(&repo.root, &rel_bytes)
        .iter()
        .map(|s| literal_pathspec_bytes(s))
        .collect();
    unstage_specs(&repo.root, &literal_specs)?;
    Ok(format!("ステージを解除しました: {rel_path}"))
}

/// 指定パスのステージ解除本体（旧gitフォールバック付き）。
fn unstage_specs(root: &Path, literal_specs: &[OsString]) -> Result<(), String> {
    if head_exists(root) {
        let mut args: Vec<OsString> = vec!["restore".into(), "--staged".into(), "--".into()];
        args.extend(literal_specs.iter().cloned());
        if let Err(original) = run_git_ok_os(root, &args) {
            // restore がない古い git 向けのフォールバック。
            let mut fallback: Vec<OsString> =
                vec!["reset".into(), "-q".into(), "HEAD".into(), "--".into()];
            fallback.extend(literal_specs.iter().cloned());
            run_git_ok_os(root, &fallback).map_err(|_| original)?;
        }
    } else {
        let mut args: Vec<OsString> = vec!["reset".into(), "-q".into(), "--".into()];
        args.extend(literal_specs.iter().cloned());
        run_git_ok_os(root, &args)?;
    }
    Ok(())
}

/// [`discard_file_scoped`] で破棄する範囲。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscardScope {
    /// 作業ツリー側だけをインデックスの状態に戻す（ステージ済み変更は残る）。
    /// 未追跡ファイルは削除する。ステージ済み削除後に再作成された
    /// ファイルは、その再作成分だけを削除する。
    Worktree,
    /// ステージ済み変更だけを解除する（作業ツリーの内容は残る）。
    /// ステージ済み新規追加は未追跡ファイルに戻る。
    Staged,
    /// ステージ済み・未ステージの両方を HEAD の状態に戻す。
    /// 未追跡・ステージ済み新規追加ファイルは削除する。
    All,
}

/// ファイルの変更をすべて破棄する（[`DiscardScope::All`]）。
///
/// **破壊的操作**: 追跡ファイルはステージ済み・未ステージの両方を
/// HEAD に戻し、未追跡ファイルとステージ済み新規追加ファイルは
/// ファイルごと削除する。範囲を限定したい場合は
/// [`discard_file_scoped`] を使うこと。競合中は `Err`。
pub fn discard_file(path: &Path, rel_path: &str) -> Result<String, String> {
    discard_file_scoped(path, rel_path, DiscardScope::All)
}

/// 範囲を指定してファイルの変更を破棄する。
///
/// - [`DiscardScope::Worktree`]： 作業ツリーだけをインデックスに戻す。
///   未追跡ファイルは削除する（削除先がリポジトリ内であることを検証する）。
/// - [`DiscardScope::Staged`]： ステージだけを解除し、作業ツリーは残す。
/// - [`DiscardScope::All`]： 両方を HEAD に戻す。ステージ済み削除後に
///   再作成されたファイルも含めて HEAD の内容に戻る
///   （再作成分だけ消えて削除が残ることはない）。リネームは新旧両パスを戻す。
///
/// 競合中のファイル、マージ／リベース等の操作中の
/// `Staged` / `All`、サブモジュールは `Err`。
pub fn discard_file_scoped(
    path: &Path,
    rel_path: &str,
    scope: DiscardScope,
) -> Result<String, String> {
    let rel_path = validate_rel_path(rel_path)?;
    discard_file_scoped_bytes(path, rel_path.as_bytes(), scope)
}

/// [`discard_file_scoped`] のバイト列版。
pub fn discard_file_scoped_bytes(
    path: &Path,
    rel_path_bytes: &[u8],
    scope: DiscardScope,
) -> Result<String, String> {
    let (repo, rel_bytes) = locate_for_rel_bytes(path, rel_path_bytes)?;
    let rel_path = String::from_utf8_lossy(&rel_bytes).into_owned();
    if scope != DiscardScope::Worktree
        && let Some(op) = operation_in_progress(&repo.root)
    {
        return Err(format!(
            "{op}の最中はステージ済み変更を破棄できません: {rel_path}"
        ));
    }
    if is_submodule_path(&repo.root, &rel_bytes) {
        return Err(format!(
            "サブモジュールは破棄できません（サブモジュール側で操作してください）: {rel_path}"
        ));
    }
    // 対象限定statusで未追跡・削除・競合を見て、リネームだけ
    // 未追跡を列挙しない全体statusで探す（pathspec限定では
    // リネームが単なる追加に見えるため）。
    let target_spec = literal_pathspec_bytes(&rel_bytes);
    let (_, mut entries, _) = status_entries_limited(&repo.root, Some(&target_spec), 16)?;
    let rename_possible = entries
        .iter()
        .any(|e| e.x == '?' || e.x == 'D' || e.y == 'D' || e.x == 'A');
    if rename_possible {
        let (_, all_entries, truncated) =
            status_entries_mode(&repo.root, None, MAX_STATUS_ENTRIES, false)?;
        if truncated
            && !all_entries.iter().any(|e| {
                e.x == 'R'
                    && (e.path_bytes == rel_bytes
                        || e.orig_path_bytes.as_deref() == Some(rel_bytes.as_slice()))
            })
        {
            return Err(
                "変更が多すぎるため破棄対象を特定できません（ターミナルで確認してください）"
                    .to_string(),
            );
        }
        for entry in all_entries {
            if entry.x == 'R'
                && (entry.path_bytes == rel_bytes
                    || entry.orig_path_bytes.as_deref() == Some(rel_bytes.as_slice()))
            {
                entries.push(entry);
            }
        }
    }

    let mut specs: Vec<Vec<u8>> = vec![rel_bytes.clone()];
    let mut untracked = false;
    let mut has_tracked_entry = false;
    let mut is_rename = false;
    for entry in &entries {
        let is_rename_source =
            entry.x == 'R' && entry.orig_path_bytes.as_deref() == Some(rel_bytes.as_slice());
        if entry.path_bytes != rel_bytes && !is_rename_source {
            continue;
        }
        if is_conflict(entry.x, entry.y) {
            return Err(format!("競合中のため破棄できません: {rel_path}"));
        }
        if entry.x == '?' && entry.y == '?' && entry.path_bytes == rel_bytes {
            untracked = true;
        } else {
            has_tracked_entry = true;
        }
        // リネームは新旧両パスを戻さないと片側だけ残る。
        if entry.x == 'R' {
            is_rename = true;
            for candidate in std::iter::once(&entry.path_bytes).chain(entry.orig_path_bytes.iter())
            {
                if !specs.contains(candidate) {
                    specs.push(candidate.clone());
                }
            }
        }
    }

    let in_head = specs.iter().any(|s| path_in_head_bytes(&repo.root, s));
    let in_index = path_in_index_bytes(&repo.root, &rel_bytes);
    let literal_specs: Vec<OsString> = specs.iter().map(|s| literal_pathspec_bytes(s)).collect();
    let spec = literal_pathspec_bytes(&rel_bytes);

    match scope {
        DiscardScope::Worktree => {
            if untracked && !has_tracked_entry && !in_index && !in_head {
                remove_worktree_file(&repo.root, &rel_bytes)?;
                return Ok(format!("未追跡ファイルを削除しました: {rel_path}"));
            }
            if untracked && !in_index {
                // ステージ済み削除／リネーム後に再作成されたファイル。
                // 作業ツリー範囲では再作成分だけを消し、ステージは残す。
                remove_worktree_file(&repo.root, &rel_bytes)?;
                return Ok(format!(
                    "再作成されたファイルを削除しました（ステージ済み変更は残ります）: {rel_path}"
                ));
            }
            // インデックスの状態に作業ツリーを戻す。リネームの旧パスは
            // インデックスに無く restore の対象にできないため除く
            // （旧パス指定でもリネーム先の作業ツリーを戻せる）。
            let worktree_specs: Vec<OsString> = specs
                .iter()
                .filter(|candidate| path_in_index_bytes(&repo.root, candidate))
                .map(|candidate| literal_pathspec_bytes(candidate))
                .collect();
            if worktree_specs.is_empty() {
                return Err(format!(
                    "破棄できる作業ツリーの変更がありません: {rel_path}"
                ));
            }
            let mut args: Vec<OsString> = vec!["restore".into(), "--worktree".into(), "--".into()];
            args.extend(worktree_specs.iter().cloned());
            if let Err(original) = run_git_ok_os(&repo.root, &args) {
                let mut fallback: Vec<OsString> = vec!["checkout".into(), "--".into()];
                fallback.extend(worktree_specs);
                run_git_ok_os(&repo.root, &fallback).map_err(|_| original)?;
            }
            Ok(format!(
                "作業ツリーの変更を破棄しました（ステージ済み変更は残ります）: {rel_path}"
            ))
        }
        DiscardScope::Staged => {
            if untracked && !has_tracked_entry {
                return Err(format!("ステージ済み変更がありません: {rel_path}"));
            }
            if in_head || is_rename {
                // インデックスだけ HEAD に戻す（作業ツリーは残る）。
                let mut args: Vec<OsString> = vec![
                    "restore".into(),
                    "--staged".into(),
                    "--source=HEAD".into(),
                    "--".into(),
                ];
                args.extend(literal_specs.iter().cloned());
                if let Err(original) = run_git_ok_os(&repo.root, &args) {
                    let mut fallback: Vec<OsString> =
                        vec!["reset".into(), "-q".into(), "HEAD".into(), "--".into()];
                    fallback.extend(literal_specs);
                    run_git_ok_os(&repo.root, &fallback).map_err(|_| original)?;
                }
                return Ok(format!(
                    "ステージ済み変更を破棄しました（作業ツリーは残ります）: {rel_path}"
                ));
            }
            if in_index {
                // ステージ済み新規追加: インデックスから外すだけ（ファイルは残る）。
                if head_exists(&repo.root) {
                    run_git_ok_os(
                        &repo.root,
                        &[
                            "reset".into(),
                            "-q".into(),
                            "HEAD".into(),
                            "--".into(),
                            spec,
                        ],
                    )?;
                } else {
                    run_git_ok_os(
                        &repo.root,
                        &[
                            "rm".into(),
                            "--cached".into(),
                            "-q".into(),
                            "-f".into(),
                            "--".into(),
                            spec,
                        ],
                    )?;
                }
                return Ok(format!(
                    "ステージを解除しました（ファイルは残ります）: {rel_path}"
                ));
            }
            Err(format!("ステージ済み変更がありません: {rel_path}"))
        }
        DiscardScope::All => {
            if in_head || is_rename {
                // 再作成された未追跡ファイルがあっても、HEAD復元で上書きし
                // ステージ済み削除も含めて戻す（再作成分だけ消える問題の修正）。
                let mut args: Vec<OsString> = vec![
                    "restore".into(),
                    "--staged".into(),
                    "--worktree".into(),
                    "--source=HEAD".into(),
                    "--".into(),
                ];
                args.extend(literal_specs.iter().cloned());
                if let Err(original) = run_git_ok_os(&repo.root, &args) {
                    // restore がない古い git 向けのフォールバック。
                    let mut fallback: Vec<OsString> =
                        vec!["checkout".into(), "HEAD".into(), "--".into()];
                    fallback.extend(literal_specs);
                    run_git_ok_os(&repo.root, &fallback).map_err(|_| original)?;
                }
                return Ok(format!("変更を破棄しました: {rel_path}"));
            }
            if untracked && !in_index {
                remove_worktree_file(&repo.root, &rel_bytes)?;
                return Ok(format!("未追跡ファイルを削除しました: {rel_path}"));
            }
            if in_index {
                // ステージ済み新規追加。消す前にディレクトリでないことを確かめる
                // （インデックスだけ外れてファイルが残る中途半端な状態を避ける）。
                let target = join_rel_bytes(&repo.root, &rel_bytes);
                if let Ok(metadata) = std::fs::symlink_metadata(&target)
                    && metadata.is_dir()
                {
                    return Err(format!("ディレクトリは破棄できません: {rel_path}"));
                }
                if head_exists(&repo.root) {
                    run_git_ok_os(
                        &repo.root,
                        &[
                            "reset".into(),
                            "-q".into(),
                            "HEAD".into(),
                            "--".into(),
                            spec,
                        ],
                    )?;
                } else {
                    run_git_ok_os(
                        &repo.root,
                        &[
                            "rm".into(),
                            "--cached".into(),
                            "-q".into(),
                            "-f".into(),
                            "--".into(),
                            spec,
                        ],
                    )?;
                }
                remove_worktree_file(&repo.root, &rel_bytes)?;
                return Ok(format!("変更を破棄しました: {rel_path}"));
            }
            Err(format!("破棄できる変更がありません: {rel_path}"))
        }
    }
}

/// コミット対象の範囲（[`commit_changes_with_scope`] 用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitScope {
    /// ステージ済み変更だけをコミットする（安全側の既定）。
    StagedOnly,
    /// 全変更（未追跡・削除を含む）を `git add -A` してからコミットする。
    /// 意図しないファイルまで巻き込むため、明示的に選んだときだけ使う。
    AllChanges,
}

/// ステージ済み変更だけをコミットする（安全側の既定）。
///
/// ステージ済み変更がなければ、未ステージ・未追跡の変更があっても
/// コミットせず `Ok("変更なし")` を返す。全変更をコミットしたい場合は
/// 明示的に [`commit_all_changes`] を使うこと。
/// `message` が空（空白のみ）の場合は `Err`。競合中・detached HEAD・
/// リベース等の操作中は `Err`（マージ／cherry-pick完了のための
/// ステージ済みコミットは許可する）。成功時は短縮ハッシュを含む文字列。
pub fn commit_changes(path: &Path, message: &str) -> Result<String, String> {
    commit_changes_with_scope(path, message, CommitScope::StagedOnly)
}

/// 全変更（未追跡・削除を含む）を `git add -A` してからコミットする。
///
/// **明示的な全変更コミット**: 意図しない未追跡ファイルも含めて
/// すべてステージされる。マージ等の操作中は拒否する。
/// それ以外の条件は [`commit_changes`] と同じ。
pub fn commit_all_changes(path: &Path, message: &str) -> Result<String, String> {
    commit_changes_with_scope(path, message, CommitScope::AllChanges)
}

/// 範囲を指定してコミットする（[`CommitScope`] 参照）。
pub fn commit_changes_with_scope(
    path: &Path,
    message: &str,
    scope: CommitScope,
) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("コミットメッセージが空です".to_string());
    }
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    // 全変更コミットは操作中（マージ等）に add -A で競合マーカーや
    // 無関係な変更を巻き込むため拒否する。ステージ済みのみは
    // マージ完了コミットとして許可する。
    ensure_committable(&repo.root, scope == CommitScope::StagedOnly)?;
    if has_unmerged(&repo.root, None)? {
        return Err("競合を解決してからコミットしてください".to_string());
    }

    if scope == CommitScope::AllChanges {
        run_git_ok(&repo.root, &["add", "-A"])?;
    }
    if !has_staged_changes(&repo.root)? {
        return Ok("変更なし".to_string());
    }

    run_git_ok(&repo.root, &["commit", "-m", message])?;
    match run_git_ok(&repo.root, &["rev-parse", "--short", "HEAD"]) {
        Ok(hash) if !hash.is_empty() => Ok(format!("コミットしました: {hash}")),
        _ => Ok("コミットしました".to_string()),
    }
}

/// `git pull --no-edit` してから `git push` する（VSCode の同期）。
///
/// どちらかが失敗したら、どちらで失敗したかを含む要約を `Err` で返す
/// （pull が失敗した場合は push しない）。detached HEAD・マージ等の
/// 操作中は実行しない。
pub fn sync(path: &Path) -> Result<String, String> {
    let pulled = pull(path).map_err(|e| format!("pullに失敗しました: {e}"))?;
    let pushed = push(path).map_err(|e| format!("pushに失敗しました: {e}"))?;
    Ok(format!("pull: {pulled}\npush: {pushed}"))
}

/// そのファイルの HEAD との unified diff テキストを返す。
///
/// ステージ済み・未ステージの両方の変更を含む。未追跡ファイルは
/// 全行追加の diff として自前で生成する（`/dev/null` に依存しない）。
/// シンボリックリンクはリンク先の内容ではなくリンク先パスを表示する。
/// バイナリファイルは注記文字列を返す。変更がなければ空文字列。
/// Shift_JISの行はデコードして返す。長すぎる diff は
/// [`DIFF_MAX_BYTES`] で早期打ち切りし、末尾に注記（取得できた場合は
/// 全体の追加／削除行数付き）を付ける。
pub fn diff_text(path: &Path) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    let (only_untracked, diff_specs) = diff_specs_for(&repo);
    if only_untracked || !head_exists(&repo.root) {
        // HEAD がない場合も、作業ツリーの内容を全行追加として見せる。
        // ただしステージ済みで作業ツリーから消えたファイルは index 側の diff を使う。
        match generated_added_diff_for_file(&repo.root, &repo.rel_path_bytes) {
            Ok(diff) => return Ok(diff),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !only_untracked => {}
            Err(e) => return Err(format!("ファイルを読み取れませんでした: {e}")),
        }
    }
    let mut args: Vec<OsString> = vec![
        "diff".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
        "--find-renames".into(),
    ];
    if head_exists(&repo.root) {
        args.push("HEAD".into());
    } else {
        args.push("--cached".into());
    }
    args.push("--".into());
    args.extend(diff_specs.iter().cloned());
    run_diff_args(&repo.root, &args, &diff_specs, DiffStatsKind::Head)
}

/// diff対象の判定: (未追跡のみか, pathspec一覧)。
/// 対象限定statusで未追跡判定し、リネーム旧パスは未追跡を列挙しない
/// 全体statusで探す（巨大な未追跡ツリーでも重くならない）。
/// リネーム探索が上限で打ち切られた場合は旧パスなしで進める
/// （表示が全行追加になるだけで、内容は失われない）。
fn diff_specs_for(repo: &Repo) -> (bool, Vec<OsString>) {
    let mut diff_specs: Vec<OsString> = vec![literal_pathspec_bytes(&repo.rel_path_bytes)];
    let spec = literal_pathspec_bytes(&repo.rel_path_bytes);
    let only_untracked = status_entries_limited(&repo.root, Some(&spec), 16)
        .map(|(_, entries, _)| entries.len() == 1 && entries[0].x == '?' && entries[0].y == '?')
        .unwrap_or(false);
    if !only_untracked && let Some(orig) = rename_orig_for(&repo.root, &repo.rel_path_bytes) {
        diff_specs.push(literal_pathspec_bytes(&orig));
    }
    (only_untracked, diff_specs)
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
///   全行追加の diff を自前で生成する。競合中は combined diff を返す。
///
/// バイナリファイルは注記文字列、変更がなければ空文字列。
/// 長すぎる diff は [`DIFF_MAX_BYTES`] で早期打ち切る。
pub fn diff_text_side(path: &Path, side: DiffSide) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    ensure_file(&repo)?;
    let (only_untracked, diff_specs) = diff_specs_for(&repo);
    if side == DiffSide::Worktree && only_untracked {
        return generated_added_diff_for_file(&repo.root, &repo.rel_path_bytes)
            .map_err(|e| format!("ファイルを読み取れませんでした: {e}"));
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
    diff_text_known_bytes(
        root,
        rel_path.as_bytes(),
        side,
        untracked,
        orig_path.map(|o| o.as_bytes()),
    )
}

/// [`diff_text_known`] のバイト列版。
pub fn diff_text_known_bytes(
    root: &Path,
    rel_path_bytes: &[u8],
    side: DiffSide,
    untracked: bool,
    orig_path_bytes: Option<&[u8]>,
) -> Result<String, String> {
    let rel_bytes = validate_rel_path_bytes(rel_path_bytes)?;
    if side == DiffSide::Worktree && untracked {
        return generated_added_diff_for_file(root, &rel_bytes)
            .map_err(|e| format!("ファイルを読み取れませんでした: {e}"));
    }
    let mut diff_specs = vec![literal_pathspec_bytes(&rel_bytes)];
    if let Some(orig) = orig_path_bytes {
        let orig = validate_rel_path_bytes(orig)?;
        diff_specs.push(literal_pathspec_bytes(&orig));
    }
    run_diff(root, side, &diff_specs)
}

/// 切り詰め時の全体統計を取るための numstat の種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffStatsKind {
    Head,
    Staged,
    Worktree,
}

/// `git diff`（側指定）を実行し、バイナリ注記・切り詰めまで行う。
fn run_diff(root: &Path, side: DiffSide, diff_specs: &[OsString]) -> Result<String, String> {
    let mut args: Vec<OsString> = vec![
        "diff".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
        "--find-renames".into(),
    ];
    let kind = match side {
        DiffSide::Staged => {
            args.push("--cached".into());
            DiffStatsKind::Staged
        }
        DiffSide::Worktree => DiffStatsKind::Worktree,
    };
    args.push("--".into());
    args.extend(diff_specs.iter().cloned());
    run_diff_args(root, &args, diff_specs, kind)
}

/// diffコマンドを実行し、早期打ち切り・デコード・バイナリ判定・
/// 切り詰め注記（全体統計付き）まで行う。
fn run_diff_args(
    root: &Path,
    args: &[OsString],
    diff_specs: &[OsString],
    kind: DiffStatsKind,
) -> Result<String, String> {
    let output = run_git_os(
        root,
        args,
        &RunOptions {
            max_stdout: DIFF_MAX_BYTES + 64 * 1024,
            kill_on_stdout_overflow: true,
            timeout: Duration::from_secs(30),
            ..RunOptions::query()
        },
    )?;
    if !output.status.success() && !output.stdout_truncated {
        return Err(summarize_output(&output));
    }
    if output.stdout.contains(&0) {
        return Ok("バイナリファイルのため差分を表示できません".to_string());
    }
    let text = decode_diff_bytes(&output.stdout);
    // git出力は C ロケール固定なので "Binary files" 判定でよい。
    // あわせて --binary 形式のヘッダーも見る。
    if text.lines().any(|line| {
        (line.starts_with("Binary files ") && line.ends_with(" differ"))
            || line == "GIT binary patch"
    }) {
        return Ok("バイナリファイルのため差分を表示できません".to_string());
    }
    if output.stdout_truncated || text.len() > DIFF_MAX_BYTES {
        let totals = diff_totals(root, diff_specs, kind);
        return Ok(truncate_diff_with_totals(text, totals));
    }
    Ok(text)
}

/// 切り詰め注記用に、対象ファイル全体の (追加行数, 削除行数) を
/// numstat で取る。バイナリ・失敗時は `None`。
fn diff_totals(
    root: &Path,
    diff_specs: &[OsString],
    kind: DiffStatsKind,
) -> Option<(usize, usize)> {
    let mut args: Vec<OsString> = vec![
        "diff".into(),
        "--numstat".into(),
        "-z".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
        "--find-renames".into(),
    ];
    match kind {
        DiffStatsKind::Head => args.push("HEAD".into()),
        DiffStatsKind::Staged => args.push("--cached".into()),
        DiffStatsKind::Worktree => {}
    }
    args.push("--".into());
    args.extend(diff_specs.iter().cloned());
    let output = run_git_os(
        root,
        &args,
        &RunOptions {
            max_stdout: 1024 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )
    .ok()?;
    if !output.status.success() && !output.stdout_truncated {
        return None;
    }
    let map = parse_numstat_z(&output.stdout);
    let mut added = 0usize;
    let mut deleted = 0usize;
    let mut any = false;
    for (a, d) in map.values() {
        added += (*a)?;
        deleted += (*d)?;
        any = true;
    }
    any.then_some((added, deleted))
}

/// unified diff の1行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    /// 旧ファイル側の行番号（1始まり）。追加行・ヘッダーは `None`。
    /// combined diff では第1親側の行番号。
    pub old_no: Option<usize>,
    /// combined diff（競合）の第2親側の行番号。通常diffでは常に `None`。
    pub old2_no: Option<usize>,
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
/// 競合時の combined diff（`@@@ -a,b -c,d +e,f @@@`、行頭2文字）も
/// 解釈する。ハンク外の行はヘッダーとしてそのまま保持する
/// （バイナリ注記等の diff でないテキストもヘッダー行として返る）。
pub fn parse_unified_diff(text: &str) -> Vec<DiffLine> {
    parse_unified_diff_limited(text, usize::MAX).0
}

/// [`parse_unified_diff`] の上限付き版。先頭 `limit` 行だけを保持し、
/// 総行数と追加／削除行数は全体分を1回の走査で数える
/// （大きな diff で全行分の文字列確保をしないため）。
/// 切り詰め注記に全体の追加／削除行数が含まれている場合は、
/// 切り詰め後の部分カウントではなく全体の値を返す。
/// 戻り値は (保持した行, 総行数, 追加行数, 削除行数)。
pub fn parse_unified_diff_limited(
    text: &str,
    limit: usize,
) -> (Vec<DiffLine>, usize, usize, usize) {
    let mut lines = Vec::new();
    let mut total = 0usize;
    let mut added = 0usize;
    let mut deleted = 0usize;
    let mut totals_override: Option<(usize, usize)> = None;
    // 上限を超えた行は数えるだけで保持しない（文字列確保もしない）
    macro_rules! push_line {
        ($kind:expr, $old_no:expr, $old2_no:expr, $new_no:expr, $text:expr) => {{
            total += 1;
            if lines.len() < limit {
                lines.push(DiffLine {
                    kind: $kind,
                    old_no: $old_no,
                    old2_no: $old2_no,
                    new_no: $new_no,
                    text: $text.to_string(),
                });
            }
        }};
    }
    let mut old_no = 0usize;
    let mut old2_no = 0usize;
    let mut new_no = 0usize;
    // ハンクで残っている各親／新の行数（すべて0になったらハンク終了）
    let mut old_left: Vec<usize> = Vec::new();
    let mut new_left = 0usize;
    let mut in_hunk = false;
    for raw in text.lines() {
        if let Some(totals) = parse_truncation_totals(raw) {
            totals_override = Some(totals);
            push_line!(DiffLineKind::Note, None, None, None, raw);
            continue;
        }
        if let Some((old_start, old_count, new_start, new_count)) = parse_hunk_header(raw) {
            old_no = old_start;
            new_no = new_start;
            old_left = vec![old_count];
            new_left = new_count;
            in_hunk = true;
            push_line!(DiffLineKind::Hunk, None, None, None, raw);
            continue;
        }
        if let Some((old_ranges, new_start, new_count)) = parse_combined_hunk_header(raw) {
            old_no = old_ranges.first().map(|r| r.0).unwrap_or(0);
            old2_no = old_ranges.get(1).map(|r| r.0).unwrap_or(0);
            new_no = new_start;
            old_left = old_ranges.iter().map(|r| r.1).collect();
            new_left = new_count;
            in_hunk = true;
            push_line!(DiffLineKind::Hunk, None, None, None, raw);
            continue;
        }
        if raw.starts_with('\\') {
            // ハンク行数を消費し終えた直後にも現れるので先に判定する
            push_line!(DiffLineKind::Note, None, None, None, raw);
            continue;
        }
        if in_hunk {
            let parents = old_left.len();
            if parents >= 2 {
                // combined diff: 行頭 parents 文字が各親に対する印。
                let prefix: Vec<char> = raw.chars().take(parents).collect();
                let rest: &str = raw.get(parents..).unwrap_or("");
                let has_plus = prefix.contains(&'+');
                let has_minus = prefix.contains(&'-');
                let old1 = (prefix.first() == Some(&' ')).then_some(old_no);
                let old2 = (prefix.get(1) == Some(&' ')).then_some(old2_no);
                if has_plus {
                    added += 1;
                    push_line!(DiffLineKind::Added, old1, old2, Some(new_no), rest);
                    new_no += 1;
                    new_left = new_left.saturating_sub(1);
                } else if has_minus {
                    deleted += 1;
                    push_line!(DiffLineKind::Deleted, old1, old2, None, rest);
                } else {
                    push_line!(
                        DiffLineKind::Context,
                        Some(old_no),
                        Some(old2_no),
                        Some(new_no),
                        rest
                    );
                    new_no += 1;
                    new_left = new_left.saturating_sub(1);
                }
                // '+' の親は旧行を消費せず、' ' / '-' の親は消費する。
                for (i, mark) in prefix.iter().enumerate() {
                    if *mark != '+' {
                        if i == 0 {
                            old_no += 1;
                        } else if i == 1 {
                            old2_no += 1;
                        }
                        if let Some(left) = old_left.get_mut(i) {
                            *left = left.saturating_sub(1);
                        }
                    }
                }
            } else if let Some(rest) = raw.strip_prefix('+') {
                added += 1;
                push_line!(DiffLineKind::Added, None, None, Some(new_no), rest);
                new_no += 1;
                new_left = new_left.saturating_sub(1);
            } else if let Some(rest) = raw.strip_prefix('-') {
                deleted += 1;
                push_line!(DiffLineKind::Deleted, Some(old_no), None, None, rest);
                old_no += 1;
                if let Some(left) = old_left.first_mut() {
                    *left = left.saturating_sub(1);
                }
            } else {
                // 文脈行（先頭空白）。空行は空白が省略された文脈行として扱う。
                let rest = raw.strip_prefix(' ').unwrap_or(raw);
                push_line!(
                    DiffLineKind::Context,
                    Some(old_no),
                    None,
                    Some(new_no),
                    rest
                );
                old_no += 1;
                new_no += 1;
                if let Some(left) = old_left.first_mut() {
                    *left = left.saturating_sub(1);
                }
                new_left = new_left.saturating_sub(1);
            }
            if old_left.iter().all(|l| *l == 0) && new_left == 0 {
                in_hunk = false;
            }
            continue;
        }
        push_line!(DiffLineKind::Header, None, None, None, raw);
    }
    if let Some((total_added, total_deleted)) = totals_override {
        added = total_added;
        deleted = total_deleted;
    }
    (lines, total, added, deleted)
}

/// 切り詰め注記 `…（差分が長すぎるため N バイトで切り詰めました。全 M 行中、追加 X 行・削除 Y 行）`
/// から全体の (追加, 削除) を取り出す。
fn parse_truncation_totals(line: &str) -> Option<(usize, usize)> {
    if !line.starts_with("…（差分が長すぎるため") {
        return None;
    }
    let number_after = |label: &str| -> Option<usize> {
        let start = line.find(label)? + label.len();
        let digits: String = line[start..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse().ok()
    };
    Some((number_after("追加 ")?, number_after("削除 ")?))
}

/// combined diff のハンクヘッダーの分解結果（各親の(開始,行数), 新開始, 新行数）。
type CombinedHunkHeader = (Vec<(usize, usize)>, usize, usize);

/// combined diff のハンクヘッダー
/// `@@@ -a,b -c,d +e,f @@@` を [`CombinedHunkHeader`] に分解する。
fn parse_combined_hunk_header(line: &str) -> Option<CombinedHunkHeader> {
    let rest = line.strip_prefix("@@@")?;
    // 親の数だけ '@' が続く（2親なら @@@、3親なら @@@@）。
    let extra_at = rest.chars().take_while(|c| *c == '@').count();
    let parents = 2 + extra_at;
    let rest = rest[extra_at..].strip_prefix(' ')?;
    let mut parts = rest.split_whitespace();
    let mut old_ranges = Vec::new();
    for _ in 0..parents {
        let part = parts.next()?.strip_prefix('-')?;
        old_ranges.push(parse_range(part)?);
    }
    let new = parts.next()?.strip_prefix('+')?;
    let (new_start, new_count) = parse_range(new)?;
    Some((old_ranges, new_start, new_count))
}

/// `git diff --numstat -z`（ステージ済みは `--cached`）を
/// パス（バイト列）→ (追加, 削除) に分解する。バイナリは (None, None)。
/// 出力上限で打ち切る。失敗時は空（統計なしで一覧だけ表示する）。
fn numstat(root: &Path, cached: bool) -> HashMap<Vec<u8>, (Option<usize>, Option<usize>)> {
    let mut args: Vec<OsString> = vec![
        "diff".into(),
        "--numstat".into(),
        "-z".into(),
        "--no-ext-diff".into(),
        "--no-textconv".into(),
        "--find-renames".into(),
    ];
    if cached {
        args.push("--cached".into());
    }
    let Ok(output) = run_git_os(
        root,
        &args,
        &RunOptions {
            max_stdout: 8 * 1024 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    ) else {
        return HashMap::new();
    };
    if !output.status.success() && !output.stdout_truncated {
        return HashMap::new();
    }
    parse_numstat_z(&output.stdout)
}

/// numstat `-z` 出力の解析。通常は `追加\t削除\tパス\0`、
/// リネームは `追加\t削除\t\0旧パス\0新パス\0`（新パスをキーにする）、
/// バイナリは `-\t-\tパス\0`。パスはバイト列のまま保持する
/// （不正なUTF-8のファイル名でも統計が一致する）。
fn parse_numstat_z(stdout: &[u8]) -> HashMap<Vec<u8>, (Option<usize>, Option<usize>)> {
    let mut tokens = stdout.split(|b| *b == 0);
    let mut map = HashMap::new();
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let mut parts = token.splitn(3, |b| *b == b'\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let parse = |bytes: &[u8]| std::str::from_utf8(bytes).ok().and_then(|t| t.parse().ok());
        let stats = (parse(added), parse(deleted));
        if path.is_empty() {
            // リネーム: 次の2トークンが旧パス・新パス
            let _old = tokens.next();
            if let Some(new_path) = tokens.next()
                && !new_path.is_empty()
            {
                map.insert(new_path.to_vec(), stats);
            }
        } else {
            map.insert(path.to_vec(), stats);
        }
    }
    map
}

fn stats_for(
    map: &HashMap<Vec<u8>, (Option<usize>, Option<usize>)>,
    path_bytes: &[u8],
) -> (Option<usize>, Option<usize>) {
    map.get(path_bytes).copied().unwrap_or((None, None))
}

/// 未追跡ファイルの行数（全行追加として表示する用）。
/// バイナリ（NUL含む）・大きすぎるファイル・読み取り失敗は `None`。
/// 全体をメモリに載せずストリームで数える。シンボリックリンクは
/// リンク先を辿らず、git の blob と同じく1行として数える。
fn count_file_lines(path: &Path) -> Option<usize> {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return Some(1);
    }
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut buffer = [0u8; 64 * 1024];
    let mut newlines = 0usize;
    let mut last_byte = None;
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_BYTES {
            return None;
        }
        let chunk = &buffer[..read];
        if chunk.contains(&0) {
            return None;
        }
        newlines += chunk.iter().filter(|&&b| b == b'\n').count();
        last_byte = chunk.last().copied();
    }
    match last_byte {
        None => Some(0),
        Some(b'\n') => Some(newlines),
        Some(_) => Some(newlines + 1),
    }
}

/// ファイルを上限バイトまで読む。戻り値は (内容, 上限で切り詰めたか)。
fn read_file_capped(path: &Path, max_bytes: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok((bytes, false));
        }
        if bytes.len() + read > max_bytes {
            let keep = max_bytes.saturating_sub(bytes.len());
            bytes.extend_from_slice(&buffer[..keep]);
            return Ok((bytes, true));
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
}

// ---------------------------------------------------------------------------
// 内部ヘルパー
// ---------------------------------------------------------------------------

struct Repo {
    root: PathBuf,
    /// 表示用相対パス（不正UTF-8では置換文字入り）。
    rel_path: String,
    /// 正確な相対パスバイト列（`/` 区切り）。
    rel_path_bytes: Vec<u8>,
    abs_path: PathBuf,
}

impl Repo {
    fn new(root: PathBuf, abs_path: PathBuf) -> Option<Self> {
        let rel_path_bytes = relative_path_bytes(&root, &abs_path)?;
        let rel_path = String::from_utf8_lossy(&rel_path_bytes).into_owned();
        Some(Self {
            root,
            rel_path,
            rel_path_bytes,
            abs_path,
        })
    }
}

/// ファイルの属するリポジトリを特定する。リポジトリ外・git不在なら `None`。
///
/// まず祖先ディレクトリの `.git`（ディレクトリ／worktreeのファイル）を
/// 自前で探す（プロセス起動なしで速い）。見つからなければ
/// `git rev-parse --show-toplevel` にフォールバックする
/// （core.worktree 等の特殊構成用。環境変数の GIT_DIR は除去してある）。
/// ファイル自体がシンボリックリンクの場合はリンク先ではなく
/// リンクのパスで判定する（リンク先がリポジトリ外でも、リンク自体が
/// 追跡対象として扱われる）。
fn locate(path: &Path) -> Option<Repo> {
    let abs_path = absolutize(path)?;
    if let Some(root) = find_git_root(&abs_path)
        && let Some(repo) = Repo::new(root, abs_path.clone())
    {
        return Some(repo);
    }
    // ディレクトリへのシンボリックリンク等、実体側で探し直す。
    if abs_path.is_dir()
        && let Ok(canon) = std::fs::canonicalize(&abs_path)
    {
        let canon = strip_verbatim_prefix(canon);
        if canon != abs_path
            && let Some(root) = find_git_root(&canon)
            && let Some(repo) = Repo::new(root, canon)
        {
            return Some(repo);
        }
    }
    let dir = existing_dir(&abs_path)?;
    let output = run_git_os(
        &dir,
        &["rev-parse".into(), "--show-toplevel".into()],
        &RunOptions {
            timeout: Duration::from_secs(10),
            max_stdout: 64 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let root_text = String::from_utf8_lossy(&output.stdout);
    let root_line = root_text.lines().next()?.trim();
    if root_line.is_empty() {
        return None;
    }
    let root = strip_verbatim_prefix(PathBuf::from(root_line));
    Repo::new(root, abs_path)
}

/// ファイル／フォルダが属するリポジトリのルート（プロセス起動なし）。
/// エクスプローラーの起点決定用。
pub fn repo_root_for(path: &Path) -> Option<PathBuf> {
    let abs_path = absolutize(path)?;
    if let Some(root) = find_git_root(&abs_path) {
        return Some(root);
    }
    if abs_path.is_dir()
        && let Ok(canon) = std::fs::canonicalize(&abs_path)
    {
        return find_git_root(&strip_verbatim_prefix(canon));
    }
    None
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
/// 不正なUTF-8のファイル名もバイト列のまま判定する。
pub fn ignored_paths(paths: &[PathBuf]) -> HashSet<PathBuf> {
    // リポジトリルート → (gitへ渡す相対パスバイト列, 元のパス) の一覧。
    // 同じ親フォルダの探索結果はキャッシュする（表示件数が多い場合用）。
    let mut by_root: HashMap<PathBuf, Vec<(Vec<u8>, PathBuf)>> = HashMap::new();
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
        let Some(rel) = relative_path_bytes(&root, &abs_path) else {
            continue;
        };
        if rel == b"." {
            // リポジトリルート自身は無視対象にしない。
            continue;
        }
        // フォルダは末尾に `/` を付け、`target/` のような
        // フォルダ限定パターンに確実に一致させる。
        let mut spec = rel;
        if abs_path.is_dir() {
            spec.push(b'/');
        }
        by_root.entry(root).or_default().push((spec, path.clone()));
    }

    let mut ignored = HashSet::new();
    for (root, entries) in by_root {
        // 入力が巨大でも1回のプロセスに全部載せない。
        for chunk in entries.chunks(5000) {
            let mut input = Vec::new();
            for (spec, _) in chunk {
                input.extend_from_slice(spec);
                input.push(0);
            }
            let output = run_git_os(
                &root,
                &["check-ignore".into(), "--stdin".into(), "-z".into()],
                &RunOptions {
                    stdin: Some(input),
                    max_stdout: 16 * 1024 * 1024,
                    ..RunOptions::query()
                },
            );
            let Ok(output) = output else {
                continue;
            };
            // 終了コード 0 = 一致あり、1 = 一致なし。128 等はエラーとして無視。
            if !matches!(output.status.code(), Some(0 | 1)) {
                continue;
            }
            let matched: HashSet<&[u8]> = output
                .stdout
                .split(|b| *b == 0)
                .filter(|chunk| !chunk.is_empty())
                .collect();
            for (spec, original) in chunk {
                if matched.contains(spec.as_slice()) {
                    ignored.insert(original.clone());
                }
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
            // worktree / submodule: `gitdir: <path>` 形式か確認する
            // （無関係な .git ファイルで誤判定しない）。
            if let Ok(text) = std::fs::read_to_string(&git_marker)
                && text.trim_start().starts_with("gitdir:")
            {
                return Some(dir);
            }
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

/// 相対パスを絶対パス化する。親ディレクトリ側のシンボリックリンクは
/// 解決するが、末尾成分自体がシンボリックリンクの場合は解決しない
/// （リンク自体が追跡対象であり、リンク先の場所で判定しないため）。
/// ファイル自体が存在しなくてもよい。
fn absolutize(path: &Path) -> Option<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    // 末尾成分が実在する（ファイル／リンク／ディレクトリ）場合は、
    // 親だけを canonicalize して末尾を字句的に継ぎ足す。
    if let (Some(parent), Some(file_name)) = (joined.parent(), joined.file_name())
        && joined.symlink_metadata().is_ok()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return Some(strip_verbatim_prefix(canon_parent).join(file_name));
    }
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

/// `root` から `abs_path` への相対パスを `/` 区切りのバイト列で返す。
/// `abs_path` がルート自身なら `b"."`、ルート配下でなければ `None`。
/// 不正なUTF-8のファイル名でも正確に保持する。
fn relative_path_bytes(root: &Path, abs_path: &Path) -> Option<Vec<u8>> {
    // まず Path の成分単位で剥がす（バイト列を壊さない）。
    if let Ok(rest) = abs_path.strip_prefix(root) {
        if rest.as_os_str().is_empty() {
            return Some(b".".to_vec());
        }
        let mut out = Vec::new();
        for component in rest.components() {
            match component {
                Component::Normal(name) => {
                    if !out.is_empty() {
                        out.push(b'/');
                    }
                    out.extend_from_slice(os_str_bytes(name));
                }
                Component::CurDir => {}
                _ => return None,
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    // Windows の大文字小文字差など、成分単位で剥がせない場合のフォールバック。
    relative_slash_path(root, abs_path).map(|text| text.into_bytes())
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
    if let Some(rest) = strip_path_prefix(&abs_text, &prefix)
        && !rest.is_empty()
    {
        return Some(rest.to_string());
    }
    None
}

/// OsStr のバイト列（Unixは生バイト、WindowsはUTF-8化）。
#[cfg(unix)]
fn os_str_bytes(text: &OsStr) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    text.as_bytes()
}

#[cfg(not(unix))]
fn os_str_bytes(text: &OsStr) -> &[u8] {
    // Windowsでは git がUTF-8でパスを扱うため、lossy変換で揃える。
    // 呼び出し側は一時値ではなく静的寿命を要求しない使い方をすること。
    // ここではリークを避けるため、変換結果を保持できない場合は空を返す
    // のではなく、to_string_lossy の借用が可能な場合だけ返す。
    match text.to_str() {
        Some(valid) => valid.as_bytes(),
        None => b"",
    }
}

/// バイト列から OsString を作る（Unixは生バイト、WindowsはUTF-8として解釈）。
#[cfg(unix)]
fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

/// バイト列を OsStr として借用する（Unixのみ生バイト。Windowsは
/// 呼び出し側で OsString 化してから使うため、ここでは使わない）。
#[cfg(unix)]
fn os_str_from_bytes(bytes: &[u8]) -> &OsStr {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(bytes)
}

#[cfg(not(unix))]
fn os_str_from_bytes(bytes: &[u8]) -> &OsStr {
    // Windowsでは相対パスバイト列はUTF-8なので、そのまま借用できる。
    // 万一不正でも、ここでは空として扱い呼び出し側の検証で弾かれる。
    match std::str::from_utf8(bytes) {
        Ok(text) => OsStr::new(text),
        Err(_) => OsStr::new(""),
    }
}

/// ルートに相対パスバイト列を継ぎ足す。
fn join_rel_bytes(root: &Path, rel_bytes: &[u8]) -> PathBuf {
    let mut result = root.to_path_buf();
    for component in rel_bytes.split(|b| *b == b'/') {
        if !component.is_empty() && component != b"." {
            result.push(os_string_from_bytes(component));
        }
    }
    result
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

/// glob として解釈されないよう literal pathspec にする（バイト列版）。
fn literal_pathspec_bytes(rel_path_bytes: &[u8]) -> OsString {
    let mut spec = OsString::from(":(literal)");
    spec.push(os_string_from_bytes(rel_path_bytes));
    spec
}

/// `git status --porcelain=v1 -z` の1エントリ。
struct RawStatusEntry {
    /// インデックス側の状態文字。
    x: char,
    /// 作業ツリー側の状態文字。
    y: char,
    /// リポジトリルート相対パス（表示用、リネーム／コピーでは新しいパス）。
    path: String,
    /// 相対パスの正確なバイト列。
    path_bytes: Vec<u8>,
    /// リネーム／コピーの旧パス（表示用）。
    orig_path: Option<String>,
    /// 旧パスの正確なバイト列。
    orig_path_bytes: Option<Vec<u8>>,
}

/// `git status --porcelain=v1 -z --branch --untracked-files=all` を
/// 上限付きで実行して解析する。`spec` を渡すとそのパスに限定する。
/// 戻り値は (ブランチ行, エントリ一覧, 上限で打ち切られたか)。
/// 巨大な未追跡ツリーでも出力キャプチャとエントリ件数で打ち切る。
fn status_entries_limited(
    root: &Path,
    spec: Option<&OsStr>,
    max_entries: usize,
) -> Result<(Option<String>, Vec<RawStatusEntry>, bool), String> {
    status_entries_mode(root, spec, max_entries, true)
}

/// [`status_entries_limited`] の未追跡列挙モード指定版。
/// リネーム探索のように追跡ファイルの状態だけ必要な場合は
/// `untracked_all=false` にして巨大な未追跡ツリーを列挙しない。
fn status_entries_mode(
    root: &Path,
    spec: Option<&OsStr>,
    max_entries: usize,
    untracked_all: bool,
) -> Result<(Option<String>, Vec<RawStatusEntry>, bool), String> {
    let mut args: Vec<OsString> = vec![
        "status".into(),
        "--porcelain=v1".into(),
        "-z".into(),
        "--branch".into(),
        if untracked_all {
            "--untracked-files=all".into()
        } else {
            "--untracked-files=no".into()
        },
    ];
    if let Some(spec) = spec {
        args.push("--".into());
        args.push(spec.to_os_string());
    }
    let output = run_git_os(
        root,
        &args,
        &RunOptions {
            // 1エントリ平均数十バイトとして、件数上限に見合う出力上限。
            max_stdout: (max_entries.saturating_mul(1024)).clamp(1024 * 1024, 16 * 1024 * 1024),
            kill_on_stdout_overflow: true,
            timeout: Duration::from_secs(30),
            ..RunOptions::query()
        },
    )?;
    if !output.status.success() && !output.stdout_truncated {
        return Err(summarize_output(&output));
    }
    let (branch_line, mut entries, parse_truncated) = parse_status_z(&output.stdout, max_entries);
    let truncated = output.stdout_truncated || parse_truncated;
    if truncated {
        entries.truncate(max_entries);
    }
    Ok((branch_line, entries, truncated))
}

/// リネームの新旧両パスを返す（リネームでなければそのパスだけ）。
/// pathspec で限定した status ではリネームが追加に見えるため全体を見る。
fn rename_counterparts_bytes(root: &Path, rel_bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut paths = vec![rel_bytes.to_vec()];
    if let Ok((_, entries, truncated)) = status_entries_mode(root, None, MAX_STATUS_ENTRIES, false)
        && !truncated
    {
        for entry in entries {
            if entry.x != 'R' {
                continue;
            }
            let Some(orig) = entry.orig_path_bytes else {
                continue;
            };
            if entry.path_bytes == rel_bytes && !paths.contains(&orig) {
                paths.push(orig);
            } else if orig == rel_bytes && !paths.contains(&entry.path_bytes) {
                paths.push(entry.path_bytes);
            }
        }
    }
    paths
}

/// porcelain v1 `-z` 出力を (ブランチ行, エントリ一覧, 打ち切り有無) に分解する。
///
/// `-z` ではパスはクォートされず NUL 区切りになり、リネーム／コピーは
/// `XY <新しいパス>\0<旧パス>\0` の順（`->` なし）で現れる。
/// パスはバイト列のまま保持する。ブランチ行は C ロケール固定の
/// git 出力なので表示言語に依存しない。
fn parse_status_z(
    stdout: &[u8],
    max_entries: usize,
) -> (Option<String>, Vec<RawStatusEntry>, bool) {
    let mut tokens = stdout.split(|b| *b == 0);
    let mut branch_line = None;
    let mut entries = Vec::new();
    let mut truncated = false;
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        if let Some(rest) = token.strip_prefix(b"## ") {
            branch_line = Some(String::from_utf8_lossy(rest).into_owned());
            continue;
        }
        if token.len() < 4 || token[2] != b' ' {
            continue;
        }
        if entries.len() >= max_entries {
            truncated = true;
            break;
        }
        let x = token[0] as char;
        let y = token[1] as char;
        let path_bytes = token[3..].to_vec();
        let orig_path_bytes = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            tokens.next().map(|s| s.to_vec())
        } else {
            None
        };
        entries.push(RawStatusEntry {
            x,
            y,
            path: String::from_utf8_lossy(&path_bytes).into_owned(),
            path_bytes,
            orig_path: orig_path_bytes
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).into_owned()),
            orig_path_bytes,
        });
    }
    (branch_line, entries, truncated)
}

/// ブランチ行（例: `main...origin/main [ahead 1, behind 2]`）から
/// (ahead, behind) を取り出す。記載がなければ0。
fn parse_ahead_behind(branch_line: &str) -> (usize, usize) {
    // ブランチ名・上流名には空白や '[' が含まれないため、[...] の中だけを見る。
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

/// リポジトリを特定し、`rel_path_bytes` がリポジトリ内を指すことを検証する。
fn locate_for_rel_bytes(path: &Path, rel_path_bytes: &[u8]) -> Result<(Repo, Vec<u8>), String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    let rel_bytes = validate_rel_path_bytes(rel_path_bytes)?;
    Ok((repo, rel_bytes))
}

/// ルート相対パス（`/` 区切り）を検証する。
/// 絶対パス、`..` や `.` の成分、空の成分（`//`・先頭／末尾の `/`）、
/// `.git` 配下は `Err`。
fn validate_rel_path(rel_path: &str) -> Result<String, String> {
    validate_rel_path_bytes(rel_path.as_bytes()).map(|_| rel_path.to_string())
}

/// [`validate_rel_path`] のバイト列版。
fn validate_rel_path_bytes(rel_path_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let invalid = rel_path_bytes.is_empty()
        || rel_path_bytes.contains(&0)
        || rel_path_bytes
            .split(|b| *b == b'/')
            .any(|component| component.is_empty() || component == b"." || component == b"..")
        || rel_path_bytes == b".git"
        || rel_path_bytes.starts_with(b".git/");
    #[cfg(windows)]
    let invalid =
        invalid || rel_path_bytes.contains(&b'\\') || rel_path_bytes.get(1) == Some(&b':');
    if invalid {
        Err(format!(
            "不正な相対パスです: {}",
            String::from_utf8_lossy(rel_path_bytes)
        ))
    } else {
        Ok(rel_path_bytes.to_vec())
    }
}

/// そのパスが HEAD のツリーに存在するか。
fn path_in_head_bytes(root: &Path, rel_bytes: &[u8]) -> bool {
    if !head_exists(root) {
        return false;
    }
    let spec = literal_pathspec_bytes(rel_bytes);
    run_git_os(
        root,
        &[
            "ls-tree".into(),
            "-z".into(),
            "--name-only".into(),
            "HEAD".into(),
            "--".into(),
            spec,
        ],
        &RunOptions::query(),
    )
    .map(|output| {
        output.status.success() && output.stdout.split(|b| *b == 0).any(|p| p == rel_bytes)
    })
    .unwrap_or(false)
}

/// そのパスがインデックスに存在するか（ステージ済み削除では存在しない）。
fn path_in_index_bytes(root: &Path, rel_bytes: &[u8]) -> bool {
    let spec = literal_pathspec_bytes(rel_bytes);
    run_git_os(
        root,
        &["ls-files".into(), "-z".into(), "--".into(), spec],
        &RunOptions::query(),
    )
    .map(|output| {
        output.status.success() && output.stdout.split(|b| *b == 0).any(|p| p == rel_bytes)
    })
    .unwrap_or(false)
}

/// ステージ済み変更があるか。
fn has_staged_changes(root: &Path) -> Result<bool, String> {
    let output = run_git_query(root, &["diff", "--cached", "--quiet"])?;
    match output.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(summarize_output(&output)),
    }
}

/// 未解決の競合（unmergedエントリ）があるか。
/// `rel_bytes` を渡すとそのパスだけを見る。
fn has_unmerged(root: &Path, rel_bytes: Option<&[u8]>) -> Result<bool, String> {
    let mut args: Vec<OsString> = vec!["ls-files".into(), "-u".into(), "-z".into()];
    if let Some(rel_bytes) = rel_bytes {
        args.push("--".into());
        args.push(literal_pathspec_bytes(rel_bytes));
    }
    let output = run_git_os(
        root,
        &args,
        &RunOptions {
            max_stdout: 64 * 1024,
            kill_on_stdout_overflow: true,
            ..RunOptions::query()
        },
    )?;
    if !output.status.success() && !output.stdout_truncated {
        return Err(summarize_output(&output));
    }
    Ok(output.stdout.iter().any(|b| *b != 0))
}

/// HEAD の状態。
enum HeadState {
    /// ブランチ上（初回コミット済み）。
    Branch(String),
    /// 初回コミット前のブランチ。
    Unborn(String),
    /// detached HEAD（短縮ハッシュ）。
    Detached(String),
    /// 判定不能（.gitが読めない等）。
    Unknown,
}

/// `.git/HEAD` から HEAD の状態を判定する（プロセス起動なし）。
fn head_state(root: &Path) -> HeadState {
    let Some(dir) = git_dir(root) else {
        return HeadState::Unknown;
    };
    let Ok(head) = std::fs::read_to_string(dir.join("HEAD")) else {
        return HeadState::Unknown;
    };
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        let name = reference
            .strip_prefix("refs/heads/")
            .unwrap_or(reference)
            .to_string();
        if head_hash(root).is_some() {
            HeadState::Branch(name)
        } else {
            HeadState::Unborn(name)
        }
    } else if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) {
        HeadState::Detached(head[..7].to_string())
    } else {
        HeadState::Unknown
    }
}

/// 進行中の操作（マージ／リベース等）の名前。なければ `None`。
fn operation_in_progress(root: &Path) -> Option<&'static str> {
    let dir = git_dir(root)?;
    let checks: &[(&str, &'static str)] = &[
        ("MERGE_HEAD", "マージ"),
        ("rebase-merge", "リベース"),
        ("rebase-apply", "リベース／am"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
        ("sequencer", "sequencer操作"),
    ];
    for (file, name) in checks {
        if dir.join(file).exists() {
            return Some(name);
        }
    }
    None
}

/// コミットしてよい状態か確認する。
///
/// detached HEAD は常に拒否する（孤児コミット防止）。
/// `allow_merge_completion` が `true` のときだけ、マージ／cherry-pick／
/// revert の完了コミット（ステージ済みのみ）を許可する。
fn ensure_committable(root: &Path, allow_merge_completion: bool) -> Result<(), String> {
    match head_state(root) {
        HeadState::Detached(short) => {
            return Err(format!(
                "detached HEAD（{short}）のためコミットできません（ブランチを作成／切り替えてください）"
            ));
        }
        HeadState::Unknown => {
            // .gitが読めない特殊構成では git 本体に確認する。
            let output = run_git_query(root, &["symbolic-ref", "-q", "HEAD"])?;
            if !output.status.success() && head_exists(root) {
                return Err(
                    "detached HEADのためコミットできません（ブランチを作成／切り替えてください）"
                        .to_string(),
                );
            }
        }
        HeadState::Branch(_) | HeadState::Unborn(_) => {}
    }
    if let Some(op) = operation_in_progress(root) {
        let merge_like = matches!(op, "マージ" | "cherry-pick" | "revert");
        if !(allow_merge_completion && merge_like) {
            return Err(format!(
                "{op}の最中のためコミットできません（操作を完了／中止してからにしてください）"
            ));
        }
    }
    Ok(())
}

/// 作業ツリーのファイルを削除する。対象の親ディレクトリが
/// シンボリックリンク等でリポジトリ外（または別の場所）を指している
/// 場合は `Err`。ファイル自体がシンボリックリンクの場合は
/// リンクだけを消し、リンク先には触れない。
/// ファイルが既にない場合は何もしない。ディレクトリは削除しない。
fn remove_worktree_file(root: &Path, rel_bytes: &[u8]) -> Result<(), String> {
    let rel_path = String::from_utf8_lossy(rel_bytes);
    let target = join_rel_bytes(root, rel_bytes);
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_dir() => {
            return Err(format!("ディレクトリは削除できません: {rel_path}"));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("ファイルを確認できませんでした: {e}")),
    }
    // 親成分にシンボリックリンクが混ざっていたら、実体が想定と違う
    // 場所を消す可能性があるため拒否する。
    let mut current = root.to_path_buf();
    let components: Vec<&[u8]> = rel_bytes.split(|b| *b == b'/').collect();
    for component in &components[..components.len().saturating_sub(1)] {
        current.push(os_string_from_bytes(component));
        if let Ok(metadata) = std::fs::symlink_metadata(&current)
            && metadata.file_type().is_symlink()
        {
            return Err(format!(
                "シンボリックリンク経由のファイルは削除できません: {rel_path}"
            ));
        }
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

/// diff テキストの上限（バイト）。超過分は早期打ち切りする。
pub const DIFF_MAX_BYTES: usize = 200 * 1024;

/// 未追跡ファイル用の「全行追加」unified diff を、ファイルから生成する。
///
/// シンボリックリンクはリンク先パスを内容として表示する
/// （リンク先のファイル内容は読まない）。親成分がシンボリックリンクの
/// 場合はリポジトリ外の内容を表示しないようエラーにする。
/// 大きいファイルは上限で打ち切り、全体の行数を数えて注記に含める
/// （行数集計も上限付き）。
fn generated_added_diff_for_file(root: &Path, rel_bytes: &[u8]) -> std::io::Result<String> {
    let rel_path = String::from_utf8_lossy(rel_bytes).into_owned();
    let target = join_rel_bytes(root, rel_bytes);
    // 親成分のシンボリックリンク経由で外部ファイルを読まない。
    let components: Vec<&[u8]> = rel_bytes.split(|b| *b == b'/').collect();
    let mut current = root.to_path_buf();
    for component in &components[..components.len().saturating_sub(1)] {
        current.push(os_string_from_bytes(component));
        if let Ok(metadata) = std::fs::symlink_metadata(&current)
            && metadata.file_type().is_symlink()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "シンボリックリンク経由のファイルは表示できません",
            ));
        }
    }
    let metadata = std::fs::symlink_metadata(&target)?;
    if metadata.file_type().is_symlink() {
        let link_target = std::fs::read_link(&target)?;
        let content = link_target.to_string_lossy().into_owned();
        return Ok(generated_added_diff(&rel_path, content.as_bytes(), None));
    }
    if metadata.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "ディレクトリの差分は表示できません",
        ));
    }
    let (bytes, truncated) = read_file_capped(&target, DIFF_MAX_BYTES)?;
    if !truncated {
        return Ok(generated_added_diff(&rel_path, &bytes, None));
    }
    // 全体の行数をストリームで数える（巨大ファイルは上限で諦める）。
    let total_lines = count_lines_streaming(&target, 256 * 1024 * 1024);
    Ok(generated_added_diff(
        &rel_path,
        &bytes,
        total_lines.map(|lines| (lines, 0)),
    ))
}

/// ファイルの行数をストリームで数える（`max_bytes` 超過・バイナリは `None`）。
fn count_lines_streaming(path: &Path, max_bytes: u64) -> Option<usize> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut buffer = [0u8; 64 * 1024];
    let mut newlines = 0usize;
    let mut last_byte = None;
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > max_bytes {
            return None;
        }
        let chunk = &buffer[..read];
        if chunk.contains(&0) {
            return None;
        }
        newlines += chunk.iter().filter(|&&b| b == b'\n').count();
        last_byte = chunk.last().copied();
    }
    match last_byte {
        None => Some(0),
        Some(b'\n') => Some(newlines),
        Some(_) => Some(newlines + 1),
    }
}

/// 未追跡ファイル用の「全行追加」unified diff を自前で生成する。
/// `totals` があれば切り詰め注記に全体の (追加, 削除) を含める。
fn generated_added_diff(rel_path: &str, bytes: &[u8], totals: Option<(usize, usize)>) -> String {
    if bytes.contains(&0) {
        return "バイナリファイルのため差分を表示できません".to_string();
    }
    let text = decode_text_bytes(bytes);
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
    if !ends_with_newline && !lines.is_empty() && totals.is_none() {
        out.push_str("\\ No newline at end of file\n");
    }
    if out.len() > DIFF_MAX_BYTES || totals.is_some() {
        truncate_diff_with_totals(out, totals)
    } else {
        out
    }
}

/// 長すぎる diff を上限で切り詰め、注記を付ける。
/// `totals`（全体の追加／削除行数）があれば注記に含め、
/// [`parse_unified_diff_limited`] が全体統計として拾えるようにする。
fn truncate_diff_with_totals(text: String, totals: Option<(usize, usize)>) -> String {
    if text.len() <= DIFF_MAX_BYTES && totals.is_none() {
        return text;
    }
    let mut end = DIFF_MAX_BYTES.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let note = match totals {
        Some((added, deleted)) => format!(
            "\n…（差分が長すぎるため {DIFF_MAX_BYTES} バイトで切り詰めました。追加 {added} 行・削除 {deleted} 行）\n"
        ),
        None => format!("\n…（差分が長すぎるため {DIFF_MAX_BYTES} バイトで切り詰めました）\n"),
    };
    format!("{}{note}", &text[..end])
}

/// バイト列をテキスト化する。UTF-8として読めればそのまま、
/// 読めなければ Shift_JIS としてデコードする（置換文字を含む場合あり）。
fn decode_text_bytes(bytes: &[u8]) -> String {
    // UTF-8 BOM は取り除く。
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => sjis::decode_shift_jis(bytes).0,
    }
}

/// diff バイト列を行ごとにテキスト化する（行単位でUTF-8／Shift_JIS判定）。
/// ヘッダー（ASCII）とShift_JISの本文が混ざっても壊れにくい。
fn decode_diff_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for (index, line) in bytes.split(|b| *b == b'\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&decode_text_bytes(line));
    }
    out
}

/// ブランチ名。detached HEAD では短縮ハッシュ、取得不能なら空文字列。
/// `.git/HEAD` を直接読む（プロセス起動なし。初回コミット前でも読める）。
fn branch_name(root: &Path) -> String {
    match head_state(root) {
        HeadState::Branch(name) | HeadState::Unborn(name) => name,
        HeadState::Detached(short) => short,
        HeadState::Unknown => {
            // 特殊構成（.git が読めない等）だけ git に聞く
            if let Ok(name) = run_git_ok(root, &["symbolic-ref", "--short", "-q", "HEAD"])
                && !name.is_empty()
            {
                return name;
            }
            run_git_ok(root, &["rev-parse", "--short", "HEAD"]).unwrap_or_default()
        }
    }
}

fn head_exists(root: &Path) -> bool {
    match head_state(root) {
        HeadState::Branch(_) | HeadState::Detached(_) => true,
        HeadState::Unborn(_) => false,
        HeadState::Unknown => run_git_query(root, &["rev-parse", "--verify", "-q", "HEAD"])
            .map(|o| o.status.success())
            .unwrap_or(false),
    }
}

fn validate_revision(hash: &str) -> Result<(), String> {
    let invalid = hash.is_empty()
        || hash.starts_with('-')
        || hash.contains("..")
        || hash.contains("@{")
        || hash.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, ':' | '?' | '*' | '[' | '\\')
        });
    if invalid {
        Err(format!("不正なコミット指定です: {hash}"))
    } else {
        Ok(())
    }
}

/// push / pull の共通処理。detached HEAD は拒否し、pull は `--no-edit`。
fn run_remote(path: &Path, command: &str, done_message: &str) -> Result<String, String> {
    let repo = locate(path).ok_or_else(|| "Gitリポジトリ内ではありません".to_string())?;
    if let HeadState::Detached(short) = head_state(&repo.root) {
        return Err(format!(
            "detached HEAD（{short}）のため git {command} できません"
        ));
    }
    if command == "pull"
        && let Some(op) = operation_in_progress(&repo.root)
    {
        return Err(format!("{op}の最中のため git pull できません"));
    }
    let args: &[&str] = if command == "pull" {
        &["pull", "--no-edit"]
    } else {
        &["push"]
    };
    let output = run_git_os(
        &repo.root,
        &args.iter().map(OsString::from).collect::<Vec<_>>(),
        &RunOptions::remote(),
    )?;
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

/// git が使えるか（実行ファイルが解決できるか）。
pub fn git_available() -> bool {
    resolve_git_executable(None).is_some()
}

/// git のバージョン文字列。未インストール時はその旨の `Err`。
pub fn git_version() -> Result<String, String> {
    // --version はグローバルオプションと併用できない git があるため直接実行する。
    let exe = resolve_git_executable(None)
        .ok_or_else(|| "gitがインストールされていないか、PATHに見つかりません".to_string())?;
    let mut command = Command::new(exe);
    command.arg("--version").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|e| format!("gitコマンドを実行できませんでした: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(format!(
            "git --version が失敗しました（終了コード {}）",
            output
                .status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "不明".to_string())
        ))
    }
}

/// 解決済み git 実行ファイルのキャッシュ。
static GIT_EXE_CACHE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// git 実行ファイルを PATH から絶対パスで解決する。
///
/// - PATH の空要素・相対要素（カレントディレクトリ参照）は無視する。
/// - `exclude_dir`（リポジトリルート等）配下の実行ファイルは使わない
///   （リポジトリ内に置かれた偽 git.exe の実行防止）。
/// - PATH に無ければ標準的なインストール先を探す。
fn resolve_git_executable(exclude_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(cache) = GIT_EXE_CACHE.lock()
        && let Some(cached) = cache.as_ref()
        && cached.is_file()
        && !is_excluded_exe(cached, exclude_dir)
    {
        return Some(cached.clone());
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let resolved = resolve_git_in_path(&path_var, exclude_dir)
        .or_else(|| standard_git_locations().into_iter().find(|p| p.is_file()));
    if let Some(found) = &resolved
        && let Ok(mut cache) = GIT_EXE_CACHE.lock()
    {
        *cache = Some(found.clone());
    }
    resolved
}

/// PATH 文字列から git を探す（テスト可能な純粋寄りの実装）。
fn resolve_git_in_path(path_var: &OsStr, exclude_dir: Option<&Path>) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "git.exe" } else { "git" };
    for entry in std::env::split_paths(path_var) {
        // 空要素・相対パスはカレント参照になるため使わない。
        if entry.as_os_str().is_empty() || !entry.is_absolute() {
            continue;
        }
        let candidate = entry.join(exe_name);
        if is_executable_file(&candidate) && !is_excluded_exe(&candidate, exclude_dir) {
            return Some(candidate);
        }
    }
    None
}

/// 実行ファイルが除外対象（カレント／リポジトリ配下）か。
fn is_excluded_exe(candidate: &Path, exclude_dir: Option<&Path>) -> bool {
    let Some(exclude) = exclude_dir else {
        return false;
    };
    let candidate_dir = candidate.parent().unwrap_or(candidate);
    let canon = |p: &Path| {
        std::fs::canonicalize(p)
            .map(strip_verbatim_prefix)
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let candidate_canon = canon(candidate_dir);
    let exclude_canon = canon(exclude);
    candidate_canon == exclude_canon || candidate_canon.starts_with(&exclude_canon)
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// PATH に無い場合の標準的な git インストール先。
fn standard_git_locations() -> Vec<PathBuf> {
    let mut locations = Vec::new();
    #[cfg(windows)]
    {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Some(base) = std::env::var_os(var) {
                let base = PathBuf::from(base);
                locations.push(base.join("Git").join("cmd").join("git.exe"));
                locations.push(
                    base.join("Programs")
                        .join("Git")
                        .join("cmd")
                        .join("git.exe"),
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        for candidate in [
            "/usr/bin/git",
            "/usr/local/bin/git",
            "/opt/homebrew/bin/git",
        ] {
            locations.push(PathBuf::from(candidate));
        }
    }
    locations
}

/// git 実行のオプション（タイムアウト・出力上限・標準入力・追加環境変数）。
struct RunOptions {
    timeout: Duration,
    max_stdout: usize,
    max_stderr: usize,
    /// stdout が上限を超えたらプロセスを終了する（読み取り専用クエリ用）。
    /// `false` の場合は上限を超えた分を捨てながら最後まで実行する
    /// （コミット等の副作用ある操作を出力量で殺さないため）。
    kill_on_stdout_overflow: bool,
    stdin: Option<Vec<u8>>,
    env: Vec<(OsString, OsString)>,
    /// GitHubトークンがあればHTTPS認証に使う（push/pull用）。
    github_auth: bool,
}

impl RunOptions {
    /// 読み取り専用クエリ（短めのタイムアウト）。
    fn query() -> Self {
        Self {
            timeout: Duration::from_secs(20),
            max_stdout: 16 * 1024 * 1024,
            max_stderr: 1024 * 1024,
            kill_on_stdout_overflow: false,
            stdin: None,
            env: Vec::new(),
            github_auth: false,
        }
    }
    /// 副作用のある操作（コミット・add等。フック実行を考慮して長め）。
    fn mutation() -> Self {
        Self {
            timeout: Duration::from_secs(120),
            max_stdout: 4 * 1024 * 1024,
            max_stderr: 1024 * 1024,
            kill_on_stdout_overflow: false,
            stdin: None,
            env: Vec::new(),
            github_auth: false,
        }
    }
    /// push / pull（ネットワーク待ちを考慮して最長）。
    fn remote() -> Self {
        Self {
            timeout: Duration::from_secs(300),
            max_stdout: 1024 * 1024,
            max_stderr: 1024 * 1024,
            kill_on_stdout_overflow: false,
            stdin: None,
            env: Vec::new(),
            github_auth: true,
        }
    }
}

/// git コマンドの実行結果。
#[derive(Debug)]
struct Output {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// stdout が上限で切り詰められたか（プロセスを打ち切った場合含む）。
    stdout_truncated: bool,
}

/// `dir` が属するリポジトリに対する `safe.directory=<ルート>` 設定値の一覧。
///
/// git は所有者が現在のユーザーと違うリポジトリを
/// "detected dubious ownership" で拒否する。アプリで明示的に開いた
/// リポジトリについては、そのルートだけを対象に許可する
/// （グローバル設定は書き換えない、`*` は使わない）。
///
/// 一致判定はパス表記に敏感（末尾スラッシュ付きでは一致しない）ため、
/// 末尾区切りを除いた形にし、Windows では区切りを `/` に直した形も
/// 併せて渡す（git が表示・推奨する表記は `D:/dev/...` 形式）。
/// シンボリックリンク／ジャンクション経由で開いた場合に備え、
/// canonicalize したルートも候補に入れる。
fn safe_directory_configs(dir: &Path) -> Vec<OsString> {
    // ルート候補: 祖先の .git から特定できたルート。
    // 特定できない場合（core.worktree 等の特殊構成や init 前）は
    // 作業ディレクトリ自体を候補にする（ルートと一致した場合だけ効く）。
    let root = find_git_root(dir).unwrap_or_else(|| dir.to_path_buf());
    // git の一致判定は絶対パス同士で行われるため絶対化する。
    let root = strip_verbatim_prefix(absolutize(&root).unwrap_or(root));
    let mut candidates: Vec<PathBuf> = vec![root.clone()];
    if let Ok(canon) = std::fs::canonicalize(&root) {
        let canon = strip_verbatim_prefix(canon);
        if canon != root {
            candidates.push(canon);
        }
    }

    let mut configs: Vec<OsString> = Vec::new();
    for candidate in &candidates {
        for form in safe_directory_forms(candidate) {
            let mut config = OsString::from("safe.directory=");
            config.push(&form);
            if !configs.contains(&config) {
                configs.push(config);
            }
        }
    }
    configs
}

/// 1つのルートパスに対する表記の候補（末尾区切り除去済み）。
fn safe_directory_forms(root: &Path) -> Vec<OsString> {
    // Path の成分から組み直すことで末尾スラッシュを落とす
    // （ルート自身 "/" や "D:\\" の場合はそのまま）。
    let mut trimmed = PathBuf::new();
    for component in root.components() {
        trimmed.push(component.as_os_str());
    }
    let base = if trimmed.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        trimmed
    };
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut forms = vec![base.as_os_str().to_os_string()];
    #[cfg(windows)]
    {
        // git の一致判定・推奨表記は `/` 区切り。`\` 区切りのままでは
        // 設定値として解釈されず一致しないことがあるため両方渡す。
        let text = base.to_string_lossy();
        if text.contains('\\') {
            forms.push(OsString::from(text.replace('\\', "/")));
        }
    }
    forms
}

/// 共通設定済みの git コマンドを組み立てる。
/// git が解決できない場合は `None`（未インストール）。
fn git_command(dir: &Path, args: &[OsString], extra_config: &[&str]) -> Option<Command> {
    let exe = resolve_git_executable(Some(dir))?;
    let mut command = Command::new(exe);
    command
        // 日本語ファイル名が "\346\227..." のようにクォートされるのを防ぐ。
        // ページャと外部diffも設定に依らず無効化する。
        .args([
            "-c",
            "core.quotepath=false",
            "-c",
            "core.pager=cat",
            "-c",
            "diff.external=",
        ]);
    // 所有者が違うリポジトリ（別ユーザー／別SID所有）でも、
    // アプリで明示的に開いたリポジトリだけは操作できるよう、
    // そのルートに限って safe.directory を渡す。
    // グローバル設定は書き換えず、`*` のような無差別指定もしない。
    for config in safe_directory_configs(dir) {
        command.arg("-c").arg(config);
    }
    command
        .arg("--no-optional-locks")
        .args(extra_config)
        .args(args)
        .current_dir(dir)
        // 認証プロンプト・エディタ・ページャで固まらないようにする。
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        // 出力判定（ブランチ行・Binary files等）が表示言語で壊れないよう固定。
        .env("LC_ALL", "C")
        .env("LANGUAGE", "C");
    // リポジトリ差し替え・作者偽装・任意コマンド実行につながる環境変数は渡さない。
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_AUTHOR_DATE",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "GIT_COMMITTER_DATE",
        "EMAIL",
        "GIT_SSH_COMMAND",
        "GIT_ASKPASS",
        "SSH_ASKPASS",
        "GIT_EXTERNAL_DIFF",
        "SAGAMICODE_GITHUB_TOKEN",
        "GIT_DIFF_OPTS",
    ] {
        command.env_remove(name);
    }
    // GIT_CONFIG_KEY_n / GIT_CONFIG_VALUE_n も除去する。
    for (key, _) in std::env::vars_os() {
        let key_text = key.to_string_lossy();
        if key_text.starts_with("GIT_CONFIG_KEY_") || key_text.starts_with("GIT_CONFIG_VALUE_") {
            command.env_remove(&key);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // GUIから呼んだときにコンソールウィンドウを出さない。
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Some(command)
}

/// git コマンドを実行する（副作用あり前提の既定オプション）。
fn run_git(dir: &Path, args: &[&str]) -> Result<Output, String> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    run_git_os(dir, &args, &RunOptions::mutation())
}

/// 読み取り専用の git コマンドを実行する（短めのタイムアウト）。
fn run_git_query(dir: &Path, args: &[&str]) -> Result<Output, String> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    run_git_os(dir, &args, &RunOptions::query())
}

/// git コマンドをオプション付きで実行する。
///
/// タイムアウト時はプロセスを終了して `Err`。stdout 上限超過時は
/// オプションに応じて打ち切り（`stdout_truncated`）または読み捨てる。
/// git 未インストール時はその旨を明示した `Err`。
fn run_git_os(dir: &Path, args: &[OsString], options: &RunOptions) -> Result<Output, String> {
    let subcommand = args
        .first()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_default();
    // GitHubログイン中は、環境変数経由のcredential helperでHTTPS認証する。
    // 既存helperは空指定で一度クリアしてから自前helperだけを使う
    // （SSH remoteではhelperは呼ばれないので影響しない）。
    let token = if options.github_auth {
        github_token()
    } else {
        None
    };
    let extra_config: &[&str] = if token.is_some() {
        &[
            "-c",
            "credential.helper=",
            "-c",
            "credential.helper=!f() { echo username=x-access-token; echo \"password=$SAGAMICODE_GITHUB_TOKEN\"; }; f",
        ]
    } else {
        &[]
    };
    let mut command = git_command(dir, args, extra_config)
        .ok_or_else(|| "gitがインストールされていないか、PATHに見つかりません".to_string())?;
    if let Some(token) = &token {
        command.env("SAGAMICODE_GITHUB_TOKEN", token);
    }
    for (key, value) in &options.env {
        command.env(key, value);
    }
    command
        .stdin(if options.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "gitがインストールされていないか、PATHに見つかりません".to_string()
        } else {
            format!("gitコマンドを実行できませんでした: {e}")
        }
    })?;

    // 標準入力は別スレッドで流し込む（パイプバッファで詰まらないため）。
    let writer = options.stdin.as_ref().map(|input| {
        let input = input.clone();
        let mut stdin = child.stdin.take();
        std::thread::spawn(move || {
            if let Some(stdin) = stdin.as_mut() {
                use std::io::Write;
                let _ = stdin.write_all(&input);
            }
        })
    });

    // stdout / stderr は上限付きで読み取るスレッドに任せる。
    let overflow = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let spawn_reader = |pipe: Option<Box<dyn Read + Send>>, max: usize, overflow_flag: bool| {
        let overflow = std::sync::Arc::clone(&overflow);
        let (sender, receiver) = std::sync::mpsc::channel::<(Vec<u8>, bool)>();
        std::thread::spawn(move || {
            let mut kept: Vec<u8> = Vec::new();
            let mut truncated = false;
            if let Some(mut pipe) = pipe {
                let mut buffer = [0u8; 64 * 1024];
                loop {
                    match pipe.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            if kept.len() + read > max {
                                let keep = max.saturating_sub(kept.len());
                                kept.extend_from_slice(&buffer[..keep]);
                                truncated = true;
                                if overflow_flag {
                                    overflow.store(true, std::sync::atomic::Ordering::SeqCst);
                                }
                                // 上限超過分は読み捨ててプロセスを詰まらせない。
                            } else {
                                kept.extend_from_slice(&buffer[..read]);
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            let _ = sender.send((kept, truncated));
        });
        receiver
    };
    let stdout_rx = spawn_reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        options.max_stdout,
        options.kill_on_stdout_overflow,
    );
    let stderr_rx = spawn_reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        options.max_stderr,
        false,
    );

    let deadline = std::time::Instant::now() + options.timeout;
    let mut timed_out = false;
    let mut killed_for_overflow = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if options.kill_on_stdout_overflow
                    && overflow.load(std::sync::atomic::Ordering::SeqCst)
                {
                    killed_for_overflow = true;
                    let _ = child.kill();
                    break child
                        .wait()
                        .map_err(|e| format!("gitコマンドの終了を待てませんでした: {e}"))?;
                }
                if std::time::Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    break child
                        .wait()
                        .map_err(|e| format!("gitコマンドの終了を待てませんでした: {e}"))?;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(format!("gitコマンドの終了を待てませんでした: {e}")),
        }
    };
    if timed_out {
        // 孫プロセスがパイプを握っていても待たずに返す
        // （読み取りスレッドはパイプが閉じれば自然に終わる）。
        return Err(format!(
            "git {subcommand} がタイムアウトしました（{}秒）",
            options.timeout.as_secs()
        ));
    }
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    // 子プロセス（フック・ssh等）がパイプを握ったままでも固まらないよう、
    // 読み取り結果は合計1秒以内の待ち時間で受け取る。
    let recv_deadline = std::time::Instant::now() + Duration::from_secs(1);
    let recv = |rx: std::sync::mpsc::Receiver<(Vec<u8>, bool)>| {
        let remaining = recv_deadline.saturating_duration_since(std::time::Instant::now());
        rx.recv_timeout(remaining).unwrap_or_default()
    };
    let (stdout, stdout_truncated) = recv(stdout_rx);
    let (stderr, _) = recv(stderr_rx);

    Ok(Output {
        status,
        stdout,
        stderr,
        stdout_truncated: stdout_truncated || killed_for_overflow,
    })
}

/// git コマンドを実行し、成功時は標準出力（前後の空白を除去）を返す。
fn run_git_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    let args_os: Vec<OsString> = args.iter().map(OsString::from).collect();
    run_git_ok_os(dir, &args_os)
}

/// [`run_git_ok`] の OsString 版。失敗時はコマンド名・終了コード付きで返す。
fn run_git_ok_os(dir: &Path, args: &[OsString]) -> Result<String, String> {
    let output = run_git_os(dir, args, &RunOptions::mutation())?;
    if output.status.success() {
        Ok(decode_text_bytes(&output.stdout).trim().to_string())
    } else {
        let subcommand = args
            .first()
            .map(|a| a.to_string_lossy().into_owned())
            .unwrap_or_default();
        Err(format!(
            "git {subcommand} が失敗しました: {}",
            summarize_output(&output)
        ))
    }
}

/// 失敗時の要約。終了コードと stderr（なければ stdout）の末尾を含む。
fn summarize_output(output: &Output) -> String {
    let stderr = decode_text_bytes(&output.stderr);
    let mut summary = summarize_text(&stderr);
    if summary.is_empty() {
        summary = summarize_text(&decode_text_bytes(&output.stdout));
    }
    let code = output
        .status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "シグナル終了".to_string());
    if summary.is_empty() {
        format!("終了コード {code}")
    } else {
        format!("{summary}（終了コード {code}）")
    }
}

/// stdout と stderr を合わせた要約（push/pull の成功時など）。
fn summarize_combined(output: &Output) -> String {
    let stdout = decode_text_bytes(&output.stdout);
    let stderr = decode_text_bytes(&output.stderr);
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
    fn branch_list_checkout_create() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let file = repo.write("a.txt", "main\n");
        exec_git(&repo.dir, &["add", "."]);
        exec_git(&repo.dir, &["commit", "-m", "init"]);
        exec_git(&repo.dir, &["branch", "feature/x"]);
        // リモート追跡ブランチを直接作る（fetchなし）
        exec_git(
            &repo.dir,
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        );
        exec_git(
            &repo.dir,
            &["update-ref", "refs/remotes/origin/topic", "HEAD"],
        );
        exec_git(
            &repo.dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );

        let list = list_branches(&file).expect("一覧を取得できる");
        assert_eq!(list.current.as_deref(), Some("main"));
        assert_eq!(list.detached, None);
        let names: Vec<(&str, bool, bool)> = list
            .branches
            .iter()
            .map(|b| (b.name.as_str(), b.current, b.remote))
            .collect();
        // 現在が先頭、ローカル→リモート、origin/HEAD は出ない
        assert_eq!(
            names,
            vec![
                ("main", true, false),
                ("feature/x", false, false),
                ("origin/main", false, true),
                ("origin/topic", false, true),
            ]
        );

        // ローカル切替
        let message = checkout_branch(&file, "feature/x", false).expect("切り替えられる");
        assert!(message.contains("feature/x"));
        assert_eq!(
            list_branches(&file).unwrap().current.as_deref(),
            Some("feature/x")
        );

        // リモートから追跡ブランチ作成して切替
        checkout_branch(&file, "origin/topic", true).expect("追跡ブランチを作れる");
        let list = list_branches(&file).unwrap();
        assert_eq!(list.current.as_deref(), Some("topic"));
        let topic = list
            .branches
            .iter()
            .find(|b| b.name == "topic" && !b.remote)
            .expect("ローカル topic がある");
        // 合成リモート（remote設定なし）では上流が付かない場合がある
        assert!(matches!(
            topic.upstream.as_deref(),
            None | Some("origin/topic")
        ));

        // 新規作成して切替、同名はエラー、不正名はエラー
        create_branch(&file, "new-branch").expect("作成できる");
        assert_eq!(
            list_branches(&file).unwrap().current.as_deref(),
            Some("new-branch")
        );
        assert!(create_branch(&file, "new-branch").is_err());
        assert!(create_branch(&file, "-evil").is_err());
        assert!(create_branch(&file, "a..b").is_err());
        assert!(create_branch(&file, "has space").is_err());
        assert!(checkout_branch(&file, "--force", false).is_err());

        // 競合する作業ツリー変更があると切替は拒否され、変更は残る
        exec_git(&repo.dir, &["switch", "main"]);
        exec_git(&repo.dir, &["switch", "-c", "other"]);
        repo.write("a.txt", "other\n");
        exec_git(&repo.dir, &["commit", "-am", "other"]);
        exec_git(&repo.dir, &["switch", "main"]);
        repo.write("a.txt", "dirty\n");
        let error = checkout_branch(&file, "other", false).expect_err("競合で失敗する");
        assert!(error.contains("競合"), "{error}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "dirty\n");

        // detached HEAD 表示
        exec_git(&repo.dir, &["checkout", "--", "a.txt"]);
        exec_git(&repo.dir, &["checkout", "--detach", "HEAD"]);
        let list = list_branches(&file).unwrap();
        assert_eq!(list.current, None);
        assert!(list.detached.is_some());
        assert!(list.branches.iter().all(|b| !b.current));
    }

    #[test]
    fn stash_create_list_apply_pop_drop() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let file = repo.write("a.txt", "one\n");
        exec_git(&repo.dir, &["add", "."]);
        exec_git(&repo.dir, &["commit", "-m", "init"]);

        // スタッシュなし・変更なし
        assert!(list_stashes(&file).expect("一覧").is_empty());
        let error = create_stash(&file, Some("nothing"), false).expect_err("変更なしはエラー");
        assert!(error.contains("退避する変更がありません"), "{error}");

        // 未追跡だけでは退避されず、含める指定で退避される
        repo.write("u.txt", "untracked\n");
        let error = create_stash(&file, None, false).expect_err("未追跡だけはエラー");
        assert!(error.contains("未追跡ファイルも含める"), "{error}");
        assert!(repo.path("u.txt").exists(), "ファイルは残る");
        let message = create_stash(&file, Some("-leading dash"), true).expect("退避できる");
        assert!(message.contains("-leading dash"), "{message}");
        assert!(!repo.path("u.txt").exists(), "未追跡も退避された");

        // 追跡ファイルの変更（ステージ済み＋未ステージ）も退避される
        repo.write("a.txt", "staged\n");
        exec_git(&repo.dir, &["add", "a.txt"]);
        repo.write("a.txt", "staged+worktree\n");
        create_stash(&file, Some("wip work"), false).expect("退避できる");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");

        // 一覧（新しい順、メッセージ・ブランチ・日時）
        let list = list_stashes(&file).expect("一覧");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].reference, "stash@{0}");
        assert_eq!(list[0].index, 0);
        assert_eq!(list[0].message, "wip work");
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert_eq!(list[0].date.len(), "2026-12-16 14:50".len());
        assert_eq!(list[1].message, "-leading dash");
        assert_ne!(list[0].hash, list[1].hash);

        // index がずれた想定: ハッシュ不一致では適用・削除しない
        let error = apply_stash(&file, "stash@{0}", Some(&list[1].hash), false)
            .expect_err("取り違えを防ぐ");
        assert!(error.contains("古くなっています"), "{error}");
        assert!(drop_stash(&file, "stash@{0}", Some(&list[1].hash)).is_err());
        assert_eq!(list_stashes(&file).unwrap().len(), 2);

        // apply はスタッシュを残し、変更は未ステージで戻る
        let message =
            apply_stash(&file, &list[0].reference, Some(&list[0].hash), false).expect("適用");
        assert!(message.contains("stash@{0}"), "{message}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "staged+worktree\n");
        assert_eq!(list_stashes(&file).unwrap().len(), 2);
        exec_git(&repo.dir, &["checkout", "--", "a.txt"]);

        // pop は適用して削除する
        let list = list_stashes(&file).unwrap();
        apply_stash(&file, &list[0].reference, Some(&list[0].hash), true).expect("pop");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "staged+worktree\n");
        let list = list_stashes(&file).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].message, "-leading dash");
        exec_git(&repo.dir, &["checkout", "--", "a.txt"]);

        // drop で未追跡入りスタッシュを消す（ファイルは戻らない）
        let stamp_before = repo_stamp(&repo.dir).expect("スタンプ");
        drop_stash(&file, &list[0].reference, Some(&list[0].hash)).expect("削除");
        assert!(list_stashes(&file).unwrap().is_empty());
        assert!(!repo.path("u.txt").exists());
        assert_ne!(
            repo_stamp(&repo.dir).expect("スタンプ"),
            stamp_before,
            "スタッシュ削除でスタンプが変わる"
        );

        // 不正な参照・存在しない参照・不正なメッセージは弾く
        for bad in [
            "--index",
            "stash@{-1}",
            "stash@{x}",
            "stash@{01}",
            "stash@{0} --index",
            "refs/stash",
            "stash@{999999}",
            "",
        ] {
            assert!(apply_stash(&file, bad, None, false).is_err(), "{bad}");
            assert!(drop_stash(&file, bad, None).is_err(), "{bad}");
        }
        let error = apply_stash(&file, "stash@{5}", None, false).expect_err("存在しない");
        assert!(error.contains("見つかりません"), "{error}");
        repo.write("a.txt", "two\n");
        assert!(create_stash(&file, Some("line1\nline2"), false).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two\n");
    }

    #[test]
    fn stash_conflicts_keep_stash_and_changes() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let file = repo.write("a.txt", "base\n");
        exec_git(&repo.dir, &["add", "."]);
        exec_git(&repo.dir, &["commit", "-m", "init"]);

        // 競合する pop: マーカーが残り、スタッシュも残る
        repo.write("a.txt", "stashed\n");
        create_stash(&file, Some("conflict me"), false).expect("退避");
        repo.write("a.txt", "head\n");
        exec_git(&repo.dir, &["commit", "-am", "head"]);
        let list = list_stashes(&file).unwrap();
        let error = apply_stash(&file, &list[0].reference, Some(&list[0].hash), true)
            .expect_err("競合で失敗する");
        assert!(error.contains("競合"), "{error}");
        assert!(error.contains("残っています"), "{error}");
        assert!(error.contains("CONFLICT"), "gitの詳細を含む: {error}");
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("<<<<<<<"), "{content}");
        assert!(content.contains("stashed"), "{content}");
        assert_eq!(list_stashes(&file).unwrap().len(), 1, "スタッシュは残る");

        // 競合中は作成・再適用を拒否する（削除だけは許可）
        assert!(create_stash(&file, None, false).is_err());
        assert!(apply_stash(&file, "stash@{0}", None, false).is_err());
        // 解決してから削除できる
        repo.write("a.txt", "resolved\n");
        exec_git(&repo.dir, &["add", "a.txt"]);
        drop_stash(&file, "stash@{0}", None).expect("競合解決後は削除できる");
        exec_git(&repo.dir, &["checkout", "--", "a.txt"]);
        exec_git(&repo.dir, &["reset", "--hard", "-q", "HEAD"]);

        // 作業ツリー変更と競合する apply は上書きせず拒否する
        repo.write("a.txt", "stashed2\n");
        create_stash(&file, Some("second"), false).expect("退避");
        repo.write("a.txt", "local\n");
        let error = apply_stash(&file, "stash@{0}", None, false).expect_err("上書き拒否");
        assert!(error.contains("競合"), "{error}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "local\n");
        assert_eq!(list_stashes(&file).unwrap().len(), 1);
        exec_git(&repo.dir, &["checkout", "--", "a.txt"]);
        drop_stash(&file, "stash@{0}", None).expect("削除");

        // 未追跡ファイルが既にあると復元できず、既存ファイルは残る
        repo.write("u.txt", "stashed untracked\n");
        create_stash(&file, Some("with untracked"), true).expect("退避");
        repo.write("u.txt", "local untracked\n");
        let error = apply_stash(&file, "stash@{0}", None, true).expect_err("復元失敗");
        assert!(error.contains("未追跡ファイルが既に存在"), "{error}");
        assert_eq!(
            std::fs::read_to_string(repo.path("u.txt")).unwrap(),
            "local untracked\n"
        );
        assert_eq!(list_stashes(&file).unwrap().len(), 1, "popでも残る");
    }

    #[test]
    fn stash_guards_unborn_and_operation() {
        // 初回コミット前は作成できない
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let file = repo.write("a.txt", "one\n");
        let error = create_stash(&file, None, true).expect_err("初回コミット前");
        assert!(error.contains("初回コミット前"), "{error}");
        assert!(list_stashes(&file).expect("一覧は空").is_empty());

        // マージ等の操作中は作成・適用を拒否する
        exec_git(&repo.dir, &["add", "."]);
        exec_git(&repo.dir, &["commit", "-m", "init"]);
        repo.write("a.txt", "two\n");
        create_stash(&file, Some("saved"), false).expect("退避");
        repo.write("a.txt", "three\n");
        let head = exec_git(&repo.dir, &["rev-parse", "HEAD"]);
        std::fs::write(repo.path(".git/MERGE_HEAD"), format!("{head}\n")).expect("書ける");
        let error = create_stash(&file, None, false).expect_err("マージ中は作成不可");
        assert!(error.contains("マージ"), "{error}");
        assert!(apply_stash(&file, "stash@{0}", None, false).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "three\n");
        std::fs::remove_file(repo.path(".git/MERGE_HEAD")).expect("消せる");

        // リポジトリ外
        let plain = TempDir::new();
        let outside = plain.write("memo.txt", "hello\n");
        assert!(list_stashes(&outside).is_err());
        assert!(create_stash(&outside, None, false).is_err());
        assert!(apply_stash(&outside, "stash@{0}", None, false).is_err());
        assert!(drop_stash(&outside, "stash@{0}", None).is_err());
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
            strip_verbatim_prefix(std::fs::canonicalize(&repo.dir).expect("canonicalize"))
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
            strip_verbatim_prefix(std::fs::canonicalize(&repo.dir).expect("canonicalize"))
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

        // ステージなしでは commit_changes は何もコミットしない（安全側の既定）。
        assert_eq!(
            commit_changes(&repo.dir, "ステージなし").expect("変更なし"),
            "変更なし"
        );
        assert!(!repo_status(&repo.dir).expect("状態").changes.is_empty());
        // 全変更コミットは明示的な commit_all_changes のみ。
        let result = commit_all_changes(&repo.dir, "初回コミット").expect("コミットできる");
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

        // 未追跡も含めて全変更コミット（明示API）。
        repo.write("c.txt", "c v1\n");
        commit_all_changes(&repo.dir, "bとc").expect("コミットできる");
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
        commit_all_changes(&repo.dir, "v1").expect("コミットできる");
        exec_git(
            &repo.dir,
            &["remote", "add", "origin", &bare.to_string_lossy()],
        );
        exec_git(&repo.dir, &["push", "-u", "origin", "main"]);

        // ローカルだけ1コミット進める（ahead 1）。
        repo.write("local.txt", "local\n");
        commit_all_changes(&repo.dir, "local").expect("コミットできる");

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
        commit_all_changes(&lonely.dir, "x").expect("コミットできる");
        let err = sync(&lonely.dir).expect_err("上流なしは失敗する");
        assert!(err.contains("pull"), "{err}");
    }

    #[test]
    fn conflict_status_and_discard_error() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "base\n");
        commit_all_changes(&repo.dir, "base").expect("コミットできる");
        exec_git(&repo.dir, &["checkout", "-b", "other"]);
        repo.write("a.txt", "other\n");
        commit_all_changes(&repo.dir, "other").expect("コミットできる");
        exec_git(&repo.dir, &["checkout", "main"]);
        repo.write("a.txt", "main\n");
        commit_all_changes(&repo.dir, "main").expect("コミットできる");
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
        assert_eq!(
            map.get(b"src/main.rs".as_slice()),
            Some(&(Some(12), Some(3)))
        );
        assert_eq!(map.get(b"bin.dat".as_slice()), Some(&(None, None)));
        assert_eq!(map.get("新.txt".as_bytes()), Some(&(Some(0), Some(0))));
        assert!(!map.contains_key("旧.txt".as_bytes()));
        assert_eq!(
            map.get("日本語 ファイル.txt".as_bytes()),
            Some(&(Some(2), Some(1)))
        );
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
    #[test]
    fn commit_staged_only_detached_and_merge_guards() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "a1\n");
        repo.write("b.txt", "b1\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");

        // 未ステージ・未追跡だけでは commit_changes は何もしない。
        repo.write("a.txt", "a2\n");
        repo.write("untracked.txt", "u\n");
        assert_eq!(
            commit_changes(&repo.dir, "ステージなし").expect("変更なし"),
            "変更なし"
        );
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "a.txt", 'M', false), "{status:?}");
        assert!(
            has_change(&status, "untracked.txt", 'U', false),
            "{status:?}"
        );
        assert_eq!(exec_git(&repo.dir, &["show", "HEAD:a.txt"]), "a1");

        // ステージ済みだけがコミットされ、未追跡は残る。
        stage_file(&repo.dir, "a.txt").expect("ステージ");
        commit_changes(&repo.dir, "aだけ").expect("コミット");
        assert_eq!(exec_git(&repo.dir, &["show", "HEAD:a.txt"]), "a2");
        assert!(repo.path("untracked.txt").exists());
        assert!(
            repo_status(&repo.dir)
                .expect("状態")
                .changes
                .iter()
                .any(|c| c.rel_path == "untracked.txt")
        );
        std::fs::remove_file(repo.path("untracked.txt")).expect("削除");

        // detached HEAD では全コミット系を拒否する（孤児コミット防止）。
        exec_git(&repo.dir, &["checkout", "--detach", "HEAD"]);
        repo.write("a.txt", "a3\n");
        stage_file(&repo.dir, "a.txt").expect("ステージ");
        let err = commit_changes(&repo.dir, "detached").expect_err("拒否される");
        assert!(err.contains("detached"), "{err}");
        assert!(commit_all_changes(&repo.dir, "detached").is_err());
        assert!(auto_commit(&repo.path("a.txt"), "detached").is_err());
        assert!(push(&repo.dir).is_err());
        assert!(pull(&repo.dir).is_err());
        exec_git(&repo.dir, &["checkout", "main"]);
        exec_git(
            &repo.dir,
            &["restore", "--staged", "--worktree", "--", "a.txt"],
        );

        // マージ中: auto_commit と全変更コミットは拒否、
        // 競合解決後のステージ済みコミット（マージ完了）は許可。
        exec_git(&repo.dir, &["checkout", "-b", "other"]);
        repo.write("b.txt", "b-other\n");
        commit_all_changes(&repo.dir, "other").expect("コミット");
        exec_git(&repo.dir, &["checkout", "main"]);
        repo.write("b.txt", "b-main\n");
        commit_all_changes(&repo.dir, "main").expect("コミット");
        let output = Command::new("git")
            .args(["merge", "other"])
            .current_dir(&repo.dir)
            .output()
            .expect("gitを実行できる");
        assert!(!output.status.success());
        // 競合マーカーが残る間はステージできない。
        let err = stage_file(&repo.dir, "b.txt").expect_err("マーカーありは拒否");
        assert!(err.contains("競合マーカー"), "{err}");
        assert!(auto_commit(&repo.path("a.txt"), "merge中").is_err());
        assert!(commit_all_changes(&repo.dir, "merge中").is_err());
        assert!(commit_changes(&repo.dir, "merge中").is_err());
        // 解決してステージすればマージ完了コミットができる。
        repo.write("b.txt", "b-merged\n");
        stage_file(&repo.dir, "b.txt").expect("解決後はステージできる");
        commit_changes(&repo.dir, "マージ完了").expect("マージ完了コミット");
        assert_eq!(exec_git(&repo.dir, &["show", "HEAD:b.txt"]), "b-merged");
        // マージコミットになっている（親が2つ）。
        let parents = exec_git(&repo.dir, &["rev-list", "--parents", "-n", "1", "HEAD"]);
        assert_eq!(parents.split_whitespace().count(), 3, "{parents}");
    }

    #[test]
    fn auto_commit_rename_not_split() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let old = repo.write("old.txt", "a\nb\nc\nd\ne\n");
        repo.write("keep.txt", "keep\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");

        // 未ステージリネーム: 新パスで auto_commit しても旧削除が残らない。
        let new = repo.path("new.txt");
        std::fs::rename(&old, &new).expect("リネーム");
        repo.write("new.txt", "a\nb\nC\nd\ne\n");
        auto_commit(&new, "リネーム").expect("コミット");
        let status = repo_status(&repo.dir).expect("状態");
        assert!(status.changes.is_empty(), "{status:?}");
        assert_eq!(
            exec_git(&repo.dir, &["show", "HEAD:new.txt"]),
            "a\nb\nC\nd\ne"
        );
        assert!(exec_git(&repo.dir, &["ls-tree", "--name-only", "HEAD"]).contains("new.txt"));
        assert!(!exec_git(&repo.dir, &["ls-tree", "--name-only", "HEAD"]).contains("old.txt"));

        // ステージ済みリネーム: 新パス指定でも旧削除がステージに残らない。
        exec_git(&repo.dir, &["mv", "new.txt", "renamed.txt"]);
        auto_commit(&repo.path("renamed.txt"), "再リネーム").expect("コミット");
        let status = repo_status(&repo.dir).expect("状態");
        assert!(status.changes.is_empty(), "{status:?}");

        // 旧パス指定の auto_commit でもリネーム全体が1コミットになる。
        let renamed = repo.path("renamed.txt");
        let final_path = repo.path("final.txt");
        std::fs::rename(&renamed, &final_path).expect("リネーム");
        auto_commit(&renamed, "旧パス指定").expect("コミット");
        let status = repo_status(&repo.dir).expect("状態");
        assert!(status.changes.is_empty(), "{status:?}");
        assert!(exec_git(&repo.dir, &["ls-tree", "--name-only", "HEAD"]).contains("final.txt"));

        // 無関係な削除は巻き込まない（似ていない新規ファイル）。
        std::fs::remove_file(repo.path("keep.txt")).expect("削除");
        let fresh = repo.write("fresh.txt", "まったく違う内容\n行2\n行3\n");
        auto_commit(&fresh, "新規").expect("コミット");
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "keep.txt", 'D', false), "{status:?}");
    }

    #[test]
    fn discard_scopes_and_recreated_file() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "a1\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");

        // Worktree範囲: ステージ済みは残り、作業ツリーだけ戻る。
        repo.write("a.txt", "a2\n");
        stage_file(&repo.dir, "a.txt").expect("ステージ");
        repo.write("a.txt", "a3\n");
        discard_file_scoped(&repo.dir, "a.txt", DiscardScope::Worktree).expect("破棄");
        assert_eq!(std::fs::read_to_string(repo.path("a.txt")).unwrap(), "a2\n");
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "a.txt", 'M', true), "{status:?}");
        assert!(!has_change(&status, "a.txt", 'M', false), "{status:?}");

        // Staged範囲: ステージだけ解除され、作業ツリーは残る。
        repo.write("a.txt", "a3\n");
        discard_file_scoped(&repo.dir, "a.txt", DiscardScope::Staged).expect("破棄");
        assert_eq!(std::fs::read_to_string(repo.path("a.txt")).unwrap(), "a3\n");
        let status = repo_status(&repo.dir).expect("状態");
        assert!(!has_change(&status, "a.txt", 'M', true), "{status:?}");
        assert!(has_change(&status, "a.txt", 'M', false), "{status:?}");
        discard_file(&repo.dir, "a.txt").expect("全破棄");
        assert_eq!(std::fs::read_to_string(repo.path("a.txt")).unwrap(), "a1\n");

        // ステージ済み新規追加: Stagedはファイルが残り、Allは消える。
        repo.write("new.txt", "new\n");
        stage_file(&repo.dir, "new.txt").expect("ステージ");
        discard_file_scoped(&repo.dir, "new.txt", DiscardScope::Staged).expect("破棄");
        assert!(repo.path("new.txt").exists());
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "new.txt", 'U', false), "{status:?}");
        stage_file(&repo.dir, "new.txt").expect("再ステージ");
        discard_file_scoped(&repo.dir, "new.txt", DiscardScope::All).expect("破棄");
        assert!(!repo.path("new.txt").exists());

        // ステージ済み削除＋再作成: Allは再作成分だけでなくHEADに戻す。
        exec_git(&repo.dir, &["rm", "-q", "--cached", "a.txt"]);
        repo.write("a.txt", "recreated\n");
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "a.txt", 'D', true), "{status:?}");
        assert!(has_change(&status, "a.txt", 'U', false), "{status:?}");
        discard_file(&repo.dir, "a.txt").expect("全破棄");
        assert_eq!(std::fs::read_to_string(repo.path("a.txt")).unwrap(), "a1\n");
        assert!(repo_status(&repo.dir).expect("状態").changes.is_empty());

        // 同じ状況でWorktree範囲は再作成分だけ消え、ステージ済み削除が残る。
        exec_git(&repo.dir, &["rm", "-q", "--cached", "a.txt"]);
        repo.write("a.txt", "recreated2\n");
        discard_file_scoped(&repo.dir, "a.txt", DiscardScope::Worktree).expect("破棄");
        assert!(!repo.path("a.txt").exists());
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "a.txt", 'D', true), "{status:?}");
        discard_file(&repo.dir, "a.txt").expect("全破棄で復元");
        assert_eq!(std::fs::read_to_string(repo.path("a.txt")).unwrap(), "a1\n");

        // .git 配下は対象にできない。
        assert!(discard_file(&repo.dir, ".git/config").is_err());
        assert!(stage_file(&repo.dir, ".git/config").is_err());
    }

    #[test]
    fn history_rename_path_and_show_at() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("old.txt", "one\ntwo\nthree\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");
        exec_git(&repo.dir, &["mv", "old.txt", "new.txt"]);
        repo.write("new.txt", "one\nTWO\nthree\n");
        commit_all_changes(&repo.dir, "リネーム").expect("コミット");
        repo.write("new.txt", "one\nTWO\nthree\nfour\n");
        commit_all_changes(&repo.dir, "追記").expect("コミット");

        let new_path = repo.path("new.txt");
        let commits = history(&new_path, 10).expect("履歴");
        assert_eq!(commits.len(), 3, "{commits:?}");
        assert_eq!(commits[0].path_at_commit, "new.txt");
        assert_eq!(commits[1].path_at_commit, "new.txt");
        // リネーム前のコミットは旧パスを持つ。
        assert_eq!(commits[2].path_at_commit, "old.txt");
        // show_at は旧パスを自動解決する。
        assert_eq!(
            show_at(&new_path, &commits[2].hash).expect("旧内容"),
            "one\ntwo\nthree\n"
        );
        assert_eq!(
            show_at_path(&new_path, &commits[2].hash, &commits[2].path_at_commit).expect("旧内容"),
            "one\ntwo\nthree\n"
        );
        assert_eq!(
            show_at(&new_path, &commits[0].hash).expect("新内容"),
            "one\nTWO\nthree\nfour\n"
        );
    }

    #[test]
    fn shift_jis_show_and_diff() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        // 「こんにちは\n世界\n」のShift_JIS
        let sjis: &[u8] = &[
            0x82, 0xB1, 0x82, 0xF1, 0x82, 0xC9, 0x82, 0xBF, 0x82, 0xCD, b'\n', 0x90, 0xA2, 0x8A,
            0x45, b'\n',
        ];
        let file = repo.path("sjis.txt");
        std::fs::write(&file, sjis).expect("書ける");
        commit_all_changes(&repo.dir, "sjis").expect("コミット");
        let hash = exec_git(&repo.dir, &["rev-parse", "HEAD"]);
        assert_eq!(show_at(&file, &hash).expect("表示"), "こんにちは\n世界\n");

        // 差分もShift_JIS行をデコードして返す。
        let mut changed = sjis.to_vec();
        changed.extend_from_slice(&[0x82, 0xB1, 0x82, 0xF1, b'\n']); // こん
        std::fs::write(&file, &changed).expect("書ける");
        let diff = diff_text(&file).expect("差分");
        assert!(diff.contains("+こん"), "{diff}");
        // ガターも壊れない。
        let diff_map = diff_lines(&file);
        assert_eq!(diff_map.get(&2), Some(&DiffKind::Added), "{diff_map:?}");

        // 未追跡のShift_JISも生成diffでデコードされる。
        let untracked = repo.path("sjis_new.txt");
        std::fs::write(&untracked, sjis).expect("書ける");
        let diff = diff_text(&untracked).expect("差分");
        assert!(diff.contains("+こんにちは"), "{diff}");
    }

    #[test]
    fn show_at_size_limit() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let big = repo.write("big.txt", &"x".repeat(SHOW_MAX_BYTES + 1));
        commit_all_changes(&repo.dir, "big").expect("コミット");
        let hash = exec_git(&repo.dir, &["rev-parse", "HEAD"]);
        let err = show_at(&big, &hash).expect_err("上限超過はエラー");
        assert!(err.contains("大きすぎ"), "{err}");
    }

    #[test]
    fn combined_diff_parse_and_conflict_diff() {
        // combined diff の単体解析
        let text = "diff --cc a.txt\n\
                    index 111,222..000\n\
                    --- a/a.txt\n\
                    +++ b/a.txt\n\
                    @@@ -1,3 -1,3 +1,5 @@@\n\
                    ++<<<<<<< HEAD\n\
                    \x20+main\n\
                    ++=======\n\
                    + other\n\
                    ++>>>>>>> other\n\
                    \x20\x20common\n";
        let (lines, _total, added, deleted) = parse_unified_diff_limited(text, usize::MAX);
        assert_eq!(added, 5, "{lines:?}");
        assert_eq!(deleted, 0);
        let conflict_line = &lines[5];
        assert_eq!(conflict_line.kind, DiffLineKind::Added);
        assert_eq!(conflict_line.text, "<<<<<<< HEAD");
        assert_eq!(conflict_line.new_no, Some(1));
        let common = lines.last().expect("最終行");
        assert_eq!(common.kind, DiffLineKind::Context);
        assert_eq!(
            (common.old_no, common.old2_no, common.new_no),
            (Some(2), Some(2), Some(6))
        );

        // 実際の競合でも diff_text が combined diff を返し、解析できる。
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "base\ncommon\n");
        commit_all_changes(&repo.dir, "base").expect("コミット");
        exec_git(&repo.dir, &["checkout", "-b", "other"]);
        repo.write("a.txt", "other\ncommon\n");
        commit_all_changes(&repo.dir, "other").expect("コミット");
        exec_git(&repo.dir, &["checkout", "main"]);
        repo.write("a.txt", "main\ncommon\n");
        commit_all_changes(&repo.dir, "main").expect("コミット");
        let output = Command::new("git")
            .args(["merge", "other"])
            .current_dir(&repo.dir)
            .output()
            .expect("gitを実行できる");
        assert!(!output.status.success());
        let diff = diff_text_side(&repo.path("a.txt"), DiffSide::Worktree).expect("競合diff");
        assert!(diff.contains("@@@"), "{diff}");
        let lines = parse_unified_diff(&diff);
        assert!(
            lines.iter().any(|l| l.kind == DiffLineKind::Added),
            "{lines:?}"
        );
        // ガターも combined ハンクを解釈する。
        let gutter = diff_lines(&repo.path("a.txt"));
        assert!(!gutter.is_empty(), "{gutter:?}");
    }

    #[test]
    fn truncated_diff_stats_are_totals() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        // 3000行の新規ファイル（未追跡生成diffが切り詰められる）
        let content: String = (0..3000)
            .map(|i| format!("line {i} {}\n", "x".repeat(80)))
            .collect();
        let file = repo.write("big.txt", &content);
        let diff = diff_text(&file).expect("差分");
        assert!(diff.len() <= DIFF_MAX_BYTES + 300, "{}", diff.len());
        let (_lines, _total, added, deleted) = parse_unified_diff_limited(&diff, 10);
        assert_eq!((added, deleted), (3000, 0));

        // 追跡ファイルの巨大diffも全体統計が付く。
        commit_all_changes(&repo.dir, "big").expect("コミット");
        let changed: String = (0..3000)
            .map(|i| format!("changed {i} {}\n", "y".repeat(80)))
            .collect();
        repo.write("big.txt", &changed);
        let diff = diff_text(&file).expect("差分");
        assert!(
            diff.contains("切り詰めました"),
            "末尾: {}",
            &diff[diff.len() - 200..]
        );
        let (_lines, _total, added, deleted) = parse_unified_diff_limited(&diff, 10);
        assert_eq!((added, deleted), (3000, 3000));
    }

    #[test]
    fn repo_log_comma_branch_refs() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "a\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");
        exec_git(&repo.dir, &["branch", "feat,x"]);
        exec_git(&repo.dir, &["tag", "v1,beta"]);
        let log = repo_log(&repo.dir, 10).expect("履歴");
        assert_eq!(log.len(), 1);
        assert!(
            log[0].refs.iter().any(|r| r == "HEAD -> main"),
            "{:?}",
            log[0].refs
        );
        assert!(
            log[0].refs.iter().any(|r| r == "feat,x"),
            "{:?}",
            log[0].refs
        );
        assert!(
            log[0].refs.iter().any(|r| r == "tag: v1,beta"),
            "{:?}",
            log[0].refs
        );
    }

    #[test]
    fn status_entries_limit_and_stamp_operation() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "a\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");
        for i in 0..10 {
            repo.write(&format!("untracked{i}.txt"), "u\n");
        }
        let (_branch, entries, truncated) =
            status_entries_limited(&repo.dir, None, 3).expect("status");
        assert_eq!(entries.len(), 3);
        assert!(truncated);
        let (_branch, entries, truncated) =
            status_entries_limited(&repo.dir, None, MAX_STATUS_ENTRIES).expect("status");
        assert_eq!(entries.len(), 10);
        assert!(!truncated);

        // マージ状態ファイルでスタンプが変わる。
        let stamp_before = repo_stamp(&repo.dir).expect("スタンプ");
        let head = exec_git(&repo.dir, &["rev-parse", "HEAD"]);
        std::fs::write(repo.path(".git/MERGE_HEAD"), format!("{head}\n")).expect("書ける");
        assert_ne!(repo_stamp(&repo.dir).expect("スタンプ"), stamp_before);
        std::fs::remove_file(repo.path(".git/MERGE_HEAD")).expect("消せる");
    }

    #[test]
    fn safe_directory_config_for_opened_repo() {
        // 所有者が違うリポジトリでも開けるよう、ルートだけを
        // safe.directory に渡す（末尾スラッシュなし・`*` 不使用）。
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let sub = repo.path("sub/dir");
        std::fs::create_dir_all(&sub).expect("サブフォルダ作成");

        for dir in [&repo.dir, &sub] {
            let configs = safe_directory_configs(dir);
            assert!(!configs.is_empty(), "{dir:?}");
            for config in &configs {
                let text = config.to_string_lossy();
                assert!(text.starts_with("safe.directory="), "{text}");
                assert_ne!(text, "safe.directory=*");
                assert!(!text.ends_with('/'), "末尾スラッシュなし: {text}");
                assert!(
                    !text.contains(r"\\?\"),
                    "verbatimプレフィックスなし: {text}"
                );
            }
            // ルートそのものが候補に含まれる（absolutizeで正規化した表記）。
            let root_text = absolutize(&repo.dir)
                .expect("絶対化できる")
                .to_string_lossy()
                .into_owned();
            assert!(
                configs
                    .iter()
                    .any(|c| c.to_string_lossy() == format!("safe.directory={root_text}")),
                "{configs:?}"
            );
        }

        // git_command の引数にも組み込まれる。
        let command = git_command(&sub, &["status".into()], &[]).expect("gitがある");
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.iter().any(|a| a.starts_with("safe.directory=")),
            "{args:?}"
        );
        // safe.directory はサブコマンドより前に置く。
        let safe_pos = args
            .iter()
            .position(|a| a.starts_with("safe.directory="))
            .expect("safe.directoryがある");
        let status_pos = args.iter().position(|a| a == "status").expect("status");
        assert!(safe_pos < status_pos, "{args:?}");
    }

    #[test]
    fn git_command_env_and_exe_resolution() {
        // リポジトリ差し替え系環境変数が子へ渡らない。
        let dir = TempDir::new();
        let command = git_command(&dir.dir, &["status".into()], &[]).expect("gitがある");
        let envs: HashMap<String, Option<String>> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        for removed in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_ASKPASS"] {
            assert_eq!(envs.get(removed), Some(&None), "{removed}");
        }
        assert_eq!(envs.get("LC_ALL").map(|v| v.as_deref()), Some(Some("C")));
        assert_eq!(
            envs.get("GIT_TERMINAL_PROMPT").map(|v| v.as_deref()),
            Some(Some("0"))
        );
        assert!(git_available());
        assert!(git_version().expect("バージョン").contains("git version"));

        // PATH解決: 相対要素・空要素・除外ディレクトリ配下は使わない。
        let fake = TempDir::new();
        let exe_name = if cfg!(windows) { "git.exe" } else { "git" };
        let fake_exe = fake.path(exe_name);
        std::fs::write(&fake_exe, "fake").expect("書ける");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_exe, std::fs::Permissions::from_mode(0o755))
                .expect("実行権限");
        }
        let path_var = std::env::join_paths([
            PathBuf::from("relative/bin"),
            PathBuf::from(""),
            fake.dir.clone(),
        ])
        .expect("PATHを作れる");
        assert_eq!(resolve_git_in_path(&path_var, None), Some(fake_exe.clone()));
        // 除外ディレクトリ（リポジトリ）配下の偽gitは使わない。
        assert_eq!(resolve_git_in_path(&path_var, Some(&fake.dir)), None);
    }

    #[test]
    fn git_timeout() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        // alias経由でsleepするgitコマンドを短いタイムアウトで殺す。
        let started = std::time::Instant::now();
        let err = run_git_os(
            &repo.dir,
            &["-c".into(), "alias.sleepy=!sleep 5".into(), "sleepy".into()],
            &RunOptions {
                timeout: Duration::from_millis(300),
                ..RunOptions::query()
            },
        )
        .expect_err("タイムアウトする");
        assert!(err.contains("タイムアウト"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn external_diff_and_textconv_disabled() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let file = repo.write("a.txt", "one\ntwo\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");
        // 外部diff/textconvに壊れたコマンドを設定しても通常diffになる。
        exec_git(&repo.dir, &["config", "diff.external", "false"]);
        exec_git(&repo.dir, &["config", "diff.evil.textconv", "false"]);
        repo.write(".gitattributes", "*.txt diff=evil\n");
        repo.write("a.txt", "one\nTWO\n");
        let diff = diff_text(&file).expect("差分");
        assert!(diff.contains("+TWO"), "{diff}");
        let gutter = diff_lines(&file);
        assert_eq!(gutter.get(&1), Some(&DiffKind::Modified), "{gutter:?}");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_preserved_and_not_followed() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        let outside = TempDir::new();
        let secret = outside.write("secret.txt", "outside content\n");
        repo.write("keep.txt", "keep\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");

        // 未追跡シンボリックリンクのdiffはリンク先パスで、内容は読まない。
        let link = repo.path("link.txt");
        std::os::unix::fs::symlink(&secret, &link).expect("リンク作成");
        let diff = diff_text(&link).expect("差分");
        assert!(
            diff.contains(&secret.to_string_lossy().into_owned()),
            "{diff}"
        );
        assert!(!diff.contains("outside content"), "{diff}");
        let status = repo_status(&repo.dir).expect("状態");
        let entry = status
            .changes
            .iter()
            .find(|c| c.rel_path == "link.txt")
            .expect("リンクの変更");
        assert_eq!(entry.added, Some(1));

        // auto_commit はリンク自体をコミットする（リンク先の内容ではない）。
        auto_commit(&link, "リンク追加").expect("コミット");
        let blob = exec_git(&repo.dir, &["show", "HEAD:link.txt"]);
        assert_eq!(blob, secret.to_string_lossy().into_owned());
        assert!(
            link.symlink_metadata()
                .expect("メタ")
                .file_type()
                .is_symlink()
        );

        // discard（未追跡リンク）はリンクだけ消し、リンク先は残る。
        let link2 = repo.path("link2.txt");
        std::os::unix::fs::symlink(&secret, &link2).expect("リンク作成");
        discard_file(&repo.dir, "link2.txt").expect("破棄");
        assert!(!link2.exists());
        assert_eq!(
            std::fs::read_to_string(&secret).unwrap(),
            "outside content\n"
        );

        // 親がシンボリックリンク経由の破棄は拒否する。
        std::os::unix::fs::symlink(&outside.dir, repo.path("outside_link")).expect("リンク作成");
        assert!(discard_file(&repo.dir, "outside_link/secret.txt").is_err());
        assert_eq!(
            std::fs::read_to_string(&secret).unwrap(),
            "outside content\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn invalid_utf8_filename_bytes_api() {
        use std::os::unix::ffi::OsStringExt;
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("keep.txt", "keep\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");
        // 不正なUTF-8を含むファイル名
        let name_bytes: Vec<u8> = vec![b'b', b'a', b'd', 0xFF, b'.', b't', b'x', b't'];
        let file = repo.dir.join(OsString::from_vec(name_bytes.clone()));
        std::fs::write(&file, "bad name\n").expect("書ける");

        let status = repo_status(&repo.dir).expect("状態");
        let entry = status
            .changes
            .iter()
            .find(|c| c.rel_path_bytes == name_bytes)
            .expect("バイト列で見つかる");
        assert_eq!(entry.status, 'U');

        // バイト列APIでステージ→コミット→破棄まで正確に扱える。
        stage_file_bytes(&repo.dir, &name_bytes).expect("ステージ");
        commit_changes(&repo.dir, "bad name").expect("コミット");
        assert!(repo_status(&repo.dir).expect("状態").changes.is_empty());
        std::fs::write(&file, "changed\n").expect("書ける");
        discard_file_scoped_bytes(&repo.dir, &name_bytes, DiscardScope::All).expect("破棄");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "bad name\n");
    }

    #[test]
    fn discard_rename_worktree_scope_and_worktree_stamp() {
        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("old.txt", "a\nb\nc\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");

        // ステージ済みリネーム＋作業ツリー変更: Worktree範囲は
        // ステージ済みリネームを残して作業ツリーだけ戻す。
        exec_git(&repo.dir, &["mv", "old.txt", "new.txt"]);
        repo.write("new.txt", "a\nB\nc\n");
        discard_file_scoped(&repo.dir, "new.txt", DiscardScope::Worktree).expect("破棄");
        assert_eq!(
            std::fs::read_to_string(repo.path("new.txt")).unwrap(),
            "a\nb\nc\n"
        );
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "new.txt", 'R', true), "{status:?}");

        // Staged範囲はリネームを解除し、作業ツリー（新ファイル）は残す。
        discard_file_scoped(&repo.dir, "new.txt", DiscardScope::Staged).expect("破棄");
        assert!(repo.path("new.txt").exists());
        assert!(!repo.path("old.txt").exists());
        let status = repo_status(&repo.dir).expect("状態");
        assert!(has_change(&status, "old.txt", 'D', false), "{status:?}");
        assert!(has_change(&status, "new.txt", 'U', false), "{status:?}");
        // 後片付けしてクリーンに戻す。
        std::fs::remove_file(repo.path("new.txt")).expect("削除");
        discard_file(&repo.dir, "old.txt").expect("復元");
        assert!(repo_status(&repo.dir).expect("状態").changes.is_empty());

        // linked worktree 側のコミットで本体のスタンプが変わる。
        let stamp_before = repo_stamp(&repo.dir).expect("スタンプ");
        let worktree = repo.path("wt");
        exec_git(
            &repo.dir,
            &[
                "worktree",
                "add",
                "-b",
                "wt-branch",
                &worktree.to_string_lossy(),
            ],
        );
        exec_git(&worktree, &["config", "user.email", "test@example.com"]);
        exec_git(&worktree, &["config", "user.name", "Test User"]);
        std::fs::write(worktree.join("wt.txt"), "wt\n").expect("書ける");
        exec_git(&worktree, &["add", "-A"]);
        exec_git(&worktree, &["commit", "-m", "wt"]);
        assert_ne!(repo_stamp(&repo.dir).expect("スタンプ"), stamp_before);
        // worktree側の状態も取得できる。
        let wt_status = repo_status(&worktree).expect("worktree状態");
        assert_eq!(wt_status.branch, "wt-branch");
        exec_git(
            &repo.dir,
            &["worktree", "remove", "--force", &worktree.to_string_lossy()],
        );
    }

    #[test]
    fn submodule_status_and_stamp() {
        let base = TempDir::new();
        let sub = base.path("sub-src");
        std::fs::create_dir_all(&sub).expect("作成");
        init_repo(&sub);
        std::fs::write(sub.join("s.txt"), "s1\n").expect("書ける");
        exec_git(&sub, &["add", "-A"]);
        exec_git(&sub, &["commit", "-m", "sub初回"]);

        let repo = TempDir::new();
        init_repo(&repo.dir);
        repo.write("a.txt", "a\n");
        commit_all_changes(&repo.dir, "初回").expect("コミット");
        exec_git(
            &repo.dir,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                &sub.to_string_lossy(),
                "sub",
            ],
        );
        commit_all_changes(&repo.dir, "sub追加").expect("コミット");
        assert!(repo_status(&repo.dir).expect("状態").changes.is_empty());

        // サブモジュール側でコミットすると、本体のスタンプと状態が変わる。
        let stamp_before = repo_stamp(&repo.dir).expect("スタンプ");
        let sub_dir = repo.path("sub");
        exec_git(&sub_dir, &["config", "user.email", "test@example.com"]);
        exec_git(&sub_dir, &["config", "user.name", "Test User"]);
        std::fs::write(sub_dir.join("s.txt"), "s2\n").expect("書ける");
        exec_git(&sub_dir, &["commit", "-am", "sub更新"]);
        assert_ne!(repo_stamp(&repo.dir).expect("スタンプ"), stamp_before);
        let status = repo_status(&repo.dir).expect("状態");
        assert!(
            status.changes.iter().any(|c| c.rel_path == "sub"),
            "{status:?}"
        );
        // サブモジュールのdiscardは拒否し、stageはgitlinkだけと明示する。
        assert!(discard_file(&repo.dir, "sub").is_err());
        let message = stage_file(&repo.dir, "sub").expect("ステージ");
        assert!(message.contains("サブモジュール"), "{message}");
        // サブモジュール内のファイルはサブモジュール側のリポジトリとして扱う。
        let inner = repo_status(&sub_dir.join("s.txt")).expect("内部状態");
        assert_eq!(
            inner.root,
            strip_verbatim_prefix(std::fs::canonicalize(&sub_dir).expect("canonicalize"))
        );
    }
}
