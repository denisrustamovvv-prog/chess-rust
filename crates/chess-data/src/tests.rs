use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use chess_core::{Color, Game, GameStatus, Position, Square};

use crate::error::DataError;
use crate::pgn::{self, GameResult, PgnGame};
use crate::settings::{AppSettings, SETTINGS_VERSION};
use crate::{fen, storage};

fn assert_invalid_fen(input: &str, expected_fragment: &str) {
    let error = fen::parse_fen(input).expect_err("FEN must be rejected");
    match error {
        DataError::InvalidFen(message) => assert!(
            message.contains(expected_fragment),
            "message '{message}' should contain '{expected_fragment}'"
        ),
        other => panic!("expected InvalidFen, got {other:?}"),
    }
}

#[test]
fn fen_parses_and_exports_valid_positions() {
    let initial = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
    let position = fen::parse_fen(initial).expect("valid initial FEN");
    assert_eq!(position, Position::new());
    assert_eq!(fen::export_fen(&position), initial);
    fen::validate_fen(initial).expect("initial FEN is valid");

    let normalized =
        fen::normalize_fen("  rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR   w KQkq - 0 1  ")
            .expect("valid FEN with extra spaces");
    assert_eq!(normalized, initial);

    let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
    let position = fen::parse_fen(after_e4).expect("valid FEN after 1.e4");
    assert_eq!(position.turn(), Color::Black);
    assert_eq!(fen::export_fen(&position), after_e4);
}

#[test]
fn fen_rejects_broken_input() {
    assert_invalid_fen("", "empty");
    assert_invalid_fen("not a fen", "6");
    assert_invalid_fen("8/8/8/8/8/8/8/8 w - -", "6");
    assert_invalid_fen("8/8/8/8/8/8/8/8 w - - 0 1", "missing king");
    assert_invalid_fen(
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - x 1",
        "halfmove",
    );
    assert_invalid_fen(
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 0",
        "fullmove",
    );
    assert_invalid_fen(
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR x KQkq - 0 1",
        "turn",
    );
    assert_invalid_fen(
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1 extra",
        "6",
    );

    assert!(matches!(
        fen::validate_fen("not a fen"),
        Err(DataError::InvalidFen(_))
    ));
}

fn sample_headers() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("Event".to_owned(), "Test Match".to_owned()),
        ("Site".to_owned(), "Moscow".to_owned()),
        ("Date".to_owned(), "2026.12.20".to_owned()),
        ("Round".to_owned(), "1".to_owned()),
        ("White".to_owned(), "Alice".to_owned()),
        ("Black".to_owned(), "Bob".to_owned()),
    ])
}

#[test]
fn pgn_round_trip_scholars_mate() {
    let mut game = Game::new();
    for uci in ["e2e4", "e7e5", "f1c4", "b8c6", "d1h5", "g8f6", "h5f7"] {
        game.play_uci(uci).expect("legal move");
    }

    let pgn_text = pgn::export_pgn(&game, sample_headers(), GameResult::WhiteWin);
    assert!(pgn_text.contains("[Event \"Test Match\"]"));
    assert!(pgn_text.contains("[White \"Alice\"]"));
    assert!(pgn_text.contains("[Black \"Bob\"]"));
    assert!(pgn_text.contains("[Result \"1-0\"]"));
    assert!(
        pgn_text.contains("1. e4 e5 2. Bc4 Nc6 3. Qh5 Nf6 4. Qxf7# 1-0"),
        "unexpected movetext:\n{pgn_text}"
    );

    let parsed = pgn::parse_pgn(&pgn_text).expect("parse exported PGN");
    assert_eq!(parsed.result, GameResult::WhiteWin);
    assert_eq!(
        parsed.moves,
        ["e4", "e5", "Bc4", "Nc6", "Qh5", "Nf6", "Qxf7#"]
    );
    assert_eq!(
        parsed.headers.get("Event").map(String::as_str),
        Some("Test Match")
    );
    assert_eq!(
        parsed.headers.get("Result").map(String::as_str),
        Some("1-0")
    );
    assert_eq!(parsed.to_pgn(), pgn_text);

    let imported_game = parsed.to_game().expect("replay imported moves");
    assert_eq!(imported_game.history().len(), 7);
    assert_eq!(imported_game.position().to_fen(), game.position().to_fen());
    assert_eq!(imported_game.status(), GameStatus::Checkmate);
}

