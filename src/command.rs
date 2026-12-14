use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::ops::{Deref, DerefMut};
use std::process::{Child, ChildStderr, Command};
use std::thread::JoinHandle;

/// Maximum number of trailing STDERR lines kept for reporting if a process fails.
const STDERR_TAIL_LINES: usize = 200;

/// A spawned child process whose piped STDERR (if any) is drained on a background thread.
///
/// A child writing to a piped STDERR blocks once the OS pipe buffer (64 KiB on Linux) fills.
/// If the parent is meanwhile blocked reading the child's STDOUT, neither can progress and
/// both hang indefinitely (e.g. https://github.com/wwood/galah/issues/64). Draining STDERR
/// from the moment the process is spawned avoids this. Each STDERR line is logged at debug
/// level, and the last `STDERR_TAIL_LINES` lines are reported by `finish_command_safely` if
/// the process fails.
///
/// Dereferences to the underlying `Child`, so e.g. `process.stdout` can be used as before.
/// Its `stderr` is always `None`, since STDERR is owned by the drainer.
pub struct SpawnedProcess {
    child: Child,
    stderr_drainer: Option<StderrDrainer>,
}

impl SpawnedProcess {
    /// Wrap an already-spawned child, immediately starting to drain its STDERR if it was piped.
    /// Call this straight after spawning, before reading the child's STDOUT.
    pub fn new(mut child: Child, process_name: &str) -> SpawnedProcess {
        let stderr_drainer = child
            .stderr
            .take()
            .map(|stderr| StderrDrainer::start(stderr, process_name));
        SpawnedProcess {
            child,
            stderr_drainer,
        }
    }
}

impl Deref for SpawnedProcess {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl DerefMut for SpawnedProcess {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

/// Spawn `cmd`, draining its STDERR in the background if it is piped. Panics if the process
/// cannot be spawned.
pub fn spawn_command(cmd: &mut Command, process_name: &str) -> SpawnedProcess {
    let child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("Failed to spawn {}: {}", process_name, e));
    SpawnedProcess::new(child, process_name)
}

/// Wait for `process` to exit. If it failed, log the exit status, the last
/// `STDERR_TAIL_LINES` lines of STDERR and any unread STDOUT (each only if piped), then exit.
/// Returns the finished `Child`.
pub fn finish_command_safely(process: SpawnedProcess, process_name: &str) -> Child {
    let SpawnedProcess {
        mut child,
        stderr_drainer,
    } = process;
    let es = child
        .wait()
        .unwrap_or_else(|_| panic!("Failed to glean exitstatus from {} process", process_name));
    let stderr_tail = stderr_drainer.map(StderrDrainer::finish);
    debug!("Process {} finished", process_name);
    if !es.success() {
        error!(
            "Error when running {} process. Exitstatus was : {:?}",
            process_name, es
        );
        if let Some(tail) = stderr_tail {
            error!(
                "The last {} lines of STDERR were:\n{}",
                tail.len(),
                tail.join("\n")
            );
        }
        if let Some(mut stdout) = child.stdout.take() {
            let mut out = String::new();
            if stdout.read_to_string(&mut out).is_ok() {
                error!("The STDOUT was: {:?}", out);
            }
        }
        error!("Cannot continue after {} failed.", process_name);
        std::process::exit(1);
    }
    child
}

/// Background thread reading a child's STDERR, keeping its last `STDERR_TAIL_LINES` lines.
struct StderrDrainer {
    handle: JoinHandle<VecDeque<String>>,
}

impl StderrDrainer {
    fn start(stderr: ChildStderr, process_name: &str) -> StderrDrainer {
        let name = process_name.to_string();
        let handle = std::thread::Builder::new()
            .name(format!("{}-stderr", name))
            .spawn(move || drain(stderr, &name))
            .unwrap_or_else(|e| {
                panic!(
                    "Failed to start STDERR reader thread for {}: {}",
                    process_name, e
                )
            });
        StderrDrainer { handle }
    }

    /// Wait for STDERR to close, returning its last lines.
    fn finish(self) -> Vec<String> {
        self.handle
            .join()
            .expect("STDERR reader thread panicked")
            .into_iter()
            .collect()
    }
}

fn drain(stderr: ChildStderr, process_name: &str) -> VecDeque<String> {
    let mut tail = VecDeque::with_capacity(STDERR_TAIL_LINES);
    let mut reader = BufReader::new(stderr);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf).trim_end().to_string();
                debug!("{} STDERR: {}", process_name, line);
                if tail.len() == STDERR_TAIL_LINES {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
            Err(e) => {
                warn!("Failed to read STDERR of {} process: {}", process_name, e);
                break;
            }
        }
    }
    tail
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(script)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    // Writes far more than a pipe buffer to STDERR before writing to STDOUT. Without
    // concurrent draining, reading STDOUT to completion would deadlock.
    #[test]
    fn test_large_stderr_does_not_deadlock() {
        let mut process = spawn_command(
            &mut sh("i=0; while [ $i -lt 20000 ]; do echo \"stderr line $i\" >&2; i=$((i+1)); done; echo stdout_done"),
            "sh",
        );
        assert!(process.stderr.is_none());
        let mut out = String::new();
        process
            .stdout
            .as_mut()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "stdout_done\n");

        process.wait().unwrap();
        let tail = process.stderr_drainer.take().unwrap().finish();
        assert_eq!(tail.len(), STDERR_TAIL_LINES);
        assert_eq!(tail.first().unwrap(), "stderr line 19800");
        assert_eq!(tail.last().unwrap(), "stderr line 19999");
    }

    #[test]
    fn test_finish_successful_command() {
        let mut process = spawn_command(&mut sh("echo err >&2; echo out"), "sh");
        let mut out = String::new();
        process
            .stdout
            .as_mut()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "out\n");
        let mut child = finish_command_safely(process, "sh");
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn test_finish_successful_command_without_pipes() {
        let process = spawn_command(Command::new("true").stdout(Stdio::null()), "true");
        finish_command_safely(process, "true");
    }
}
