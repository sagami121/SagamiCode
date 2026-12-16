//! Windows PTY: ConPTY（CreatePseudoConsole）＋ジョブオブジェクト。
//! 出力パイプは子終了だけではEOFにならないため、終了監視スレッドが
//! プロセス終了時に ClosePseudoConsole して読み取りを終わらせる。
//!
//! 安全側の方針:
//! - ジョブオブジェクトの作成・設定・割り当てに失敗したら起動自体を
//!   失敗させる（孫プロセスを残すセッションを作らない）。
//! - 終了監視スレッドを作れない場合も起動を失敗させる
//!   （終了検知・末尾出力の取りこぼし防止）。
//! - 裸のコマンド名はカレントディレクトリを検索しない解決に倒す
//!   （CreateProcessW の検索順で作業フォルダの同名exeを掴まない）。
//! - 書き込みは共通の非同期キュー、読み取りは上限付きチャネル
//!   （`pty.rs` 参照）。kill の待ちは最大250msで、
//!   ClosePseudoConsole は別スレッドで行う（UIを止めない）。
//!
//! 必要な windows-sys feature は Cargo.toml に明記:
//! Win32_Foundation / Win32_Security（CreatePipe・CreateProcessW のゲート）/
//! Win32_System_Console / Win32_System_JobObjects /
//! Win32_System_Pipes / Win32_System_Threading。

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    ResumeThread, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::{PtyConfig, WriteQueue, spawn_reader};

/// 所有権付き HANDLE。Drop で CloseHandle する。
struct OwnedHandle(HANDLE);

// HANDLE はスレッド間で受け渡し・同時使用が可能（Win32 の仕様）。
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 as isize != -1 {
            // SAFETY: 所有している有効なハンドルを1回だけ閉じる。
            unsafe { CloseHandle(self.0) };
        }
    }
}

pub struct Inner {
    writer: WriteQueue,
    /// 疑似コンソール。終了監視スレッドと共有する（1回だけ閉じる）。
    hpc: Arc<Mutex<Option<HPCON>>>,
    process: OwnedHandle,
    job: Mutex<Option<OwnedHandle>>,
    pid: u32,
    exited: Mutex<Option<i32>>,
    killed: Mutex<bool>,
}

