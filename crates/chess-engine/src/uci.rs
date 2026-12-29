//! UCI command and response parsing/serialization.
//!
//! Commands are represented by [`UciCommand`] and rendered to the exact line
//! sent to an engine (without a trailing newline). Engine output lines are
//! parsed into [`UciResponse`]. Unknown engine output lines are preserved as
//! [`UciResponse::Unknown`] so unexpected chatter never breaks the protocol
//! stream; malformed known responses return [`EngineError::InvalidUci`].

use std::fmt;
use std::str::FromStr;

use crate::error::{EngineError, Result};

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::InvalidUci(message.into())
}

/// Checks that `token` is a syntactically valid UCI move (`e2e4`, `e7e8q`).
///
/// The check is purely syntactic: square ranges, promotion piece, and
/// distinct origin/destination squares are verified without a board.
pub fn is_uci_move_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.len() != 4 && bytes.len() != 5 {
        return false;
    }

    let valid_square =
        |file: u8, rank: u8| (b'a'..=b'h').contains(&file) && (b'1'..=b'8').contains(&rank);
    if !valid_square(bytes[0], bytes[1]) || !valid_square(bytes[2], bytes[3]) {
        return false;
    }

    if bytes.len() == 5 && !matches!(bytes[4], b'q' | b'r' | b'b' | b'n') {
        return false;
    }

    !(bytes[0] == bytes[2] && bytes[1] == bytes[3])
}

/// Starting position specification for `position`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PositionSetup {
    /// The standard initial position (`position startpos`).
    StartPos,
    /// A FEN string (`position fen <fen>`).
    Fen(String),
}

impl fmt::Display for PositionSetup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PositionSetup::StartPos => f.write_str("startpos"),
            PositionSetup::Fen(fen) => write!(f, "fen {fen}"),
        }
    }
}

/// Parameters of the `go` command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GoParams {
    /// Restrict search to these root moves.
    pub searchmoves: Vec<String>,
    /// Search in pondering mode.
    pub ponder: bool,
    /// White time left in milliseconds.
    pub wtime: Option<u64>,
    /// Black time left in milliseconds.
    pub btime: Option<u64>,
    /// White increment per move in milliseconds.
    pub winc: Option<u64>,
    /// Black increment per move in milliseconds.
    pub binc: Option<u64>,
    /// Moves until the next time control.
    pub movestogo: Option<u32>,
    /// Search depth limit.
    pub depth: Option<u32>,
    /// Search node limit.
    pub nodes: Option<u64>,
    /// Search for mate in this many moves.
    pub mate: Option<u32>,
    /// Search exactly this many milliseconds.
    pub movetime: Option<u64>,
    /// Search until `stop`.
    pub infinite: bool,
}

impl GoParams {
    /// Creates parameters for a fixed-time search.
    pub fn movetime(milliseconds: u64) -> Self {
        Self {
            movetime: Some(milliseconds),
            ..Self::default()
        }
    }

    /// Creates parameters for a fixed-depth search.
    pub fn depth(depth: u32) -> Self {
        Self {
            depth: Some(depth),
            ..Self::default()
        }
    }

    /// Creates parameters for an infinite search (run until `stop`).
    pub fn infinite() -> Self {
        Self {
            infinite: true,
            ..Self::default()
        }
    }

    /// Sets clock values (milliseconds) in a builder style.
    pub fn with_clock(mut self, wtime: u64, btime: u64, winc: u64, binc: u64) -> Self {
        self.wtime = Some(wtime);
        self.btime = Some(btime);
        self.winc = Some(winc);
        self.binc = Some(binc);
        self
    }
}

impl fmt::Display for GoParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("go")?;
        if !self.searchmoves.is_empty() {
            f.write_str(" searchmoves")?;
            for search_move in &self.searchmoves {
                write!(f, " {search_move}")?;
            }
        }
        if self.ponder {
            f.write_str(" ponder")?;
        }
        if let Some(value) = self.wtime {
            write!(f, " wtime {value}")?;
        }
        if let Some(value) = self.btime {
            write!(f, " btime {value}")?;
        }
        if let Some(value) = self.winc {
            write!(f, " winc {value}")?;
        }
        if let Some(value) = self.binc {
            write!(f, " binc {value}")?;
        }
        if let Some(value) = self.movestogo {
            write!(f, " movestogo {value}")?;
        }
        if let Some(value) = self.depth {
            write!(f, " depth {value}")?;
        }
        if let Some(value) = self.nodes {
            write!(f, " nodes {value}")?;
        }
        if let Some(value) = self.mate {
            write!(f, " mate {value}")?;
        }
        if let Some(value) = self.movetime {
            write!(f, " movetime {value}")?;
        }
        if self.infinite {
            f.write_str(" infinite")?;
        }
        Ok(())
    }
}

