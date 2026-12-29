//! Background worker that owns the Stockfish process.
//!
//! Starting and searching a UCI engine is blocking work, so it runs on a
//! dedicated thread. The GUI thread sends commands over an `mpsc` channel and
//! polls [`EngineEvent`]s once per frame.

use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use chess_engine::{
    CancelToken, DifficultyProfile, Engine, EngineConfig, EngineError, SearchOutcome,
    SearchRequest, SearchResult,
};

/// Identifies the game session a search belongs to; stale events are ignored.
pub type Generation = u64;

/// Events sent from the engine thread to the GUI.
#[derive(Debug)]
pub enum EngineEvent {
    /// The engine process started and completed the UCI handshake.
    Ready {
        /// Engine name reported via `id name`, if any.
        name: Option<String>,
    },
    /// The engine could not be started; the worker thread has exited.
    Unavailable {
        /// Human-readable reason (for example, binary not found).
        message: String,
    },
    /// A search finished and produced a result.
    SearchFinished {
        /// Game session the search was started for.
        generation: Generation,
        /// Raw search result; the caller must still validate `best_move`.
        result: SearchResult,
    },
    /// A search failed with an engine error.
    SearchFailed {
        /// Game session the search was started for.
        generation: Generation,
        /// Human-readable error description.
        message: String,
    },
    /// A search stopped because it was cancelled.
    Stopped {
        /// Game session the search was started for.
        generation: Generation,
    },
}

enum Command {
    NewGame,
    SetDifficulty(DifficultyProfile),
    Search {
        generation: Generation,
        request: Box<SearchRequest>,
        cancel: CancelToken,
    },
    Shutdown,
}

/// Handle to the engine thread. Dropping it cancels any search, asks the
/// engine to quit, and joins the thread.
pub struct EngineWorker {
    commands: Sender<Command>,
    events: Receiver<EngineEvent>,
    active_cancel: Mutex<Option<CancelToken>>,
    handle: Option<JoinHandle<()>>,
}

impl EngineWorker {
    /// Spawns the engine thread. The thread starts the binary configured in
    /// `config` and reports readiness or failure through [`EngineEvent`].
    pub fn spawn(config: EngineConfig) -> std::io::Result<Self> {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();

        let handle = thread::Builder::new()
            .name("chess-engine-worker".to_owned())
            .spawn(move || worker_main(config, command_rx, event_tx))?;

        Ok(Self {
            commands: command_tx,
            events: event_rx,
            active_cancel: Mutex::new(None),
            handle: Some(handle),
        })
    }

    /// Whether the engine thread is still running.
    pub fn is_alive(&self) -> bool {
        self.handle
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    }

    /// Tells the engine a new game has started (`ucinewgame`).
    pub fn new_game(&self) {
        let _ = self.commands.send(Command::NewGame);
    }

    /// Applies a difficulty profile to the running engine.
    pub fn set_difficulty(&self, profile: DifficultyProfile) {
        let _ = self.commands.send(Command::SetDifficulty(profile));
    }

    /// Cancels any search currently running on the engine thread.
    pub fn cancel(&self) {
        let mut active = self
            .active_cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cancel) = active.take() {
            cancel.cancel();
        }
    }

    /// Starts a search for `generation`.
    ///
    /// Each search receives its own [`CancelToken`], so cancelling an earlier
    /// search can never be undone by queueing a new one. Any previously active
    /// search token is cancelled first.
    ///
    /// Returns `false` if the worker thread has already exited.
    pub fn request_search(&mut self, generation: Generation, request: SearchRequest) -> bool {
        self.cancel();
        let cancel = CancelToken::new();
        if self
            .commands
            .send(Command::Search {
                generation,
                request: Box::new(request),
                cancel: cancel.clone(),
            })
            .is_err()
        {
            return false;
        }
        let mut active = self
            .active_cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *active = Some(cancel);
        true
    }

    /// Collects all engine events received since the last call.
    pub fn poll_events(&self) -> Vec<EngineEvent> {
        self.events.try_iter().collect()
    }
}

impl Drop for EngineWorker {
    fn drop(&mut self) {
        self.cancel();
        let _ = self.commands.send(Command::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn worker_main(config: EngineConfig, commands: Receiver<Command>, events: Sender<EngineEvent>) {
    let mut engine = match Engine::start(config) {
        Ok(engine) => engine,
        Err(error) => {
            tracing::warn!(%error, "failed to start chess engine");
            let _ = events.send(EngineEvent::Unavailable {
                message: error.to_string(),
            });
            return;
        }
    };

    tracing::info!(name = ?engine.info().name, "chess engine ready");
    if events
        .send(EngineEvent::Ready {
            name: engine.info().name.clone(),
        })
        .is_err()
    {
        let _ = engine.quit();
        return;
    }

    while let Ok(command) = commands.recv() {
        match command {
            Command::NewGame => {
                if let Err(error) = engine.new_game() {
                    if matches!(error, EngineError::Exited(_)) {
                        tracing::warn!(%error, "engine process exited on ucinewgame; stopping worker");
                        let _ = events.send(EngineEvent::Unavailable {
                            message: error.to_string(),
                        });
                        break;
                    }
                    tracing::warn!(%error, "engine rejected ucinewgame");
                }
            }
            Command::SetDifficulty(profile) => {
                if let Err(error) = engine.apply_profile(profile) {
                    if matches!(error, EngineError::Exited(_)) {
                        tracing::warn!(%error, "engine process exited while applying profile; stopping worker");
                        let _ = events.send(EngineEvent::Unavailable {
                            message: error.to_string(),
                        });
                        break;
                    }
                    tracing::warn!(%error, %profile, "engine rejected difficulty profile");
                }
            }
            Command::Search {
                generation,
                request,
                cancel,
            } => match engine.search(&request, &cancel) {
                Ok(result) if result.outcome == SearchOutcome::Completed => {
                    if events
                        .send(EngineEvent::SearchFinished { generation, result })
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(_) => {
                    if events.send(EngineEvent::Stopped { generation }).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let exited = matches!(error, EngineError::Exited(_));
                    if cancel.is_cancelled() {
                        if events.send(EngineEvent::Stopped { generation }).is_err() {
                            break;
                        }
                    } else {
                        tracing::warn!(%error, "engine search failed");
                        if events
                            .send(EngineEvent::SearchFailed {
                                generation,
                                message: error.to_string(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    if exited {
                        tracing::warn!("engine process exited during search; stopping worker");
                        break;
                    }
                }
            },
            Command::Shutdown => break,
        }
    }

    if let Err(error) = engine.quit() {
        tracing::debug!(%error, "engine shutdown reported an error");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn missing_binary_reports_unavailable() {
        let config = EngineConfig::new("definitely-not-an-installed-chess-engine-binary");
        let worker = EngineWorker::spawn(config).expect("thread should spawn");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut unavailable = None;
        while Instant::now() < deadline && unavailable.is_none() {
            for event in worker.poll_events() {
                if let EngineEvent::Unavailable { message } = event {
                    unavailable = Some(message);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }

        assert!(
            unavailable.is_some(),
            "spawning a non-existent engine must report EngineEvent::Unavailable"
        );
    }
}
