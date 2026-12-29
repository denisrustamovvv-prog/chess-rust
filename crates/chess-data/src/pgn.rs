//! Basic PGN import and export.
//!
//! Supported features: tag pairs (headers), SAN moves with move numbers,
//! nested comments and variations (skipped on import), NAGs, annotations
//! (`!`, `?`), castling written with `O` or `0`, FEN/SetUp headers, and game
//! results. Export writes the Seven Tag Roster, additional headers, numbered
//! SAN moves from [`Game`] history, and the result token.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use chess_core::{Color, Game};
use shakmaty::san::SanPlus;

use crate::error::{DataError, Result};
use crate::fen;

/// Canonical FEN of the standard initial position.
pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

const STANDARD_TAGS: [&str; 7] = ["Event", "Site", "Date", "Round", "White", "Black", "Result"];

/// Result of a PGN game.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum GameResult {
    WhiteWin,
    BlackWin,
    Draw,
    #[default]
    Unknown,
}

impl GameResult {
    /// PGN result token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WhiteWin => "1-0",
            Self::BlackWin => "0-1",
            Self::Draw => "1/2-1/2",
            Self::Unknown => "*",
        }
    }

    /// Parses a PGN result token.
    pub fn parse(token: &str) -> Result<Self> {
        match token.trim() {
            "1-0" => Ok(Self::WhiteWin),
            "0-1" => Ok(Self::BlackWin),
            "1/2-1/2" => Ok(Self::Draw),
            "*" => Ok(Self::Unknown),
            other => Err(DataError::InvalidPgn(format!(
                "invalid game result '{other}'"
            ))),
        }
    }
}

impl fmt::Display for GameResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for GameResult {
    type Err = DataError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// A parsed or constructed PGN game.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PgnGame {
    /// Tag pairs (headers), including `Result`.
    pub headers: BTreeMap<String, String>,
    /// Mainline moves in SAN.
    pub moves: Vec<String>,
    /// Game result.
    pub result: GameResult,
}

impl PgnGame {
    /// Builds a PGN game from a [`Game`] history.
    ///
    /// Adds `FEN`/`SetUp` headers when the game does not start from the
    /// standard initial position, and always sets the `Result` header.
    pub fn from_game(
        game: &Game,
        mut headers: BTreeMap<String, String>,
        result: GameResult,
    ) -> Self {
        let initial_fen = game.initial_position().to_fen();
        if initial_fen == START_FEN {
            headers.remove("SetUp");
            headers.remove("FEN");
        } else {
            headers.insert("SetUp".to_owned(), "1".to_owned());
            headers.insert("FEN".to_owned(), initial_fen);
        }
        headers.insert("Result".to_owned(), result.as_str().to_owned());

        let moves = game
            .history()
            .iter()
            .map(|entry| entry.san().to_owned())
            .collect();

        Self {
            headers,
            moves,
            result,
        }
    }

    /// Replays the PGN moves from the starting position and returns the game.
    ///
    /// If a `FEN` header is present, the game starts from that position.
    /// Moves are validated against the current position using SAN rules.
    pub fn to_game(&self) -> Result<Game> {
        let mut game = match self.headers.get("FEN") {
            Some(fen_text) => Game::from_position(fen::parse_fen(fen_text)?),
            None => {
                if self.headers.get("SetUp").is_some_and(|value| value == "1") {
                    return Err(DataError::InvalidPgn(
                        "header [SetUp \"1\"] requires a [FEN \"...\"] header".to_owned(),
                    ));
                }
                Game::new()
            }
        };

        for (index, token) in self.moves.iter().enumerate() {
            let ply = index + 1;
            let san: SanPlus = token.parse().map_err(|_| {
                DataError::InvalidPgn(format!("invalid SAN '{token}' at ply {ply}"))
            })?;
            let chess_move = san
                .san
                .to_move(game.position().as_chess())
                .map_err(|error| {
                    DataError::InvalidPgn(format!("illegal SAN '{token}' at ply {ply}: {error}"))
                })?;
            game.play(chess_move).map_err(|error| {
                DataError::InvalidPgn(format!("cannot apply '{token}' at ply {ply}: {error}"))
            })?;
        }

        Ok(game)
    }

    /// Serializes the game to PGN text.
    pub fn to_pgn(&self) -> String {
        let mut out = String::new();

        for tag in STANDARD_TAGS {
            let value = if tag == "Result" {
                self.result.as_str()
            } else {
                self.headers
                    .get(tag)
                    .map(String::as_str)
                    .unwrap_or(default_header(tag))
            };
            push_tag(&mut out, tag, value);
        }

        for (key, value) in &self.headers {
            if !STANDARD_TAGS.contains(&key.as_str()) && is_valid_tag_name(key) {
                push_tag(&mut out, key, value);
            }
        }

        out.push('\n');
        out.push_str(&self.format_movetext());
        out.push('\n');
        out
    }

