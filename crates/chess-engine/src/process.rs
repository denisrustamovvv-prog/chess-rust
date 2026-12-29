//! Child-process management for an external UCI engine.
//!
//! [`EngineProcess`] spawns the engine with piped stdin/stdout/stderr. Dedicated
//! reader threads continuously drain stdout and stderr, so the engine can never
//! block on a full pipe and the caller can never deadlock by writing a command
//! before reading output. Reading supports timeouts, shutdown sends `quit` and
//! escalates to `kill` after a grace period, and `Drop` always cleans up the
//! child process.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::config::EngineConfig;
use crate::error::{EngineError, Result};
use crate::uci::UciCommand;

/// Number of stderr lines kept for diagnostics.
const STDERR_TAIL_LINES: usize = 32;
/// Sleep interval while polling a child process for exit.
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(5);
/// Maximum time to wait for the OS to reap a killed process.
const KILL_REAP_TIMEOUT: Duration = Duration::from_secs(5);

/// How a child engine process was terminated by [`EngineProcess::shutdown`].
#[derive(Clone, Debug)]
pub enum ShutdownOutcome {
    /// The engine exited on its own after `quit` (or was already exited).
    Exited(ExitStatus),
    /// The engine ignored `quit` for the whole grace period and was killed.
    Killed,
}

/// Handle to a running UCI engine child process.
pub struct EngineProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_rx: Receiver<String>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    shutdown_outcome: Option<ShutdownOutcome>,
    // Reader threads are detached on drop; the handles are kept only so they
    // can be joined if needed in the future.
    _stdout_thread: Option<JoinHandle<()>>,
    _stderr_thread: Option<JoinHandle<()>>,
}

impl EngineProcess {
    /// Starts the engine configured in `config`.
    pub fn spawn(config: &EngineConfig) -> Result<Self> {
        config.validate()?;
        let command = Command::new(&config.binary_path);
        Self::spawn_command(command)
    }