/// Commands sent from the application to a UCI engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UciCommand {
    /// `uci`
    Uci,
    /// `isready`
    IsReady,
    /// `ucinewgame`
    UciNewGame,
    /// `setoption name <name> [value <value>]`
    SetOption { name: String, value: Option<String> },
    /// `position startpos|fen <fen> [moves <moves...>]`
    Position {
        setup: PositionSetup,
        moves: Vec<String>,
    },
    /// `go ...`
    Go(GoParams),
    /// `stop`
    Stop,
    /// `ponderhit`
    PonderHit,
    /// `quit`
    Quit,
    /// `debug on|off`
    Debug(bool),
}

impl UciCommand {
    /// Parses a single UCI command line.
    pub fn parse(line: &str) -> Result<Self> {
        let line = line.trim();
        if line.contains(['\n', '\r']) {
            return Err(invalid("UCI command must be a single line"));
        }
        if line.is_empty() {
            return Err(invalid("UCI command is empty"));
        }

        let tokens: Vec<&str> = line.split_whitespace().collect();
        let head = tokens[0];
        let rest = &tokens[1..];

        match head {
            "uci" => no_extra_args(rest, "uci", UciCommand::Uci),
            "isready" => no_extra_args(rest, "isready", UciCommand::IsReady),
            "ucinewgame" => no_extra_args(rest, "ucinewgame", UciCommand::UciNewGame),
            "stop" => no_extra_args(rest, "stop", UciCommand::Stop),
            "ponderhit" => no_extra_args(rest, "ponderhit", UciCommand::PonderHit),
            "quit" => no_extra_args(rest, "quit", UciCommand::Quit),
            "debug" => match rest {
                ["on"] => Ok(UciCommand::Debug(true)),
                ["off"] => Ok(UciCommand::Debug(false)),
                _ => Err(invalid("'debug' expects 'on' or 'off'")),
            },
            "setoption" => parse_setoption(rest),
            "position" => parse_position(rest),
            "go" => parse_go(rest),
            other => Err(invalid(format!("unknown UCI command '{other}'"))),
        }
    }
}

impl fmt::Display for UciCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UciCommand::Uci => f.write_str("uci"),
            UciCommand::IsReady => f.write_str("isready"),
            UciCommand::UciNewGame => f.write_str("ucinewgame"),
            UciCommand::SetOption { name, value } => match value {
                Some(value) => write!(f, "setoption name {name} value {value}"),
                None => write!(f, "setoption name {name}"),
            },
            UciCommand::Position { setup, moves } => {
                write!(f, "position {setup}")?;
                if !moves.is_empty() {
                    f.write_str(" moves")?;
                    for chess_move in moves {
                        write!(f, " {chess_move}")?;
                    }
                }
                Ok(())
            }
            UciCommand::Go(params) => write!(f, "{params}"),
            UciCommand::Stop => f.write_str("stop"),
            UciCommand::PonderHit => f.write_str("ponderhit"),
            UciCommand::Quit => f.write_str("quit"),
            UciCommand::Debug(on) => write!(f, "debug {}", if *on { "on" } else { "off" }),
        }
    }
}

