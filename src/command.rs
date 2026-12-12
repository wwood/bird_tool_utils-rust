use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStderr};
use std::thread::JoinHandle;

pub fn finish_command_safely(
    mut process: std::process::Child,
    process_name: &str,
) -> std::process::Child {
    let es = process.wait().expect(&format!(
        "Failed to glean exitstatus from failing {} process",
        process_name
    ));
    debug!("Process {} finished", process_name);
    if !es.success() {
        error!("Error when running {} process. Exitstatus was : {:?}", process_name, es);
        let mut err = String::new();
        process
            .stderr
            .expect(&format!(
                "Failed to grab stderr from failed {} process",
                process_name
            ))
            .read_to_string(&mut err)
            .expect("Failed to read stderr into string");
        error!("The STDERR was: {:?}", err);
        let mut out = String::new();
        process
            .stdout
            .expect(&format!(
                "Failed to grab stdout from failed {} process",
                process_name
            ))
            .read_to_string(&mut out)
            .expect("Failed to read stdout into string");
        error!("The STDOUT was: {:?}", out);
        error!("Cannot continue after {} failed.", process_name);
        std::process::exit(1);
    }
    return process;
}

/// Maximum number of trailing STDERR lines kept for reporting if a process fails.
const STDERR_TAIL_LINES: usize = 100;

/// Drains a child process's STDERR on a background thread.
///
/// A child writing to a piped STDERR blocks once the OS pipe buffer (64 KiB on Linux) fills.
/// If the parent is meanwhile blocked reading the child's STDOUT, neither can progress and
/// both hang indefinitely (e.g. https://github.com/wwood/galah/issues/64). Start a drainer
/// immediately after spawning, before reading STDOUT, then finish with
/// `finish_command_safely_with_drainer`. Each line is logged at debug level, and the last
/// `STDERR_TAIL_LINES` lines are kept for the error message if the process fails.
pub struct StderrDrainer {
    handle: JoinHandle<VecDeque<String>>,
}

impl StderrDrainer {
    /// Take the STDERR pipe of `process` and start draining it. Panics if STDERR was not piped.
    pub fn start(process: &mut Child, process_name: &str) -> StderrDrainer {
        let stderr = process
            .stderr
            .take()
            .unwrap_or_else(|| panic!("STDERR of {} process was not piped", process_name));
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

    /// Wait for STDERR to close, returning its last lines (at most `STDERR_TAIL_LINES`).
    pub fn finish(self) -> Vec<String> {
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

/// Wait for `process` to exit, exiting with an error (including the tail of STDERR and any
/// unread STDOUT) if it failed. Equivalent to `finish_command_safely` for processes whose
/// STDERR is drained by a `StderrDrainer`.
pub fn finish_command_safely_with_drainer(
    mut process: Child,
    stderr_drainer: StderrDrainer,
    process_name: &str,
) {
    let es = process
        .wait()
        .unwrap_or_else(|_| panic!("Failed to glean exitstatus from {} process", process_name));
    let stderr_tail = stderr_drainer.finish();
    debug!("Process {} finished", process_name);
    if !es.success() {
        error!(
            "Error when running {} process. Exitstatus was : {:?}",
            process_name, es
        );
        error!(
            "The last {} lines of STDERR were:\n{}",
            stderr_tail.len(),
            stderr_tail.join("\n")
        );
        if let Some(mut stdout) = process.stdout.take() {
            let mut out = String::new();
            if stdout.read_to_string(&mut out).is_ok() {
                error!("The STDOUT was: {:?}", out);
            }
        }
        error!("Cannot continue after {} failed.", process_name);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    // Writes far more than a pipe buffer to STDERR before writing to STDOUT. Without
    // concurrent draining, reading STDOUT to completion would deadlock.
    #[test]
    fn test_large_stderr_does_not_deadlock() {
        let mut process = Command::new("sh")
            .arg("-c")
            .arg("i=0; while [ $i -lt 20000 ]; do echo \"stderr line $i\" >&2; i=$((i+1)); done; echo stdout_done")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let drainer = StderrDrainer::start(&mut process, "sh");
        let mut out = String::new();
        process
            .stdout
            .as_mut()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "stdout_done\n");

        process.wait().unwrap();
        let tail = drainer.finish();
        assert_eq!(tail.len(), STDERR_TAIL_LINES);
        assert_eq!(tail.first().unwrap(), "stderr line 19900");
        assert_eq!(tail.last().unwrap(), "stderr line 19999");
    }

    #[test]
    fn test_finish_successful_command_with_drainer() {
        let mut process = Command::new("sh")
            .arg("-c")
            .arg("echo err >&2; echo out")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let drainer = StderrDrainer::start(&mut process, "sh");
        let mut out = String::new();
        process
            .stdout
            .as_mut()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "out\n");
        finish_command_safely_with_drainer(process, drainer, "sh");
    }
}