    fn format_movetext(&self) -> String {
        let (start_turn, start_fullmove) = self.starting_turn_and_fullmove();
        let mut turn = start_turn;
        let mut fullmove = start_fullmove;
        let mut parts: Vec<String> = Vec::new();

        for san in &self.moves {
            match turn {
                Color::White => {
                    parts.push(format!("{fullmove}. {san}"));
                    turn = Color::Black;
                }
                Color::Black => {
                    if parts.is_empty() {
                        // Game starts with a Black move, e.g. from a FEN setup.
                        parts.push(format!("{fullmove}... {san}"));
                    } else {
                        parts.push(san.clone());
                    }
                    turn = Color::White;
                    fullmove = fullmove.saturating_add(1);
                }
            }
        }

        parts.push(self.result.as_str().to_owned());
        parts.join(" ")
    }

    fn starting_turn_and_fullmove(&self) -> (Color, u32) {
        let Some(fen_text) = self.headers.get("FEN") else {
            return (Color::White, 1);
        };

        match fen::parse_fen(fen_text) {
            Ok(position) => (position.turn(), position.fullmoves()),
            Err(_) => (Color::White, 1),
        }
    }
}

/// Parses PGN text, validates headers and moves, and returns a canonicalized
/// [`PgnGame`] (moves use canonical SAN, result header is synchronized).
pub fn parse_pgn(pgn: &str) -> Result<PgnGame> {
    let (mut headers, movetext_text) = parse_headers(pgn)?;
    let parsed_moves = parse_movetext(movetext_text)?;

    let header_result =
        match headers.get("Result") {
            Some(value) => Some(GameResult::parse(value).map_err(|_| {
                DataError::InvalidPgn(format!("invalid [Result \"{value}\"] header"))
            })?),
            None => None,
        };

    let result = match (header_result, parsed_moves.result) {
        (Some(header), Some(body)) if header != body => {
            return Err(DataError::InvalidPgn(format!(
                "result mismatch: header says '{}' but movetext says '{}'",
                header.as_str(),
                body.as_str()
            )));
        }
        (Some(header), _) => header,
        (None, Some(body)) => body,
        (None, None) => GameResult::Unknown,
    };

    headers.insert("Result".to_owned(), result.as_str().to_owned());

    let mut pgn_game = PgnGame {
        headers,
        moves: parsed_moves.moves,
        result,
    };

    // Validate the starting position and every move, then store canonical SAN.
    let game = pgn_game.to_game()?;
    pgn_game.moves = game
        .history()
        .iter()
        .map(|entry| entry.san().to_owned())
        .collect();

    Ok(pgn_game)
}

/// Exports a [`Game`] to PGN text.
pub fn export_pgn(game: &Game, headers: BTreeMap<String, String>, result: GameResult) -> String {
    PgnGame::from_game(game, headers, result).to_pgn()
}

fn parse_headers(pgn: &str) -> Result<(BTreeMap<String, String>, &str)> {
    let mut remaining = pgn.strip_prefix('\u{feff}').unwrap_or(pgn);
    let mut headers = BTreeMap::new();

    loop {
        remaining = remaining.trim_start();
        if !remaining.starts_with('[') {
            break;
        }

        let (key, value, consumed) = parse_tag_pair(remaining)?;
        if headers.insert(key.clone(), value).is_some() {
            return Err(DataError::InvalidPgn(format!(
                "duplicate PGN header '{key}'"
            )));
        }
        remaining = &remaining[consumed..];
    }

    Ok((headers, remaining))
}

fn parse_tag_pair(input: &str) -> Result<(String, String, usize)> {
    let bytes = input.as_bytes();
    let mut index = 1; // skip '['
    index = skip_whitespace(bytes, index);

    let key_start = index;
    while index < bytes.len()
        && !bytes[index].is_ascii_whitespace()
        && bytes[index] != b'"'
        && bytes[index] != b']'
    {
        index += 1;
    }
    let key = &input[key_start..index];
    if !is_valid_tag_name(key) {
        return Err(DataError::InvalidPgn(format!("invalid tag name '{key}'")));
    }

    index = skip_whitespace(bytes, index);
    if bytes.get(index) != Some(&b'"') {
        return Err(DataError::InvalidPgn(format!(
            "expected '\"' after tag '{key}'"
        )));
    }
    index += 1;

    let mut value = String::new();
    loop {
        let Some(ch) = input[index..].chars().next() else {
            return Err(DataError::InvalidPgn(format!(
                "unclosed value for tag '{key}'"
            )));
        };
        index += ch.len_utf8();

        match ch {
            '"' => break,
            '\\' => {
                let Some(escaped) = input[index..].chars().next() else {
                    return Err(DataError::InvalidPgn(format!(
                        "unclosed escape sequence in tag '{key}'"
                    )));
                };
                index += escaped.len_utf8();
                match escaped {
                    '"' | '\\' => value.push(escaped),
                    other => {
                        return Err(DataError::InvalidPgn(format!(
                            "invalid escape '\\{other}' in tag '{key}'"
                        )));
                    }
                }
            }
            other => value.push(other),
        }
    }

    index = skip_whitespace(bytes, index);
    if bytes.get(index) != Some(&b']') {
        return Err(DataError::InvalidPgn(format!(
            "expected ']' after tag '{key}'"
        )));
    }

    Ok((key.to_owned(), value, index + 1))
}