impl FromStr for UciCommand {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

fn no_extra_args<T>(rest: &[&str], name: &str, value: T) -> Result<T> {
    if rest.is_empty() {
        Ok(value)
    } else {
        Err(invalid(format!("unexpected arguments after '{name}'")))
    }
}

fn parse_setoption(tokens: &[&str]) -> Result<UciCommand> {
    if tokens.first() != Some(&"name") {
        return Err(invalid("'setoption' must start with 'name'"));
    }

    let value_pos = tokens.iter().position(|&token| token == "value");
    let name_end = value_pos.unwrap_or(tokens.len());
    let name_tokens = &tokens[1..name_end];
    if name_tokens.is_empty() {
        return Err(invalid("'setoption' requires an option name"));
    }

    let value = match value_pos {
        Some(pos) => {
            let value_tokens = &tokens[pos + 1..];
            if value_tokens.is_empty() {
                return Err(invalid("'setoption' has 'value' without a value"));
            }
            Some(value_tokens.join(" "))
        }
        None => None,
    };

    Ok(UciCommand::SetOption {
        name: name_tokens.join(" "),
        value,
    })
}

fn parse_position(tokens: &[&str]) -> Result<UciCommand> {
    let (setup, rest) = match tokens.first().copied() {
        Some("startpos") => (PositionSetup::StartPos, &tokens[1..]),
        Some("fen") => {
            let moves_pos = tokens
                .iter()
                .position(|&token| token == "moves")
                .unwrap_or(tokens.len());
            let fen_tokens = &tokens[1..moves_pos];
            if fen_tokens.is_empty() {
                return Err(invalid("'position fen' requires a FEN string"));
            }
            if fen_tokens.len() != 6 {
                return Err(invalid(format!(
                    "'position fen' requires 6 FEN fields, found {}",
                    fen_tokens.len()
                )));
            }
            (
                PositionSetup::Fen(fen_tokens.join(" ")),
                &tokens[moves_pos..],
            )
        }
        _ => {
            return Err(invalid("'position' expects 'startpos' or 'fen <fen>'"));
        }
    };

    let moves = if rest.is_empty() {
        Vec::new()
    } else if rest[0] == "moves" {
        parse_move_list(&rest[1..])?
    } else {
        return Err(invalid(format!(
            "unexpected token '{}' in 'position'",
            rest[0]
        )));
    };

    Ok(UciCommand::Position { setup, moves })
}

fn parse_move_list(tokens: &[&str]) -> Result<Vec<String>> {
    let mut moves = Vec::with_capacity(tokens.len());
    for &token in tokens {
        if !is_uci_move_token(token) {
            return Err(invalid(format!("invalid UCI move '{token}'")));
        }
        moves.push(token.to_owned());
    }
    Ok(moves)
}

fn is_go_keyword(token: &str) -> bool {
    matches!(
        token,
        "searchmoves"
            | "ponder"
            | "wtime"
            | "btime"
            | "winc"
            | "binc"
            | "movestogo"
            | "depth"
            | "nodes"
            | "mate"
            | "movetime"
            | "infinite"
    )
}

fn parse_go(tokens: &[&str]) -> Result<UciCommand> {
    let mut params = GoParams::default();
    let mut index = 0;

    while index < tokens.len() {
        match tokens[index] {
            "searchmoves" => {
                index += 1;
                let start = index;
                while index < tokens.len() && !is_go_keyword(tokens[index]) {
                    let token = tokens[index];
                    if !is_uci_move_token(token) {
                        return Err(invalid(format!(
                            "invalid move '{token}' in 'go searchmoves'"
                        )));
                    }
                    params.searchmoves.push(token.to_owned());
                    index += 1;
                }
                if index == start {
                    return Err(invalid("'go searchmoves' requires at least one move"));
                }
            }
            "ponder" => {
                params.ponder = true;
                index += 1;
            }
            "infinite" => {
                params.infinite = true;
                index += 1;
            }
            "wtime" => params.wtime = Some(take_u64(tokens, &mut index, "wtime")?),
            "btime" => params.btime = Some(take_u64(tokens, &mut index, "btime")?),
            "winc" => params.winc = Some(take_u64(tokens, &mut index, "winc")?),
            "binc" => params.binc = Some(take_u64(tokens, &mut index, "binc")?),
            "movestogo" => params.movestogo = Some(take_u32(tokens, &mut index, "movestogo")?),
            "depth" => params.depth = Some(take_u32(tokens, &mut index, "depth")?),
            "nodes" => params.nodes = Some(take_u64(tokens, &mut index, "nodes")?),
            "mate" => params.mate = Some(take_u32(tokens, &mut index, "mate")?),
            "movetime" => params.movetime = Some(take_u64(tokens, &mut index, "movetime")?),
            other => {
                return Err(invalid(format!("unexpected token '{other}' in 'go'")));
            }
        }
    }

    Ok(UciCommand::Go(params))
}

fn take_u64(tokens: &[&str], index: &mut usize, field: &str) -> Result<u64> {
    let Some(raw) = tokens.get(*index + 1) else {
        return Err(invalid(format!("missing value for '{field}'")));
    };
    let value = raw.parse::<u64>().map_err(|_| {
        invalid(format!(
            "invalid non-negative integer '{raw}' for '{field}'"
        ))
    })?;
    *index += 2;
    Ok(value)
}

fn take_u32(tokens: &[&str], index: &mut usize, field: &str) -> Result<u32> {
    let value = take_u64(tokens, index, field)?;
    u32::try_from(value)
        .map_err(|_| invalid(format!("value {value} for '{field}' is out of range")))
}

fn take_i32(tokens: &[&str], index: &mut usize, field: &str) -> Result<i32> {
    let Some(raw) = tokens.get(*index + 1) else {
        return Err(invalid(format!("missing value for '{field}'")));
    };
    let value = raw
        .parse::<i32>()
        .map_err(|_| invalid(format!("invalid integer '{raw}' for '{field}'")))?;
    *index += 2;
    Ok(value)
}

/// Bound qualifier for an engine score.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ScoreBound {
    /// The real score is at least the reported value.
    Lower,
    /// The real score is at most the reported value.
    Upper,
}