#[test]
fn pgn_imports_comments_variations_and_nags() {
    let text = r#"
[Event "Annotated"]
[Site "?"]
[Date "????.??.??"]
[Round "?"]
[White "W"]
[Black "B"]
[Result "1-0"]

1.e4 {King's pawn} e5 2.Nf3 (2. Bc4?! Nc6 (2... Nf6)) Nc6 $1 3.Bb5 ; Ruy Lopez
a6 1-0
"#;

    let parsed = pgn::parse_pgn(text).expect("parse annotated PGN");
    assert_eq!(parsed.result, GameResult::WhiteWin);
    assert_eq!(parsed.moves, ["e4", "e5", "Nf3", "Nc6", "Bb5", "a6"]);
    assert_eq!(
        parsed.headers.get("Event").map(String::as_str),
        Some("Annotated")
    );

    let game = parsed.to_game().expect("replay annotated PGN");
    assert_eq!(game.history().len(), 6);
    assert_eq!(
        game.position().to_fen(),
        "r1bqkbnr/1ppp1ppp/p1n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 0 4"
    );
}

#[test]
fn pgn_imports_and_exports_fen_setup_and_castling() {
    let text = r#"[Event "Castling setup"]
[SetUp "1"]
[FEN "r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1"]
[Result "*"]

1... 0-0 2. O-O-O *
"#;

    let parsed = pgn::parse_pgn(text).expect("parse FEN setup PGN");
    assert_eq!(parsed.moves, ["O-O", "O-O-O"]);
    assert_eq!(parsed.result, GameResult::Unknown);
    assert_eq!(
        parsed.headers.get("FEN").map(String::as_str),
        Some("r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1")
    );

    let game = parsed.to_game().expect("replay setup PGN");
    assert_eq!(
        game.initial_position().to_fen(),
        "r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1"
    );
    assert_eq!(
        game.position().piece_at(Square::G8),
        Some(Color::Black.king())
    );
    assert_eq!(
        game.position().piece_at(Square::C1),
        Some(Color::White.king())
    );
    assert_eq!(
        game.position().piece_at(Square::D1),
        Some(Color::White.rook())
    );

    let exported = parsed.to_pgn();
    assert!(exported.contains("[SetUp \"1\"]"));
    assert!(exported.contains("[FEN \"r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1\"]"));
    assert!(exported.contains("1... O-O 2. O-O-O *"));
    let reparsed = pgn::parse_pgn(&exported).expect("roundtrip setup");
    assert_eq!(reparsed.moves, parsed.moves);
    assert_eq!(reparsed.result, parsed.result);
    assert_eq!(reparsed.headers.get("FEN"), parsed.headers.get("FEN"));
    assert_eq!(reparsed.to_pgn(), exported);
}

#[test]
fn pgn_rejects_invalid_input() {
    let mismatch = "[Result \"1-0\"]\n\n1. e4 e5 0-1";
    assert!(matches!(
        pgn::parse_pgn(mismatch),
        Err(DataError::InvalidPgn(_))
    ));

    assert!(matches!(
        pgn::parse_pgn("[Result \"*\"]\n\n1. e5 *"),
        Err(DataError::InvalidPgn(_))
    ));

    assert!(matches!(
        pgn::parse_pgn("[Result \"*\"]\n\n1. e4 {unclosed *"),
        Err(DataError::InvalidPgn(_))
    ));

    assert!(matches!(
        pgn::parse_pgn("[Result \"*\"]\n\n1. e4 (1. d4 *"),
        Err(DataError::InvalidPgn(_))
    ));

    assert!(matches!(
        pgn::parse_pgn("[Event \"Unclosed]\n\n*"),
        Err(DataError::InvalidPgn(_))
    ));

    assert!(matches!(
        pgn::parse_pgn("[SetUp \"1\"]\n[Result \"*\"]\n\n*"),
        Err(DataError::InvalidPgn(_))
    ));

    assert!(matches!(
        pgn::parse_pgn("[Result \"2-0\"]\n\n*"),
        Err(DataError::InvalidPgn(_))
    ));
}

#[test]
fn pgn_game_default_export_is_parseable() {
    let pgn = PgnGame::default();
    let text = pgn.to_pgn();
    assert!(text.contains("[Event \"?\"]"));
    assert!(text.contains("[Result \"*\"]"));
    assert!(text.trim_end().ends_with('*'));

    let parsed = pgn::parse_pgn(&text).expect("parse default PGN");
    assert_eq!(parsed.result, GameResult::Unknown);
    assert!(parsed.moves.is_empty());
    assert!(parsed.to_game().expect("empty game").history().is_empty());
}

#[test]
fn settings_round_trip_through_toml() {
    let settings = AppSettings {
        board_theme: "wood".to_owned(),
        piece_set: "neo".to_owned(),
        show_coordinates: false,
        animation_ms: 350,
        sound_enabled: false,
        sound_volume: 42,
        engine_difficulty: "hard".to_owned(),
        engine_move_time_ms: 1_500,
        ..Default::default()
    };

    let text = settings.to_toml_string().expect("serialize settings");
    assert!(text.contains("board_theme = \"wood\""));
    assert!(text.contains("sound_volume = 42"));

    let loaded = AppSettings::from_toml_str(&text).expect("parse settings");
    assert_eq!(loaded, settings);
    assert_eq!(loaded.version, SETTINGS_VERSION);
}

#[test]
fn settings_fill_missing_fields_from_defaults() {
    let settings = AppSettings::from_toml_str("sound_enabled = false").expect("partial settings");
    let defaults = AppSettings::default();

    assert_eq!(settings.version, defaults.version);
    assert_eq!(settings.board_theme, defaults.board_theme);
    assert_eq!(settings.piece_set, defaults.piece_set);
    assert_eq!(settings.show_coordinates, defaults.show_coordinates);
    assert_eq!(settings.animation_ms, defaults.animation_ms);
    assert!(!settings.sound_enabled);
    assert_eq!(settings.sound_volume, defaults.sound_volume);
    assert_eq!(settings.engine_difficulty, defaults.engine_difficulty);
    assert_eq!(settings.engine_move_time_ms, defaults.engine_move_time_ms);
}

#[test]
fn settings_reject_invalid_values_and_toml() {
    assert!(matches!(
        AppSettings::from_toml_str("sound_volume = 101"),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("version = 2"),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("unknown_field = true"),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("board_theme = \"\""),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("animation_ms = 6000"),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("engine_difficulty = \"godmode\""),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("engine_move_time_ms = 10"),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("engine_move_time_ms = 90000"),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        AppSettings::from_toml_str("[broken"),
        Err(DataError::InvalidSettings(_))
    ));

    let invalid = AppSettings {
        sound_volume: 150,
        ..Default::default()
    };
    assert!(matches!(
        invalid.to_toml_string(),
        Err(DataError::InvalidSettings(_))
    ));
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "chess-data-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn save_and_load_settings_file() {
    let dir = TempDir::new("settings");
    let path = dir.path.join("nested").join("settings.toml");

    let settings = AppSettings {
        board_theme: "green".to_owned(),
        sound_volume: 25,
        ..Default::default()
    };

    storage::save_settings(&path, &settings).expect("save settings");
    assert!(path.exists());
    assert_eq!(
        storage::load_settings(&path).expect("load settings"),
        settings
    );

    let mut updated = settings.clone();
    updated.board_theme = "blue".to_owned();
    updated.sound_enabled = false;
    storage::save_settings(&path, &updated).expect("overwrite settings");
    assert_eq!(
        storage::load_settings(&path).expect("load updated settings"),
        updated
    );

    // Atomic write leaves no temporary files behind.
    let entries: Vec<_> = fs::read_dir(path.parent().expect("parent"))
        .expect("read settings dir")
        .map(|entry| entry.expect("dir entry").file_name())
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].to_string_lossy(), "settings.toml");
}

