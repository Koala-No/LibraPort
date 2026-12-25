use crate::codec::{Lines, agent};
#[cfg(windows)]
use anyhow::bail;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
};
#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::*,
        System::{Diagnostics::ToolHelp::*, JobObjects::*, Threading::*},
    };
    pub struct Owned(isize);
    impl Owned {
        pub fn new(h: HANDLE) -> Result<Self> {
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                bail!(std::io::Error::last_os_error())
            }
            Ok(Self(h as isize))
        }
        pub fn raw(&self) -> HANDLE {
            self.0 as HANDLE
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.raw());
            }
        }
    }
    // The primary thread stays suspended until the process belongs to the kill-on-close job.
    pub fn attach(child: &tokio::process::Child) -> Result<Owned> {
        unsafe {
            let job = Owned::new(CreateJobObjectW(null_mut(), null_mut()))?;
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            ensure!(
                SetInformationJobObject(
                    job.raw(),
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    size_of_val(&limits) as u32
                ) != 0,
                "job limits"
            );
            ensure!(
                AssignProcessToJobObject(job.raw(), child.raw_handle().context("missing process")?)
                    != 0,
                "job assignment"
            );
            let id = child.id().context("no pid")?;
            let snap = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0))?;
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = size_of_val(&entry) as u32;
            let mut ok = Thread32First(snap.raw(), &mut entry);
            while ok != 0 {
                if entry.th32OwnerProcessID == id {
                    let thread =
                        Owned::new(OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID))?;
                    ensure!(ResumeThread(thread.raw()) != u32::MAX, "resume failed");
                    return Ok(job);
                }
                ok = Thread32Next(snap.raw(), &mut entry);
            }
            bail!("no main thread")
        }
    }
    pub fn prepare(cmd: &mut Command) {
        cmd.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
    }
}
#[cfg(unix)]
mod platform {
    use super::*;
    pub struct Group(i32);
    impl Drop for Group {
        fn drop(&mut self) {
            unsafe {
                libc::killpg(self.0, libc::SIGKILL);
            }
        }
    }
    pub fn prepare(cmd: &mut Command) {
        cmd.process_group(0);
    }
    pub fn attach(child: &tokio::process::Child) -> Result<Group> {
        Ok(Group(child.id().context("missing pid")?.try_into()?))
    }
}
pub fn locate(tool: &str, path: &str) -> Result<PathBuf> {
    if tool == "mock" {
        return Ok(std::env::current_exe()?);
    }
    ensure!(
        matches!(tool, "codex" | "claude" | "gemini"),
        "unknown tool"
    );
    let paths = std::env::var_os("PATH").context("PATH")?;
    let file = if path.is_empty() {
        std::env::split_paths(&paths)
            .filter(|p| p.is_absolute())
            .flat_map(|dir| {
                if cfg!(windows) {
                    vec!["exe", "ps1", "cmd"]
                        .into_iter()
                        .map(|ext| dir.join(format!("{tool}.{ext}")))
                        .collect()
                } else {
                    vec![dir.join(tool)]
                }
            })
            .find(|p| p.is_file())
            .context("missing CLI")?
    } else {
        PathBuf::from(path)
    };
    ensure!(
        file.is_absolute()
            && file.is_file()
            && file
                .file_stem()
                .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(tool)),
        "invalid executable"
    );
    Ok(file)
}
#[cfg(unix)]
fn command(file: &Path) -> Result<Command> {
    Ok(Command::new(file))
}
#[cfg(windows)]
fn command(file: &Path) -> Result<Command> {
    let mut cmd = match file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "exe" => Command::new(file),
        "ps1" => {
            let mut c = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
            c.args(["-NoProfile", "-NonInteractive", "-File"]).arg(file);
            c
        }
        "cmd" => {
            ensure!(
                !file
                    .to_string_lossy()
                    .contains(['%', '!', '&', '^', '|', '<', '>']),
                "unsafe cmd path"
            );
            let mut c = Command::new(r"C:\Windows\System32\cmd.exe");
            c.args(["/d", "/v:off", "/c"]).arg(file);
            c
        }
        _ => bail!("unsupported CLI"),
    };
    cmd.env_remove("LIBRAPORT_TOKEN");
    Ok(cmd)
}
async fn drain(
    mut pipe: impl AsyncRead + Unpin,
    mut emit: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let mut lines = Lines::default();
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            ensure!(lines.complete(), "truncated CLI");
            return Ok(());
        }
        for line in lines.feed(&buf[..n])? {
            emit(&line)?;
        }
    }
}
async fn run(
    mut cmd: Command,
    dir: &Path,
    input: &str,
    limit: Duration,
    emit: impl FnMut(&str) -> Result<()>,
) -> Result<bool> {
    tokio::time::timeout(limit, async {
        platform::prepare(&mut cmd);
        cmd.env_remove("LIBRAPORT_MASTER_KEY")
            .env_remove("LIBRAPORT_ADMIN_TOKEN");
        let mut child = cmd
            .current_dir(dir)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let _job = platform::attach(&child)?;
        let mut stdin = child.stdin.take().context("stdin")?;
        let out = child.stdout.take().context("stdout")?;
        let err = child.stderr.take().context("stderr")?;
        let (status, _, _, _) = tokio::try_join!(
            async { Ok::<_, anyhow::Error>(child.wait().await?) },
            async move {
                if !input.is_empty() {
                    stdin.write_all(input.as_bytes()).await?;
                }
                drop(stdin);
                Ok(())
            },
            drain(out, emit),
            drain(err, |_| Ok(()))
        )?;
        Ok(status.success())
    })
    .await?
}
pub async fn probe(tool: &str, path: &str) -> Result<String> {
    let file = locate(tool, path)?;
    let mut cmd = command(&file)?;
    cmd.arg("--version");
    ensure!(
        run(
            cmd,
            &std::env::temp_dir(),
            "",
            Duration::from_secs(10),
            |_| Ok(())
        )
        .await?,
        "CLI probe failed"
    );
    Ok(file.display().to_string())
}
pub async fn diff(dir: &Path) -> Result<String> {
    let mut summary = String::new();
    for args in [
        vec!["status", "--porcelain", "-uall"],
        vec!["diff", "--no-ext-diff", "--no-textconv", "HEAD"],
    ] {
        let mut c = Command::new(if cfg!(windows) { "git.exe" } else { "git" });
        c.args(args);
        ensure!(
            run(c, dir, "", Duration::from_secs(12), |line| {
                summary.push_str(line);
                summary.push('\n');
                Ok(())
            })
            .await?,
            "git workspace required"
        );
    }
    Ok(summary)
}
pub async fn execute(
    config: &Value,
    dir: &Path,
    input: &str,
    write: bool,
    session: &str,
    mut emit: impl FnMut(Value) -> Result<()>,
) -> Result<String> {
    let tool = config["model"].as_str().context("CLI")?;
    let file = locate(tool, config["url"].as_str().unwrap_or_default())?;
    let mut c = command(&file)?;
    ensure!(
        session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "bad session"
    );
    match tool {
        "mock" => {
            c.arg("mock-worker");
        }
        "codex" => {
            c.args([
                "exec",
                "--json",
                "--sandbox",
                if write {
                    "workspace-write"
                } else {
                    "read-only"
                },
            ]);
            if !session.is_empty() {
                c.args(["resume", session]);
            }
            c.arg("-");
        }
        "gemini" => {
            c.args([
                "--output-format",
                "stream-json",
                "--approval-mode",
                if write { "auto_edit" } else { "plan" },
                "-p",
                "Read-stdin",
            ]);
            if !session.is_empty() {
                c.args(["--resume", session]);
            }
        }
        _ => {
            c.args([
                "-p",
                "--verbose",
                "--output-format",
                "stream-json",
                "--permission-mode",
                if write { "acceptEdits" } else { "plan" },
            ]);
            if !write {
                c.args(["--tools", "Read,Grep,Glob"]);
            }
            if !session.is_empty() {
                c.args(["--resume", session]);
            }
        }
    }
    let before = if write { None } else { Some(diff(dir).await?) };
    let mut answer = String::new();
    let mut failures = 0;
    let mut signatures = std::collections::HashSet::new();
    let result = run(c, dir, input, Duration::from_secs(600), |line| {
        let Ok(event) = agent(line) else {
            return Ok(());
        };
        let text = event["text"].as_str().unwrap_or_default();
        if event["failed"] == true {
            failures += 1;
            let signature = crate::codec::clip(text.trim(), 512);
            if !signature.is_empty() && !signatures.insert(signature.to_owned()) {
                failures = 2;
            }
        } else if event["command"] == true {
            failures = 0;
        }

        if event["kind"] == "result" && !text.is_empty() {
            answer.clear();
        }
        if event["command"] != true {
            answer.push_str(text);
        }
        emit(event)?;
        ensure!(failures < 2, "repeated failure");
        Ok(())
    })
    .await;
    if let Some(old) = before {
        ensure!(diff(dir).await? == old, "read-only violation");
    }
    ensure!(result? && !answer.is_empty(), "CLI failed");
    Ok(answer)
}
#[cfg(all(test, windows))]
mod tests {
    use super::platform::Owned;
    use super::*;
    use windows_sys::Win32::{Foundation::*, System::Threading::*};
    #[tokio::test]
    async fn mock_tree_cancel() -> Result<()> {
        for cancel in [true, false] {
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile","-Command",r"$p=Start-Process powershell.exe -ArgumentList '-NoProfile -Command Start-Sleep 60' -PassThru; Write-Output $p.Id; Start-Sleep 60"]);
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            let task = tokio::spawn(async move {
                run(
                    cmd,
                    &std::env::temp_dir(),
                    "",
                    Duration::from_secs(4),
                    |line| {
                        tx.try_send(line.parse::<u32>()?)?;
                        Ok(())
                    },
                )
                .await
            });
            let pid = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await?
                .context("missing pid")?;
            let grandchild = Owned::new(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) })?;
            if cancel {
                task.abort();
                assert!(task.await.is_err_and(|e| e.is_cancelled()));
            } else {
                assert!(
                    task.await?
                        .is_err_and(|e| e.is::<tokio::time::error::Elapsed>())
                );
            }
            assert_eq!(
                unsafe { WaitForSingleObject(grandchild.raw(), 2000) },
                WAIT_OBJECT_0
            );
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn mock_tree_cancel() -> Result<()> {
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::timeout;
    let exe = std::env::current_exe()?;
    let args = ["--exact", "host::mock_tree_cancel", "--nocapture"];
    // Re-enter this test as a worker and its grandchild, with no shell or vendor CLI.
    if let Ok(address) = std::env::var("LIBRAPORT_TEST_TREE_ADDR") {
        if std::env::var_os("LIBRAPORT_TEST_LEAF").is_some() {
            let _socket = TcpStream::connect(address).await?;
            tokio::time::sleep(Duration::from_secs(15)).await;
        } else {
            Command::new(exe)
                .args(args)
                .env("LIBRAPORT_TEST_LEAF", "1")
                .status()
                .await?;
        }
        return Ok(());
    }
    for cancel in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut cmd = Command::new(&exe);
        cmd.args(args).env(
            "LIBRAPORT_TEST_TREE_ADDR",
            listener.local_addr()?.to_string(),
        );
        let task = tokio::spawn(async move {
            run(
                cmd,
                &std::env::temp_dir(),
                "",
                Duration::from_secs(3),
                |_| Ok(()),
            )
            .await
        });
        let (mut leaf, _) = timeout(Duration::from_secs(3), listener.accept()).await??;
        if cancel {
            task.abort();
            assert!(task.await.is_err_and(|e| e.is_cancelled()));
        } else {
            assert!(
                task.await?
                    .is_err_and(|e| e.is::<tokio::time::error::Elapsed>())
            );
        }
        // Only the grandchild holds this socket. EOF confirms it exited with the parent.
        assert_eq!(
            timeout(Duration::from_secs(2), leaf.read(&mut [0])).await??,
            0
        );
    }
    Ok(())
}