/// Engine evaluation from an `info` line.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Score {
    /// Evaluation in centipawns from the side to move's perspective.
    Centipawns {
        value: i32,
        bound: Option<ScoreBound>,
    },
    /// Mate distance in moves (positive: side to move mates).
    Mate {
        moves: i32,
        bound: Option<ScoreBound>,
    },
}

impl fmt::Display for ScoreBound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ScoreBound::Lower => "lowerbound",
            ScoreBound::Upper => "upperbound",
        })
    }
}

impl fmt::Display for Score {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Score::Centipawns { value, bound } => {
                write!(f, "cp {value}")?;
                if let Some(bound) = bound {
                    write!(f, " {bound}")?;
                }
            }
            Score::Mate { moves, bound } => {
                write!(f, "mate {moves}")?;
                if let Some(bound) = bound {
                    write!(f, " {bound}")?;
                }
            }
        }
        Ok(())
    }
}

/// Parsed `info` response line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub depth: Option<u32>,
    pub seldepth: Option<u32>,
    pub time_ms: Option<u64>,
    pub nodes: Option<u64>,
    pub multipv: Option<u32>,
    pub score: Option<Score>,
    pub pv: Vec<String>,
    pub string: Option<String>,
}

impl fmt::Display for Info {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("info")?;
        if let Some(value) = self.depth {
            write!(f, " depth {value}")?;
        }
        if let Some(value) = self.seldepth {
            write!(f, " seldepth {value}")?;
        }
        if let Some(value) = self.time_ms {
            write!(f, " time {value}")?;
        }
        if let Some(value) = self.nodes {
            write!(f, " nodes {value}")?;
        }
        if let Some(value) = self.multipv {
            write!(f, " multipv {value}")?;
        }
        if let Some(score) = self.score {
            write!(f, " score {score}")?;
        }
        if !self.pv.is_empty() {
            f.write_str(" pv")?;
            for chess_move in &self.pv {
                write!(f, " {chess_move}")?;
            }
        }
        if let Some(text) = &self.string {
            write!(f, " string {text}")?;
        }
        Ok(())
    }
}

/// `bestmove` response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BestMove {
    /// Best move in UCI notation; `None` for `(none)` or `0000`.
    pub best_move: Option<String>,
    /// Optional ponder move.
    pub ponder: Option<String>,
}

impl fmt::Display for BestMove {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bestmove ")?;
        f.write_str(self.best_move.as_deref().unwrap_or("(none)"))?;
        if let Some(ponder) = &self.ponder {
            write!(f, " ponder {ponder}")?;
        }
        Ok(())
    }
}

/// Kind of a UCI engine option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UciOptionKind {
    Check,
    Spin,
    Combo,
    Button,
    String,
    Unknown(String),
}

impl fmt::Display for UciOptionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UciOptionKind::Check => f.write_str("check"),
            UciOptionKind::Spin => f.write_str("spin"),
            UciOptionKind::Combo => f.write_str("combo"),
            UciOptionKind::Button => f.write_str("button"),
            UciOptionKind::String => f.write_str("string"),
            UciOptionKind::Unknown(other) => f.write_str(other),
        }
    }
}