#[test]
fn missing_and_corrupt_settings_are_handled() {
    let dir = TempDir::new("missing");
    let path = dir.path.join("settings.toml");

    assert!(matches!(
        storage::load_settings(&path),
        Err(DataError::Io { .. })
    ));
    assert_eq!(
        storage::load_or_default_settings(&path).expect("default settings"),
        AppSettings::default()
    );
    assert!(!path.exists());

    fs::write(&path, "sound_volume = 500\n").expect("write corrupt settings");
    assert!(matches!(
        storage::load_settings(&path),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(matches!(
        storage::load_or_default_settings(&path),
        Err(DataError::InvalidSettings(_))
    ));

    let invalid = AppSettings {
        sound_volume: 200,
        ..Default::default()
    };
    let bad_path = dir.path.join("invalid.toml");
    assert!(matches!(
        storage::save_settings(&bad_path, &invalid),
        Err(DataError::InvalidSettings(_))
    ));
    assert!(!bad_path.exists());
}

#[test]
fn safe_join_and_path_validation() {
    let base = Path::new("data");
    assert_eq!(
        storage::safe_join(base, Path::new("saves/game.pgn")).expect("safe relative path"),
        base.join("saves").join("game.pgn")
    );
    assert_eq!(
        storage::safe_join(base, Path::new("./settings.toml")).expect("curdir path"),
        base.join("./settings.toml")
    );

    for bad in [
        "../escape.txt",
        "saves/../../escape.txt",
        "..",
        "/etc/passwd",
    ] {
        assert!(
            matches!(
                storage::safe_join(base, Path::new(bad)),
                Err(DataError::UnsafePath(_))
            ),
            "path '{bad}' must be rejected"
        );
    }
    assert!(matches!(
        storage::safe_join(base, Path::new("")),
        Err(DataError::UnsafePath(_))
    ));

    let absolute = std::env::temp_dir().join("absolute.pgn");
    assert!(matches!(
        storage::safe_join(base, &absolute),
        Err(DataError::UnsafePath(_))
    ));

    assert!(matches!(
        storage::validate_file_path(Path::new("")),
        Err(DataError::UnsafePath(_))
    ));
    storage::validate_file_path(Path::new("saves/game.pgn")).expect("valid file path");
}