/// 疑似コンソールを1回だけ閉じる。旧Windowsでは出力パイプが
/// 排出されるまでブロックし得るため、ロックは閉じる前に外し、
/// 呼び出し側は必要なら別スレッドで呼ぶこと。
fn close_pseudo_console(hpc: &Arc<Mutex<Option<HPCON>>>) {
    let taken = {
        let mut guard = hpc.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    if let Some(hpc) = taken {
        // SAFETY: 作成済み疑似コンソールを1回だけ閉じる。
        unsafe { ClosePseudoConsole(hpc) };
    }
}

/// ClosePseudoConsole を別スレッドで行う（排出待ちでUIを止めない）。
fn close_pseudo_console_async(hpc: &Arc<Mutex<Option<HPCON>>>) {
    let thread_hpc = Arc::clone(hpc);
    let spawned = std::thread::Builder::new()
        .name("sagamicode-pty-close".to_string())
        .spawn(move || close_pseudo_console(&thread_hpc));
    if spawned.is_err() {
        // スレッドを作れなければその場で閉じる（閉じないよりはよい）。
        close_pseudo_console(hpc);
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// CommandLineToArgvW の規則で1引数を引用する。
fn quote_arg(arg: &std::ffi::OsStr) -> OsString {
    let s = arg.to_string_lossy();
    if !s.is_empty() && !s.contains([' ', '\t', '"']) {
        return arg.to_os_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in s.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    OsString::from(out)
}

/// 現在の環境に config の上書きを適用した環境ブロック（UTF-16、二重NUL終端）。
fn env_block(config: &PtyConfig) -> Vec<u16> {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    for (key, value) in config.effective_env() {
        let key_str = key.to_string_lossy().to_string();
        if let Some(slot) = vars
            .iter_mut()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(&key_str))
        {
            slot.1 = value;
        } else {
            vars.push((key, value));
        }
    }
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in &vars {
        // '=' を含むキーや空キーは環境ブロックを壊すので落とす。
        if key.is_empty() || key.to_string_lossy().contains('=') {
            continue;
        }
        block.extend(key.encode_wide());
        block.push('=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// コマンドを絶対パスへ解決する。
///
/// パス区切りを含むものはそのまま使う。裸の名前（`pwsh` 等）は
/// System32 → PATH の絶対ディレクトリの順に探し、カレント
/// ディレクトリは検索しない。見つからなければ `NotFound`
/// （CreateProcessW に裸名を渡すと作業フォルダの同名exeが
/// 優先されてしまうため）。
fn resolve_command(command: &std::ffi::OsStr) -> io::Result<OsString> {
    let path = Path::new(command);
    let has_separator = command.to_string_lossy().contains(['\\', '/']);
    if has_separator {
        return Ok(command.to_os_string());
    }
    let has_extension = path.extension().is_some();
    let extensions: &[&str] = if has_extension {
        &[""]
    } else {
        &[".exe", ".com"]
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(system_root) = std::env::var_os("SystemRoot").filter(|v| Path::new(v).is_absolute())
    {
        dirs.push(PathBuf::from(system_root).join("System32"));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            // 相対パス・空エントリはカレントディレクトリ扱いになるので除外。
            if dir.is_absolute() {
                dirs.push(dir);
            }
        }
    }
    for dir in dirs {
        for ext in extensions {
            let mut candidate = dir.join(path);
            if !ext.is_empty() {
                let mut name = candidate.as_os_str().to_os_string();
                name.push(ext);
                candidate = PathBuf::from(name);
            }
            if candidate.is_file() {
                return Ok(candidate.into_os_string());
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("command not found: {}", command.to_string_lossy()),
    ))
}

/// KILL_ON_JOB_CLOSE 付きジョブを作る。失敗はエラーとして返す。
fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: 名前なしジョブの作成。
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = OwnedHandle(handle);
    // SAFETY: ゼロ初期化した構造体にフラグだけ立てて渡す。
    let ok = unsafe {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

pub fn spawn(config: &PtyConfig) -> io::Result<(Inner, Receiver<Vec<u8>>)> {
    let command = resolve_command(&config.command)?;
    // 入力パイプ（親→ConPTY）と出力パイプ（ConPTY→親）
    let (mut input_read, mut input_write): (HANDLE, HANDLE) =
        (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut output_read, mut output_write): (HANDLE, HANDLE) =
        (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: 有効な出力ポインタを渡している。セキュリティ属性は既定（継承不可）。
    unsafe {
        if CreatePipe(&mut input_read, &mut input_write, std::ptr::null(), 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        if CreatePipe(&mut output_read, &mut output_write, std::ptr::null(), 0) == 0 {
            let err = io::Error::last_os_error();
            CloseHandle(input_read);
            CloseHandle(input_write);
            return Err(err);
        }
    }
    let input_read = OwnedHandle(input_read);
    let input_write = OwnedHandle(input_write);
    let output_read = OwnedHandle(output_read);
    let output_write = OwnedHandle(output_write);

    let size = COORD {
        X: config.cols.min(i16::MAX as u16) as i16,
        Y: config.rows.min(i16::MAX as u16) as i16,
    };
    let mut hpc: HPCON = 0;
    // SAFETY: パイプのConPTY側端とサイズを渡している。
    let hr =
        unsafe { CreatePseudoConsole(size, input_read.raw(), output_write.raw(), 0, &mut hpc) };
    if hr < 0 {
        return Err(io::Error::other(format!(
            "CreatePseudoConsole failed: HRESULT {hr:#010x}"
        )));
    }
    let hpc = Arc::new(Mutex::new(Some(hpc)));

    // ジョブオブジェクト（KILL_ON_JOB_CLOSE）でプロセスツリーごと
    // 落とせるようにする。作れなければ孫を残す恐れがあるので
    // 起動自体を失敗させる。
    let job = match create_job() {
        Ok(job) => job,
        Err(e) => {
            close_pseudo_console(&hpc);
            return Err(e);
        }
    };

    // プロセス属性リストに疑似コンソールを登録
    let mut attr_size: usize = 0;
    // SAFETY: サイズ問い合わせ（NULL渡しで必要サイズが返る）。
    unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
    }
    let mut attr_buf = vec![0u8; attr_size];
    let attr_list = attr_buf.as_mut_ptr() as *mut std::ffi::c_void;
    let hpc_raw = *hpc.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: 確保したバッファに対して初期化・更新する。
    let attr_ok = unsafe {
        InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) != 0
            && UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc_raw.unwrap_or(0) as *const std::ffi::c_void,
                std::mem::size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) != 0
    };
    if !attr_ok {
        let err = io::Error::last_os_error();
        close_pseudo_console(&hpc);
        return Err(err);
    }

    // コマンドライン組み立て
    let mut cmdline = quote_arg(&command);
    for arg in &config.args {
        cmdline.push(" ");
        cmdline.push(quote_arg(arg));
    }
    let mut cmdline_wide = wide(&cmdline);
    let env = env_block(config);
    let cwd_wide = config.cwd.as_ref().map(|c| wide(c.as_os_str()));

    // SAFETY: STARTUPINFOEXW はゼロ初期化が有効。
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.lpAttributeList = attr_list;

    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 各ポインタは呼び出し中有効。サスペンド状態で起動し、
    // ジョブへ割り当ててから再開することで子孫の取りこぼしを防ぐ。
    let created = unsafe {
        CreateProcessW(
            std::ptr::null(),
            cmdline_wide.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            env.as_ptr() as *const std::ffi::c_void,
            cwd_wide
                .as_ref()
                .map(|c| c.as_ptr())
                .unwrap_or(std::ptr::null()),
            &startup.StartupInfo,
            &mut pi,
        )
    };
    // SAFETY: 属性リストは CreateProcessW 完了後に破棄してよい。
    unsafe { DeleteProcThreadAttributeList(attr_list) };
    if created == 0 {
        let err = io::Error::last_os_error();
        close_pseudo_console(&hpc);
        return Err(err);
    }
    let process = OwnedHandle(pi.hProcess);
    let thread = OwnedHandle(pi.hThread);
    let pid = pi.dwProcessId;

    // ジョブ割り当て失敗時は、ツリーごと落とせないセッションを
    // 作らないようサスペンド中の子を終了させて失敗を返す。
    // SAFETY: ジョブとサスペンド中のプロセスへの割り当て。
    if unsafe { AssignProcessToJobObject(job.raw(), process.raw()) } == 0 {
        let err = io::Error::last_os_error();
        // SAFETY: 所有しているプロセスハンドルへの終了要求。
        unsafe { TerminateProcess(process.raw(), 1) };
        close_pseudo_console(&hpc);
        return Err(err);
    }
    // SAFETY: サスペンド中の主スレッドを再開する。
    if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
        let err = io::Error::last_os_error();
        // SAFETY: ジョブごと終了させる。
        unsafe { TerminateJobObject(job.raw(), 1) };
        close_pseudo_console(&hpc);
        return Err(err);
    }
    drop(thread);

    // ConPTY側の端は疑似コンソールが保持するので親側では閉じる
    drop(input_read);
    drop(output_write);

    // 親側の端を File として引き取る
    // SAFETY: パイプハンドルの所有権を File へ移す（二重クローズしない）。
    let writer_file = unsafe { File::from_raw_handle(input_write.0 as *mut std::ffi::c_void) };
    std::mem::forget(input_write);
    let reader_file = unsafe { File::from_raw_handle(output_read.0 as *mut std::ffi::c_void) };
    std::mem::forget(output_read);

    // ここから先の失敗時は、ジョブを落としてツリーごと終了させる。
    let setup = (|| -> io::Result<(WriteQueue, Receiver<Vec<u8>>)> {
        let writer = WriteQueue::spawn(writer_file)?;
        let rx = spawn_reader(reader_file)?;
        Ok((writer, rx))
    })();
    let (writer, rx) = match setup {
        Ok(parts) => parts,
        Err(e) => {
            // SAFETY: ジョブごと終了させる（保険にプロセスも）。
            unsafe {
                TerminateJobObject(job.raw(), 1);
                TerminateProcess(process.raw(), 1);
            }
            drop(job);
            close_pseudo_console_async(&hpc);
            return Err(e);
        }
    };

    // 終了監視: ConPTYの出力パイプは子が終了してもEOFにならず、
    // ClosePseudoConsole して初めて読み取りが終わる。そのため
    // プロセス終了を待って疑似コンソールを閉じるスレッドを置く
    // （これが無いと `exit` してもチャネルが閉じず、UIが終了を
    // 検知できない）。作れない場合は起動を失敗させる。
    let mut dup: HANDLE = std::ptr::null_mut();
    // SAFETY: 自プロセス内でプロセスハンドルを複製する。
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            process.raw(),
            GetCurrentProcess(),
            &mut dup,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if duplicated == 0 || dup.is_null() {
        let err = io::Error::last_os_error();
        // SAFETY: ジョブごと終了させる。
        unsafe { TerminateJobObject(job.raw(), 1) };
        drop(job);
        close_pseudo_console_async(&hpc);
        return Err(err);
    }
    let watch_process = OwnedHandle(dup);
    let watch_hpc = Arc::clone(&hpc);
    let watcher = std::thread::Builder::new()
        .name("sagamicode-pty-watcher".to_string())
        .spawn(move || {
            // SAFETY: 複製したプロセスハンドルの終了待ち。
            unsafe { WaitForSingleObject(watch_process.raw(), INFINITE) };
            // 末尾出力がパイプに残っている場合に備え、読み取り
            // スレッドが排出する猶予を少し置いてから閉じる。
            // （チャネル満杯時は読み取り側が背圧で止まっており、
            // ClosePseudoConsole 自体も排出完了まで待つ。）
            std::thread::sleep(std::time::Duration::from_millis(50));
            close_pseudo_console(&watch_hpc);
        });
    if let Err(e) = watcher {
        // SAFETY: ジョブごと終了させる。
        unsafe { TerminateJobObject(job.raw(), 1) };
        drop(job);
        close_pseudo_console_async(&hpc);
        return Err(e);
    }

    Ok((
        Inner {
            writer,
            hpc,
            process,
            job: Mutex::new(Some(job)),
            pid,
            exited: Mutex::new(None),
            killed: Mutex::new(false),
        },
        rx,
    ))
}

impl Inner {
    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        self.writer.write(data)
    }

    pub fn pending_write_bytes(&self) -> usize {
        self.writer.pending_bytes()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let hpc = {
            let guard = self.hpc.lock().unwrap_or_else(|e| e.into_inner());
            *guard
        };
        if let Some(hpc) = hpc {
            let size = COORD {
                X: cols.min(i16::MAX as u16) as i16,
                Y: rows.min(i16::MAX as u16) as i16,
            };
            // SAFETY: 有効な疑似コンソールへのリサイズ通知。
            let hr = unsafe { ResizePseudoConsole(hpc, size) };
            if hr < 0 {
                return Err(io::Error::other(format!(
                    "ResizePseudoConsole failed: HRESULT {hr:#010x}"
                )));
            }
        }
        Ok(())
    }

    pub fn kill(&self) -> io::Result<()> {
        {
            let mut killed = self.killed.lock().unwrap_or_else(|e| e.into_inner());
            if *killed {
                return Ok(());
            }
            *killed = true;
        }
        self.writer.close();
        if matches!(self.try_wait(), Ok(Some(_))) {
            // 終了済みでも疑似コンソールは閉じて読み取りを終わらせる。
            // ジョブも落として、残った孫プロセスを終了させる。
            if let Ok(mut job) = self.job.lock() {
                if let Some(job) = job.take() {
                    // SAFETY: ジョブ内の残存プロセスを終了させる。
                    unsafe { TerminateJobObject(job.raw(), 1) };
                    drop(job);
                }
            }
            close_pseudo_console_async(&self.hpc);
            return Ok(());
        }
        let mut first_error: Option<io::Error> = None;
        // ジョブごと終了（TerminateJobObject）＋ジョブを閉じる
        // （KILL_ON_JOB_CLOSE の保険）でツリー全体を落とす。
        if let Ok(mut job) = self.job.lock()
            && let Some(job) = job.take()
        {
            // SAFETY: 所有しているジョブへの終了要求。
            if unsafe { TerminateJobObject(job.raw(), 1) } == 0 {
                first_error = Some(io::Error::last_os_error());
            }
            drop(job);
        }
        // SAFETY: 所有しているプロセスハンドルへの終了要求（保険）。
        if unsafe { TerminateProcess(self.process.raw(), 1) } == 0
            && !matches!(self.try_wait(), Ok(Some(_)))
            && first_error.is_none()
        {
            first_error = Some(io::Error::last_os_error());
        }
        // ClosePseudoConsole は排出待ちでブロックし得るので別スレッドへ。
        close_pseudo_console_async(&self.hpc);
        // 終了確認は最大250msだけ（以前は最大3秒UIを止めていた）。
        // SAFETY: 所有しているプロセスハンドルの終了待ち（上限付き）。
        let wait = unsafe { WaitForSingleObject(self.process.raw(), 250) };
        if wait == WAIT_TIMEOUT {
            return Err(first_error.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "PTY child did not exit promptly after kill",
                )
            }));
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub fn try_wait(&self) -> io::Result<Option<i32>> {
        let mut exited = self.exited.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(code) = *exited {
            return Ok(Some(code));
        }
        // SAFETY: 所有しているプロセスハンドルの状態確認（即時復帰）。
        let wait = unsafe { WaitForSingleObject(self.process.raw(), 0) };
        if wait == WAIT_OBJECT_0 {
            let mut code: u32 = 0;
            // SAFETY: 終了済みプロセスの終了コード取得。
            if unsafe { GetExitCodeProcess(self.process.raw(), &mut code) } == 0 {
                return Err(io::Error::last_os_error());
            }
            *exited = Some(code as i32);
            Ok(Some(code as i32))
        } else {
            Ok(None)
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // PtySession の Drop でも kill するが、単体でも子を残さない。
        // ジョブハンドルが残っていれば KILL_ON_JOB_CLOSE も効く。
        let _ = self.kill();
    }
}