/// Engine option advertised in response to `uci`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UciOption {
    pub name: String,
    pub kind: UciOptionKind,
    pub default: Option<String>,
    pub min: Option<i32>,
    pub max: Option<i32>,
    pub vars: Vec<String>,
}

impl fmt::Display for UciOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "option name {} type {}", self.name, self.kind)?;
        if let Some(default) = &self.default {
            write!(f, " default {default}")?;
        }
        if let Some(min) = self.min {
            write!(f, " min {min}")?;
        }
        if let Some(max) = self.max {
            write!(f, " max {max}")?;
        }
        for var in &self.vars {
            write!(f, " var {var}")?;
        }
        Ok(())
    }
}

/// Parsed line of engine output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UciResponse {
    /// `id name <name>`
    IdName(String),
    /// `id author <author>`
    IdAuthor(String),
    /// `uciok`
    UciOk,
    /// `readyok`
    ReadyOk,
    /// `option name ...`
    Option(UciOption),
    /// `info ...`
    Info(Info),
    /// `bestmove ...`
    BestMove(BestMove),
    /// Unrecognized engine output, preserved verbatim (trimmed).
    Unknown(String),
}

impl UciResponse {
    /// Parses a single engine output line.
    pub fn parse(line: &str) -> Result<Self> {
        let line = line.trim();
        if line.contains(['\n', '\r']) {
            return Err(invalid("UCI response must be a single line"));
        }
        if line.is_empty() {
            return Err(invalid("UCI response is empty"));
        }

        let tokens: Vec<&str> = line.split_whitespace().collect();
        let head = tokens[0];
        let rest = &tokens[1..];

        match head {
            "uciok" => no_extra_args(rest, "uciok", UciResponse::UciOk),
            "readyok" => no_extra_args(rest, "readyok", UciResponse::ReadyOk),
            "id" => parse_id(rest),
            "option" => parse_option(rest).map(UciResponse::Option),
            "info" => parse_info(rest).map(UciResponse::Info),
            "bestmove" => parse_bestmove(rest).map(UciResponse::BestMove),
            _ => Ok(UciResponse::Unknown(line.to_owned())),
        }
    }
}

impl fmt::Display for UciResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UciResponse::IdName(name) => write!(f, "id name {name}"),
            UciResponse::IdAuthor(author) => write!(f, "id author {author}"),
            UciResponse::UciOk => f.write_str("uciok"),
            UciResponse::ReadyOk => f.write_str("readyok"),
            UciResponse::Option(option) => write!(f, "{option}"),
            UciResponse::Info(info) => write!(f, "{info}"),
            UciResponse::BestMove(best) => write!(f, "{best}"),
            UciResponse::Unknown(line) => f.write_str(line),
        }
    }
}

