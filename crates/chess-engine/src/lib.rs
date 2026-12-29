pub mod config;
pub mod error;
pub mod process;
pub mod search;
pub mod uci;

#[cfg(test)]
mod tests;

pub use config::{
    DEFAULT_MOVE_TIME_MS, DifficultyProfile, EngineConfig, MAX_MOVE_TIME_MS, MIN_MOVE_TIME_MS,
    ProfileParams,
};
pub use error::{EngineError, Result};
pub use process::{EngineProcess, ShutdownOutcome};
pub use search::{CancelToken, Engine, EngineInfo, SearchOutcome, SearchRequest, SearchResult};
pub use uci::{
    BestMove, GoParams, Info, PositionSetup, Score, ScoreBound, UciCommand, UciOption,
    UciOptionKind, UciResponse, is_uci_move_token,
};