fn skip_whitespace(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    index
}

fn is_valid_tag_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

struct ParsedMovetext {
    moves: Vec<String>,
    result: Option<GameResult>,
}

fn parse_movetext(input: &str) -> Result<ParsedMovetext> {
    let cleaned = sanitize_movetext(input)?;
    let mut moves = Vec::new();
    let mut result = None;

    for raw in cleaned.split_whitespace() {
        let mut rest = raw;
        while !rest.is_empty() {
            if let Some(after_number) = strip_move_number_prefix(rest) {
                rest = after_number;
                continue;
            }

            if let Some(after_dollar) = rest.strip_prefix('$') {
                let digits = after_dollar
                    .bytes()
                    .take_while(|byte| byte.is_ascii_digit())
                    .count();
                if digits == 0 {
                    return Err(DataError::InvalidPgn(format!("invalid NAG token '{rest}'")));
                }
                rest = &after_dollar[digits..];
                continue;
            }

            let end = rest.find('$').unwrap_or(rest.len());
            let token = &rest[..end];
            rest = &rest[end..];
            handle_token(token, &mut moves, &mut result)?;
        }
    }

    Ok(ParsedMovetext { moves, result })
}

fn strip_move_number_prefix(input: &str) -> Option<&str> {
    let digits = input
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 || digits == input.len() {
        return None;
    }

    let after_digits = &input[digits..];
    let dots = after_digits
        .bytes()
        .take_while(|byte| *byte == b'.')
        .count();
    if dots == 0 {
        None
    } else {
        Some(&after_digits[dots..])
    }
}

fn handle_token(
    token: &str,
    moves: &mut Vec<String>,
    result: &mut Option<GameResult>,
) -> Result<()> {
    let token = token.trim_end_matches(['!', '?']);
    if token.is_empty() || token == "..." {
        return Ok(());
    }

    if let Some(parsed_result) = parse_result_token(token) {
        if result.is_some() {
            return Err(DataError::InvalidPgn(
                "multiple result tokens in movetext".to_owned(),
            ));
        }
        *result = Some(parsed_result);
        return Ok(());
    }

    if result.is_some() {
        return Err(DataError::InvalidPgn(format!(
            "unexpected token '{token}' after game result"
        )));
    }

    moves.push(normalize_san(token));
    Ok(())
}

fn parse_result_token(token: &str) -> Option<GameResult> {
    match token {
        "1-0" => Some(GameResult::WhiteWin),
        "0-1" => Some(GameResult::BlackWin),
        "1/2-1/2" => Some(GameResult::Draw),
        "*" => Some(GameResult::Unknown),
        _ => None,
    }
}

fn normalize_san(token: &str) -> String {
    if let Some(rest) = token.strip_prefix("0-0-0") {
        format!("O-O-O{rest}")
    } else if let Some(rest) = token.strip_prefix("0-0") {
        format!("O-O{rest}")
    } else {
        token.to_owned()
    }
}

fn sanitize_movetext(input: &str) -> Result<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;

    while index < chars.len() {
        match chars[index] {
            '{' => {
                skip_comment(&chars, &mut index)?;
                out.push(' ');
            }
            ';' => {
                while index < chars.len() && chars[index] != '\n' {
                    index += 1;
                }
                out.push(' ');
            }
            '(' => {
                index += 1;
                let mut depth = 1usize;
                while index < chars.len() && depth > 0 {
                    match chars[index] {
                        '{' => skip_comment(&chars, &mut index)?,
                        ';' => {
                            while index < chars.len() && chars[index] != '\n' {
                                index += 1;
                            }
                        }
                        '(' => {
                            depth += 1;
                            index += 1;
                        }
                        ')' => {
                            depth -= 1;
                            index += 1;
                        }
                        _ => index += 1,
                    }
                }
                if depth > 0 {
                    return Err(DataError::InvalidPgn(
                        "unclosed variation '(' in movetext".to_owned(),
                    ));
                }
                out.push(' ');
            }
            ')' => {
                return Err(DataError::InvalidPgn(
                    "unexpected ')' in movetext".to_owned(),
                ));
            }
            ch => {
                out.push(ch);
                index += 1;
            }
        }
    }

    Ok(out)
}

fn skip_comment(chars: &[char], index: &mut usize) -> Result<()> {
    debug_assert_eq!(chars.get(*index), Some(&'{'));
    *index += 1;
    while *index < chars.len() {
        if chars[*index] == '}' {
            *index += 1;
            return Ok(());
        }
        *index += 1;
    }

    Err(DataError::InvalidPgn(
        "unclosed comment '{' in movetext".to_owned(),
    ))
}

fn default_header(tag: &str) -> &'static str {
    match tag {
        "Date" => "????.??.??",
        _ => "?",
    }
}

fn push_tag(out: &mut String, key: &str, value: &str) {
    out.push('[');
    out.push_str(key);
    out.push_str(" \"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
    out.push_str("\"]\n");
}