impl FromStr for UciResponse {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

fn parse_id(tokens: &[&str]) -> Result<UciResponse> {
    let Some((&kind, value_tokens)) = tokens.split_first() else {
        return Err(invalid("'id' response requires 'name' or 'author'"));
    };
    let value = value_tokens.join(" ");
    if value.is_empty() {
        return Err(invalid(format!("'id {kind}' requires a value")));
    }

    match kind {
        "name" => Ok(UciResponse::IdName(value)),
        "author" => Ok(UciResponse::IdAuthor(value)),
        other => Err(invalid(format!("unknown 'id' field '{other}'"))),
    }
}

fn parse_option(tokens: &[&str]) -> Result<UciOption> {
    if tokens.first() != Some(&"name") {
        return Err(invalid("'option' must start with 'name'"));
    }
    let Some(type_pos) = tokens.iter().position(|&token| token == "type") else {
        return Err(invalid("'option' is missing 'type'"));
    };
    let name = tokens[1..type_pos].join(" ");
    if name.is_empty() {
        return Err(invalid("'option' requires a name"));
    }
    let Some(&kind_token) = tokens.get(type_pos + 1) else {
        return Err(invalid("'option' is missing a type value"));
    };

    let kind = match kind_token {
        "check" => UciOptionKind::Check,
        "spin" => UciOptionKind::Spin,
        "combo" => UciOptionKind::Combo,
        "button" => UciOptionKind::Button,
        "string" => UciOptionKind::String,
        other => UciOptionKind::Unknown(other.to_owned()),
    };

    let mut option = UciOption {
        name,
        kind,
        default: None,
        min: None,
        max: None,
        vars: Vec::new(),
    };

    let mut index = type_pos + 2;
    while index < tokens.len() {
        match tokens[index] {
            "default" => {
                index += 1;
                let start = index;
                while index < tokens.len()
                    && !matches!(tokens[index], "default" | "min" | "max" | "var")
                {
                    index += 1;
                }
                if index == start {
                    return Err(invalid("'option default' requires a value"));
                }
                option.default = Some(tokens[start..index].join(" "));
            }
            "min" => {
                let value = take_i32(tokens, &mut index, "min")?;
                option.min = Some(value);
            }
            "max" => {
                let value = take_i32(tokens, &mut index, "max")?;
                option.max = Some(value);
            }
            "var" => {
                let Some(&value) = tokens.get(index + 1) else {
                    return Err(invalid("'option var' requires a value"));
                };
                option.vars.push(value.to_owned());
                index += 2;
            }
            other => {
                return Err(invalid(format!("unexpected token '{other}' in 'option'")));
            }
        }
    }

    Ok(option)
}

fn parse_info(tokens: &[&str]) -> Result<Info> {
    let mut info = Info::default();
    let mut index = 0;

    while index < tokens.len() {
        match tokens[index] {
            "string" => {
                let text = tokens[index + 1..].join(" ");
                if text.is_empty() {
                    return Err(invalid("'info string' requires text"));
                }
                info.string = Some(text);
                break;
            }
            "pv" => {
                let pv_tokens = &tokens[index + 1..];
                if pv_tokens.is_empty() {
                    return Err(invalid("'info pv' requires at least one move"));
                }
                for &token in pv_tokens {
                    if !is_uci_move_token(token) {
                        return Err(invalid(format!("invalid move '{token}' in 'info pv'")));
                    }
                    info.pv.push(token.to_owned());
                }
                break;
            }
            "depth" => info.depth = Some(take_u32(tokens, &mut index, "depth")?),
            "seldepth" => info.seldepth = Some(take_u32(tokens, &mut index, "seldepth")?),
            "time" => info.time_ms = Some(take_u64(tokens, &mut index, "time")?),
            "nodes" => info.nodes = Some(take_u64(tokens, &mut index, "nodes")?),
            "multipv" => {
                let value = take_u32(tokens, &mut index, "multipv")?;
                if value == 0 {
                    return Err(invalid("'multipv' must be at least 1"));
                }
                info.multipv = Some(value);
            }
            "score" => {
                let Some(&kind) = tokens.get(index + 1) else {
                    return Err(invalid("'score' requires 'cp' or 'mate'"));
                };
                if kind != "cp" && kind != "mate" {
                    return Err(invalid(format!("unknown score type '{kind}'")));
                }
                let mut value_index = index + 1;
                let value = take_i32(tokens, &mut value_index, "score")?;
                let bound = match tokens.get(value_index).copied() {
                    Some("lowerbound") => {
                        value_index += 1;
                        Some(ScoreBound::Lower)
                    }
                    Some("upperbound") => {
                        value_index += 1;
                        Some(ScoreBound::Upper)
                    }
                    _ => None,
                };
                info.score = Some(if kind == "cp" {
                    Score::Centipawns { value, bound }
                } else {
                    Score::Mate {
                        moves: value,
                        bound,
                    }
                });
                index = value_index;
            }
            _ => index += 1,
        }
    }

    Ok(info)
}

fn parse_bestmove(tokens: &[&str]) -> Result<BestMove> {
    let Some(&first) = tokens.first() else {
        return Err(invalid("'bestmove' requires a move"));
    };

    let best_move = match first {
        "(none)" | "0000" => None,
        token if is_uci_move_token(token) => Some(token.to_owned()),
        other => return Err(invalid(format!("invalid bestmove '{other}'"))),
    };

    let ponder = match &tokens[1..] {
        [] => None,
        ["ponder", ponder_move] if is_uci_move_token(ponder_move) => {
            Some((*ponder_move).to_owned())
        }
        ["ponder", other] => {
            return Err(invalid(format!("invalid ponder move '{other}'")));
        }
        _ => return Err(invalid("unexpected tokens after 'bestmove'")),
    };

    Ok(BestMove { best_move, ponder })
}
