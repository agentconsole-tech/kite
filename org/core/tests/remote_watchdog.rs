//! The SSH run launch command (`RemotePlan::cli_command`) and the stale-agent
//! stop (`RemotePlan::stop_stale`) run in a real shell, with a python3 process
//! standing in for sshd: when the session ends, the watchdog stops the agent
//! and the tool it started; a new run stops a leftover agent before copying.
//! Unix only; skipped without python3.

#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use org_core::environments::{remote_plan, SshTarget};

/// Running (a zombie waiting for its parent to reap it counts as stopped:
/// the stand-in sshd here doesn't reap, a real one does).
fn alive(pid: &str) -> bool {
    Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim_start().starts_with('Z'))
}

fn wait_gone(pid: &str, within: Duration) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    !alive(pid)
}

/// Start `cmd` like sshd would (a new session under a parent), return the parent.
fn sshd(cmd: &str) -> std::process::Child {
    let script = "import subprocess,sys,time\nsubprocess.Popen(['sh','-c',sys.argv[1]], start_new_session=True)\ntime.sleep(60)";
    // No inherited stdout/stderr: a leftover must never hold the test's output open.
    Command::new("python3").args(["-c", script, cmd]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
}

fn read_pid(path: &Path) -> String {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(s) = std::fs::read_to_string(path) {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
        assert!(Instant::now() < end, "no pid file");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_remote_agent_stops_when_its_session_ends() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not installed; skipped");
        return;
    }
    let base = std::env::temp_dir().join(format!("kite-watchdog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let target = SshTarget { host: "h".into(), user: None, port: None, remote_dir: Some(base.display().to_string()), image: None };
    let plan = remote_plan(&target, "org", "K-1", "run-1");
    let dir = base.join("org/K-1");
    std::fs::create_dir_all(dir.join(".kite")).unwrap();
    std::fs::write(dir.join(".kite/env"), "").unwrap();
    // A fake agent CLI that starts a long tool and waits for it.
    let agent = base.join("fake-agent");
    std::fs::write(&agent, "#!/bin/sh\n[ -f .kite/env ] || exit 3\nsleep 60 &\necho $! > tool.pid\nwait\n").unwrap();
    Command::new("chmod").arg("+x").arg(&agent).status().unwrap();
    let program = agent.display().to_string();

    // 1. The session ends: the agent and its tool are stopped by the watchdog.
    let mut session = sshd(&plan.cli_command(&program));
    let pid = read_pid(&dir.join(".kite/pid"));
    let tool = read_pid(&dir.join("tool.pid"));
    assert!(alive(&pid) && alive(&tool));
    session.kill().unwrap();
    let _ = session.wait();
    assert!(wait_gone(&pid, Duration::from_secs(15)), "agent outlived its session");
    assert!(wait_gone(&tool, Duration::from_secs(5)), "its tool outlived it");

    // 2. A leftover agent whose session is still up is stopped before a new run copies in.
    let _ = std::fs::remove_file(dir.join("tool.pid"));
    // The stopped run's pid file is left behind (only a new run's setup clears it).
    assert!(dir.join(".kite/pid").exists());
    let _ = std::fs::remove_file(dir.join(".kite/pid"));
    let mut session = sshd(&plan.cli_command(&program));
    let pid = read_pid(&dir.join(".kite/pid"));
    assert!(alive(&pid));
    let status = Command::new("sh").args(["-c", &plan.stop_stale(&program)]).status().unwrap();
    assert!(status.success());
    assert!(wait_gone(&pid, Duration::from_secs(5)), "stale agent still running");
    assert!(!dir.join(".kite/pid").exists());

    // 3. A pid now used by something else is left alone.
    let mut other = Command::new("sleep").arg("30").stdout(Stdio::null()).spawn().unwrap();
    std::fs::write(dir.join(".kite/pid"), other.id().to_string()).unwrap();
    Command::new("sh").args(["-c", &plan.stop_stale(&program)]).status().unwrap();
    assert!(alive(&other.id().to_string()), "an unrelated process was stopped");
    let _ = other.kill();
    let _ = other.wait();
    let _ = session.kill();
    let _ = session.wait();
    let _ = std::fs::remove_dir_all(&base);
}
