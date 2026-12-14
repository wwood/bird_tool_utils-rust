use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::ops::{Deref, DerefMut};
use std::process::{Child, ChildStderr, Command};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Maximum number of trailing STDERR lines kept for reporting if a process fails.
const STDERR_TAIL_LINES: usize = 200;

/// Maximum number of bytes kept from each STDERR line; the rest of the line is discarded.
const STDERR_MAX_LINE_BYTES: usize = 1000;

/// How long to wait, after a failed process exits, for the end of its STDERR before reporting.
const STDERR_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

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
///
/// Only the direct child is waited for. A background descendant that inherited the child's
/// STDERR can keep the pipe open after the child exits, so on success the STDERR reader is
/// left to finish on its own, and on failure it is given at most `STDERR_CLOSE_TIMEOUT` to
/// reach the end of STDERR before reporting what has been read so far.
pub fn finish_command_safely(process: SpawnedProcess, process_name: &str) -> Child {
    let SpawnedProcess {
        mut child,
        stderr_drainer,
    } = process;
    let es = child
        .wait()
        .unwrap_or_else(|_| panic!("Failed to glean exitstatus from {} process", process_name));
    debug!("Process {} finished", process_name);
    if !es.success() {
        error!(
            "Error when running {} process. Exitstatus was : {:?}",
            process_name, es
        );
        if let Some(drainer) = stderr_drainer {
            let tail = drainer.tail(STDERR_CLOSE_TIMEOUT);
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

/// Background thread reading a child's STDERR, keeping its last `STDERR_TAIL_LINES` lines,
/// each truncated to `STDERR_MAX_LINE_BYTES`.
struct StderrDrainer {
    tail: Arc<Mutex<VecDeque<String>>>,
    // Disconnects when the reader thread finishes, i.e. at the end of STDERR.
    finished: Receiver<()>,
}

impl StderrDrainer {
    fn start(stderr: ChildStderr, process_name: &str) -> StderrDrainer {
        let tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LINES)));
        let (finished_tx, finished) = channel::<()>();
        let thread_tail = Arc::clone(&tail);
        let name = process_name.to_string();
        std::thread::Builder::new()
            .name(format!("{}-stderr", name))
            .spawn(move || {
                let _finished_tx = finished_tx;
                drain(stderr, &name, &thread_tail);
            })
            .unwrap_or_else(|e| {
                panic!(
                    "Failed to start STDERR reader thread for {}: {}",
                    process_name, e
                )
            });
        StderrDrainer { tail, finished }
    }

    /// Wait up to `timeout` for the end of STDERR, then return the last lines read so far.
    fn tail(self, timeout: Duration) -> Vec<String> {
        if let Err(RecvTimeoutError::Timeout) = self.finished.recv_timeout(timeout) {
            warn!(
                "STDERR still open {:?} after process exit, possibly held by a background process",
                timeout
            );
        }
        lock_tail(&self.tail).iter().cloned().collect()
    }
}

fn lock_tail(tail: &Mutex<VecDeque<String>>) -> MutexGuard<'_, VecDeque<String>> {
    tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn drain(stderr: ChildStderr, process_name: &str, tail: &Mutex<VecDeque<String>>) {
    let mut reader = BufReader::new(stderr);
    let mut line: Vec<u8> = Vec::new();
    let mut truncated = false;
    loop {
        let buf = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                warn!("Failed to read STDERR of {} process: {}", process_name, e);
                break;
            }
        };
        if buf.is_empty() {
            break;
        }
        let (chunk, consumed, end_of_line) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..i], i + 1, true),
            None => (buf, buf.len(), false),
        };
        // Only keep the start of very long lines, so memory stays bounded however STDERR is
        // written (e.g. progress bars using carriage returns and no newlines).
        let room = STDERR_MAX_LINE_BYTES.saturating_sub(line.len());
        if chunk.len() > room {
            line.extend_from_slice(&chunk[..room]);
            truncated = true;
        } else {
            line.extend_from_slice(chunk);
        }
        reader.consume(consumed);
        if end_of_line {
            push_line(tail, &mut line, &mut truncated, process_name);
        }
    }
    if !line.is_empty() {
        push_line(tail, &mut line, &mut truncated, process_name);
    }
}

fn push_line(
    tail: &Mutex<VecDeque<String>>,
    line: &mut Vec<u8>,
    truncated: &mut bool,
    process_name: &str,
) {
    let mut text = String::from_utf8_lossy(line).trim_end().to_string();
    if *truncated {
        text.push_str(" ... [line truncated]");
    }
    debug!("{} STDERR: {}", process_name, text);
    let mut tail = lock_tail(tail);
    if tail.len() == STDERR_TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(text);
    line.clear();
    *truncated = false;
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
        let tail = process
            .stderr_drainer
            .take()
            .unwrap()
            .tail(Duration::from_secs(10));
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

    // A single line far longer than the cap, with no trailing newline, followed by a normal
    // line. Memory use stays bounded and both are reported.
    #[test]
    fn test_long_lines_are_truncated() {
        let mut process = spawn_command(
            &mut sh("head -c 100000 /dev/zero | tr '\\0' a >&2; echo >&2; printf 'last' >&2"),
            "sh",
        );
        process.wait().unwrap();
        let tail = process
            .stderr_drainer
            .take()
            .unwrap()
            .tail(Duration::from_secs(10));
        assert_eq!(tail.len(), 2);
        assert_eq!(
            tail[0],
            format!("{} ... [line truncated]", "a".repeat(STDERR_MAX_LINE_BYTES))
        );
        assert_eq!(tail[1], "last");
    }

    // A background descendant inheriting STDERR keeps the pipe open after the child exits.
    // finish_command_safely should return once the child itself has exited.
    #[test]
    fn test_finish_does_not_wait_for_descendant_holding_stderr() {
        let process = spawn_command(&mut sh("sleep 20 >/dev/null & echo started >&2"), "sh");
        let start = std::time::Instant::now();
        finish_command_safely(process, "sh");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn test_tail_times_out_when_descendant_holds_stderr() {
        let mut process = spawn_command(
            &mut sh("echo before >&2; sleep 20 >/dev/null & exit 1"),
            "sh",
        );
        process.wait().unwrap();
        let start = std::time::Instant::now();
        let tail = process
            .stderr_drainer
            .take()
            .unwrap()
            .tail(Duration::from_millis(500));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(tail, vec!["before".to_string()]);
    }
}
