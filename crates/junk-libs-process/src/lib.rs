//! Bounded native tool execution with cooperative cancellation and child cleanup.
use std::{
    io::{self, Read},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

struct OwnedChild(Child, bool);
impl OwnedChild {
    /// Whether the tool has exited. On Unix the exited process is left
    /// unreaped, so its process group id can't be reused before the group is
    /// killed in `drop`.
    fn exited(&mut self) -> io::Result<bool> {
        #[cfg(unix)]
        {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.0.id() as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(unsafe { info.si_pid() } != 0)
        }
        #[cfg(not(unix))]
        {
            Ok(self.0.try_wait()?.is_some())
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.1 {
            return; // Already reaped by run(); its group id may be reused.
        }
        #[cfg(unix)]
        unsafe {
            // run() starts a new process group owned by this invocation. The
            // leader is not reaped yet, so the group id still belongs to it.
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn read_bounded(reader: impl Read, maximum: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(io::Error::other("tool output exceeded its limit"));
    }
    Ok(bytes)
}

fn join_reader(reader: thread::ScopedJoinHandle<'_, io::Result<Vec<u8>>>) -> io::Result<Vec<u8>> {
    reader
        .join()
        .map_err(|_| io::Error::other("tool output reader panicked"))?
}

pub fn run(
    command: &mut Command,
    timeout: Duration,
    stdout_limit: usize,
    stderr_limit: usize,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<Output> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = OwnedChild(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
        false,
    );
    let stdout = child
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing tool stdout"))?;
    let stderr = child
        .0
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing tool stderr"))?;
    let started = Instant::now();
    thread::scope(|scope| {
        // Drop inside the scope before its reader threads are joined on error.
        let mut child = child;
        let mut out = Some(scope.spawn(move || read_bounded(stdout, stdout_limit)));
        let mut err = Some(scope.spawn(move || read_bounded(stderr, stderr_limit)));
        let mut stdout = None;
        let mut stderr = None;
        let mut checked = None::<Instant>;
        loop {
            // Cancellation checks may hit a database; a few per second is enough.
            if checked.is_none_or(|at| at.elapsed() >= Duration::from_millis(250)) {
                checkpoint()?;
                checked = Some(Instant::now());
            }
            if out.as_ref().is_some_and(|reader| reader.is_finished()) {
                stdout = Some(join_reader(out.take().unwrap())?);
            }
            if err.as_ref().is_some_and(|reader| reader.is_finished()) {
                stderr = Some(join_reader(err.take().unwrap())?);
            }
            if child.exited()? {
                break;
            }
            if started.elapsed() >= timeout {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "tool timed out"));
            }
            thread::sleep(Duration::from_millis(10));
        }
        // Kill any descendants first so they can't keep the output pipes open,
        // then reap the tool itself.
        #[cfg(unix)]
        unsafe {
            libc::kill(-(child.0.id() as i32), libc::SIGKILL);
        }
        let status = child.0.wait()?;
        child.1 = true;
        Ok(Output {
            status,
            stdout: match out {
                Some(reader) => join_reader(reader)?,
                None => stdout.unwrap(),
            },
            stderr: match err {
                Some(reader) => join_reader(reader)?,
                None => stderr.unwrap(),
            },
        })
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn output_limits_and_timeouts_fail_instead_of_truncating_success() {
        assert!(
            run(
                Command::new("sh").args(["-c", "printf abcdef"]),
                Duration::from_secs(2),
                3,
                1024,
                &mut || Ok(())
            )
            .is_err()
        );
        let failure = run(
            Command::new("sh").args(["-c", "sleep 10"]),
            Duration::from_millis(30),
            1024,
            1024,
            &mut || Ok(()),
        )
        .err()
        .unwrap();
        assert_eq!(failure.kind(), io::ErrorKind::TimedOut);
    }
    #[test]
    fn an_output_limit_terminates_a_tool_that_keeps_running() {
        let error = run(
            Command::new("sh").args(["-c", "printf abcdef; sleep 30"]),
            Duration::from_secs(3),
            3,
            1024,
            &mut || Ok(()),
        )
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Other);
    }
    #[test]
    fn cancellation_reaps_children_and_closes_their_inherited_pipes() {
        let start = Instant::now();
        let result = run(
            Command::new("sh").args(["-c", "sleep 30 & wait"]),
            Duration::from_secs(40),
            1024,
            1024,
            &mut || {
                if start.elapsed() > Duration::from_millis(30) {
                    Err(io::Error::new(io::ErrorKind::Interrupted, "cancel"))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::Interrupted);
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