// Git patches must retain whitespace, including the last byte before each LF.
pub async fn git(dir: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut cmd = Command::new(if cfg!(windows) { "git.exe" } else { "git" });
        platform::prepare(&mut cmd);
        for var in [
            "LIBRAPORT_MASTER_KEY",
            "LIBRAPORT_ADMIN_TOKEN",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
        ] {
            cmd.env_remove(var);
        }
        let mut child = cmd
            .args([
                "-c",
                "core.hooksPath=",
                "-c",
                "core.fsmonitor=false",
                "--no-pager",
            ])
            .args(args)
            .current_dir(dir)
            .kill_on_drop(true)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let _job = platform::attach(&child)?;
        let mut stdin = child.stdin.take().context("git stdin")?;
        let mut stdout = child
            .stdout
            .take()
            .context("git stdout")?
            .take(crate::codec::TOTAL as u64 + 1);
        let mut bytes = vec![];
        let (status, _, _) = tokio::try_join!(
            async { Ok::<_, anyhow::Error>(child.wait().await?) },
            async move {
                stdin.write_all(input).await?;
                drop(stdin);
                Ok(())
            },
            async {
                let n = stdout.read_to_end(&mut bytes).await?;
                ensure!(n <= crate::codec::TOTAL, "patch limit");
                Ok(())
            }
        )?;
        ensure!(status.success(), "git operation failed");
        Ok(bytes)
    })
    .await?
}