    /// Starts an engine from a prepared [`Command`].
    ///
    /// Standard streams are forced to pipes. Useful for passing extra
    /// arguments to the engine and for tests with fake engines.
    pub fn spawn_command(mut command: Command) -> Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let program = PathBuf::from(command.get_program());
        let mut child = command.spawn().map_err(|source| EngineError::Spawn {
            path: program,
            source,
        })?;

        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(EngineError::Io {
                context: "capture engine standard streams".to_owned(),
                source: io::Error::other("piped stdio was not available"),
            });
        };

        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LINES)));
        let stdout_thread = match spawn_stdout_reader(stdout) {
            Ok((rx, handle)) => (rx, handle),
            Err(source) => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                return Err(EngineError::Io {
                    context: "spawn engine stdout reader thread".to_owned(),
                    source,
                });
            }
        };
        let stderr_thread = match spawn_stderr_reader(stderr, Arc::clone(&stderr_tail)) {
            Ok(handle) => handle,
            Err(source) => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                return Err(EngineError::Io {
                    context: "spawn engine stderr reader thread".to_owned(),
                    source,
                });
            }
        };

        let (stdout_rx, stdout_handle) = stdout_thread;
        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout_rx,
            stderr_tail,
            shutdown_outcome: None,
            _stdout_thread: Some(stdout_handle),
            _stderr_thread: Some(stderr_thread),
        })
    }

    /// Operating-system process identifier of the engine.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Serializes `command` and sends it followed by a newline.
    pub fn send_command(&mut self, command: &UciCommand) -> Result<()> {
        self.send_line(&command.to_string())
    }

    /// Sends one line to the engine's stdin and flushes it.
    pub fn send_line(&mut self, line: &str) -> Result<()> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Err(EngineError::InvalidUci(
                "cannot send an empty line to the engine".to_owned(),
            ));
        }
        if line.contains(['\n', '\r']) {
            return Err(EngineError::InvalidUci(
                "engine command must be a single line".to_owned(),
            ));
        }

        match self.write_line_raw(trimmed) {
            Ok(()) => Ok(()),
            Err(source) if is_pipe_closed(&source) => Err(self.exited_error()),
            Err(source) => Err(EngineError::Io {
                context: "write to engine stdin".to_owned(),
                source,
            }),
        }
    }

    /// Sends the UCI `stop` command.
    pub fn stop(&mut self) -> Result<()> {
        self.send_command(&UciCommand::Stop)
    }

    /// Waits up to `timeout` for one non-empty stdout line.
    ///
    /// Returns `Ok(None)` if no line arrived in time and
    /// [`EngineError::Exited`] if stdout was closed (the engine exited).
    pub fn recv_line(&mut self, timeout: Duration) -> Result<Option<String>> {
        match self.stdout_rx.recv_timeout(timeout) {
            Ok(line) => Ok(Some(line)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(self.exited_error()),
        }
    }

    /// Last lines written by the engine to stderr (bounded, oldest first).
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr_tail
            .lock()
            .map(|tail| tail.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Returns `true` while the child process is running.
    pub fn is_running(&mut self) -> bool {
        if self.shutdown_outcome.is_some() {
            return false;
        }
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Politely stops the engine: sends `quit`, closes stdin, and waits up to
    /// `quit_timeout` for the process to exit.
    ///
    /// If the engine does not exit in time it is killed and reaped, and
    /// [`ShutdownOutcome::Killed`] is returned. Calling `shutdown` repeatedly
    /// returns the original outcome.
    pub fn shutdown(&mut self, quit_timeout: Duration) -> Result<ShutdownOutcome> {
        if let Some(outcome) = &self.shutdown_outcome {
            return Ok(outcome.clone());
        }

        match self.child.try_wait() {
            Ok(Some(status)) => {
                return Ok(self.finish_shutdown(ShutdownOutcome::Exited(status)));
            }
            Ok(None) => {}
            Err(source) => {
                return Err(EngineError::Io {
                    context: "poll engine process".to_owned(),
                    source,
                });
            }
        }

        // Ignore write errors: the engine may already be closing its stdin.
        let _ = self.write_line_raw("quit");
        self.close_stdin();

        if let Some(status) = self.wait_for_exit(quit_timeout)? {
            tracing::debug!(pid = self.pid(), %status, "engine process exited after quit");
            return Ok(self.finish_shutdown(ShutdownOutcome::Exited(status)));
        }

        tracing::warn!(
            pid = self.pid(),
            timeout_ms = quit_timeout.as_millis() as u64,
            "engine did not exit after 'quit'; killing process"
        );
        self.kill_and_reap()?;
        Ok(self.finish_shutdown(ShutdownOutcome::Killed))
    }

    /// Kills the engine process immediately and reaps it.
    ///
    /// Does nothing if the process has already been shut down or exited.
    pub fn kill(&mut self) -> Result<()> {
        if self.shutdown_outcome.is_some() {
            return Ok(());
        }
        self.close_stdin();

        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.shutdown_outcome = Some(ShutdownOutcome::Exited(status));
                return Ok(());
            }
            Ok(None) => {}
            Err(source) => {
                return Err(EngineError::Io {
                    context: "poll engine process".to_owned(),
                    source,
                });
            }
        }

        self.kill_and_reap()?;
        self.shutdown_outcome = Some(ShutdownOutcome::Killed);
        tracing::debug!(pid = self.pid(), "engine process killed");
        Ok(())
    }

    fn write_line_raw(&mut self, line: &str) -> io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "engine stdin is closed",
            ));
        };
        stdin.write_all(line.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()
    }

    fn close_stdin(&mut self) {
        // Dropping ChildStdin closes the pipe and signals EOF to the engine.
        self.stdin.take();
    }

    fn finish_shutdown(&mut self, outcome: ShutdownOutcome) -> ShutdownOutcome {
        self.close_stdin();
        self.shutdown_outcome = Some(outcome.clone());
        outcome
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> Result<Option<ExitStatus>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(Some(status)),
                Ok(None) => {}
                Err(source) => {
                    return Err(EngineError::Io {
                        context: "poll engine process".to_owned(),
                        source,
                    });
                }
            }

            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            thread::sleep((deadline - now).min(EXIT_POLL_INTERVAL));
        }
    }

    fn kill_and_reap(&mut self) -> Result<()> {
        match self.child.kill() {
            Ok(()) => {}
            Err(source)
                if matches!(
                    source.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::NotFound
                ) =>
            {
                // The process already exited between the poll and the kill.
            }
            Err(source) => {
                return Err(EngineError::Io {
                    context: "kill engine process".to_owned(),
                    source,
                });
            }
        }

        if self.wait_for_exit(KILL_REAP_TIMEOUT)?.is_none() {
            return Err(EngineError::Timeout(format!(
                "engine process did not exit within {KILL_REAP_TIMEOUT:?} after being killed"
            )));
        }
        Ok(())
    }

    fn exited_error(&mut self) -> EngineError {
        let status_text = match self.child.try_wait() {
            Ok(Some(status)) => format!("engine process exited with {status}"),
            Ok(None) => "engine closed its output unexpectedly".to_owned(),
            Err(error) => format!("engine process is unavailable: {error}"),
        };

        let tail = self.stderr_tail();
        if tail.is_empty() {
            EngineError::Exited(status_text)
        } else {
            let start = tail.len().saturating_sub(5);
            EngineError::Exited(format!(
                "{status_text}; stderr: {}",
                tail[start..].join(" | ")
            ))
        }
    }
}

impl Drop for EngineProcess {
    fn drop(&mut self) {
        self.close_stdin();
        if self.shutdown_outcome.is_none()
            && let Ok(None) = self.child.try_wait()
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn is_pipe_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::NotConnected
    )
}

fn spawn_stdout_reader(stdout: ChildStdout) -> io::Result<(Receiver<String>, JoinHandle<()>)> {
    let (tx, rx) = mpsc::channel();
    let handle = thread::Builder::new()
        .name("chess-engine-stdout".to_owned())
        .spawn(move || {
            read_lines(stdout, |line| {
                let _ = tx.send(line);
            });
        })?;
    Ok((rx, handle))
}

fn spawn_stderr_reader(
    stderr: ChildStderr,
    tail: Arc<Mutex<VecDeque<String>>>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("chess-engine-stderr".to_owned())
        .spawn(move || {
            read_lines(stderr, move |line| {
                if let Ok(mut tail) = tail.lock() {
                    if tail.len() == STDERR_TAIL_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
            });
        })
}

fn read_lines<R: io::Read, F: FnMut(String)>(stream: R, mut on_line: F) {
    let mut reader = BufReader::new(stream);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buffer);
                let line = text.trim_end_matches(['\r', '\n']).to_owned();
                if !line.trim().is_empty() {
                    on_line(line);
                }
            }
        }
    }
}
