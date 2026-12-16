//! Unix PTYで実際にシェルを起動する統合テスト（Linux/macOS）。
//! 全てタイムアウト付きで、ハングしないようにする。

#![cfg(unix)]

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use sagamicode_terminal::{PtyConfig, PtySession, Terminal};

/// 条件を満たすまで出力を集める。タイムアウトしたら panic。
fn collect_until(rx: &Receiver<Vec<u8>>, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut out = String::new();
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => {
                out.push_str(&String::from_utf8_lossy(&chunk));
                if out.contains(needle) {
                    return out;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    panic!("timed out waiting for {needle:?}; got: {out:?}");
}

#[test]
fn shell_echo_roundtrip() {
    let (session, rx) = PtySession::spawn(PtyConfig::new("/bin/sh", 80, 24)).expect("spawn sh");
    assert!(session.is_running());
    assert!(session.pid() > 0);
    session.write(b"echo sagami-pty-ok\r").expect("write echo");
    let out = collect_until(&rx, "sagami-pty-ok", Duration::from_secs(5));
    assert!(out.contains("sagami-pty-ok"));

    // Terminalへ流し込んでも画面に残ること
    let mut term = Terminal::new(80, 24);
    term.feed(out.as_bytes());
    assert!(term.screen_text().contains("sagami-pty-ok"));

    session.write(b"exit\r").expect("write exit");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(code)) = session.try_wait() {
            assert_eq!(code, 0);
            break;
        }
        assert!(Instant::now() < deadline, "sh did not exit");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn command_with_args_and_env_and_cwd() {
    let config = PtyConfig::new("/bin/sh", 40, 10)
        .args(["-c", "echo \"cols=$COLUMNS term=$TERM\"; pwd"])
        .cwd("/tmp")
        .env("TERM", "xterm-256color");
    let (session, rx) = PtySession::spawn(config).expect("spawn sh -c");
    let out = collect_until(&rx, "/tmp", Duration::from_secs(5));
    assert!(out.contains("term=xterm-256color"), "got: {out:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.is_running() {
        assert!(Instant::now() < deadline, "sh -c did not exit");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn kill_terminates_hup_ignoring_descendants() {
    // SIGHUPを無視する孫プロセスも kill で残らないこと
    let config = PtyConfig::new("/bin/sh", 80, 24).args([
        "-c",
        "trap '' HUP; sleep 30 & echo CHILD=$!; echo ready; wait",
    ]);
    let (mut session, rx) = PtySession::spawn(config).expect("spawn sh");
    let out = collect_until(&rx, "ready", Duration::from_secs(5));
    let child_pid: u32 = out
        .split("CHILD=")
        .nth(1)
        .and_then(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .ok()
        })
        .expect("child pid in output");
    session.kill();
    assert!(!session.is_running());
    // 孫プロセスが消えるまで少し待つ
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let alive = std::process::Command::new("kill")
            .args(["-0", &child_pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant {child_pid} survived kill"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn resize_and_kill() {
    let (mut session, rx) = PtySession::spawn(PtyConfig::new("/bin/sh", 80, 24)).expect("spawn sh");
    session.resize(100, 30).expect("resize");
    assert_eq!(session.size(), (100, 30));
    session.write(b"stty size\r").expect("write stty");
    let out = collect_until(&rx, "30 100", Duration::from_secs(5));
    assert!(out.contains("30 100"));
    session.kill();
    assert!(!session.is_running());
}
