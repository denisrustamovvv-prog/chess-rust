use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chess_core::{Game, Position};

use crate::config::{
    DEFAULT_HANDSHAKE_TIMEOUT, DEFAULT_HASH_MB, DEFAULT_MOVE_TIME_MS, DEFAULT_MULTIPV,
    DEFAULT_QUIT_TIMEOUT, DEFAULT_READY_TIMEOUT, DEFAULT_SEARCH_TIMEOUT, DEFAULT_STOP_TIMEOUT,
    DEFAULT_THREADS, DifficultyProfile, EngineConfig, MAX_HASH_MB, MAX_MOVE_TIME_MS, MAX_MULTIPV,
    MAX_THREADS, MIN_MOVE_TIME_MS,
};
use crate::error::EngineError;
use crate::process::{EngineProcess, ShutdownOutcome};
use crate::search::{CancelToken, Engine, SearchOutcome, SearchRequest};
use crate::uci::{
    GoParams, Info, PositionSetup, Score, ScoreBound, UciCommand, UciOption, UciOptionKind,
    UciResponse, is_uci_move_token,
};

// ---------------------------------------------------------------------------
// UCI parsing and generation tests
// ---------------------------------------------------------------------------

#[test]
fn uci_simple_commands_round_trip() {
    let cases = [
        (UciCommand::Uci, "uci"),
        (UciCommand::IsReady, "isready"),
        (UciCommand::UciNewGame, "ucinewgame"),
        (UciCommand::Stop, "stop"),
        (UciCommand::PonderHit, "ponderhit"),
        (UciCommand::Quit, "quit"),
        (UciCommand::Debug(true), "debug on"),
        (UciCommand::Debug(false), "debug off"),
    ];

    for (command, text) in cases {
        assert_eq!(command.to_string(), text);
        assert_eq!(UciCommand::parse(text).expect("parse command"), command);
        assert_eq!(text.parse::<UciCommand>().expect("FromStr"), command);
    }

    assert!(matches!(
        UciCommand::parse("uci extra"),
        Err(EngineError::InvalidUci(_))
    ));
    assert!(matches!(
        UciCommand::parse("debug maybe"),
        Err(EngineError::InvalidUci(_))
    ));
    assert!(matches!(
        UciCommand::parse(""),
        Err(EngineError::InvalidUci(_))
    ));
    assert!(matches!(
        UciCommand::parse("uci\nisready"),
        Err(EngineError::InvalidUci(_))
    ));
    assert!(matches!(
        UciCommand::parse("unknown"),
        Err(EngineError::InvalidUci(_))
    ));
}

#[test]
fn uci_setoption_round_trips() {
    let cases = [
        (
            "setoption name Threads value 4",
            UciCommand::SetOption {
                name: "Threads".to_owned(),
                value: Some("4".to_owned()),
            },
        ),
        (
            "setoption name Skill Level value 20",
            UciCommand::SetOption {
                name: "Skill Level".to_owned(),
                value: Some("20".to_owned()),
            },
        ),
        (
            "setoption name Clear Hash",
            UciCommand::SetOption {
                name: "Clear Hash".to_owned(),
                value: None,
            },
        ),
        (
            "setoption name SyzygyPath value C:\\tablebases folder",
            UciCommand::SetOption {
                name: "SyzygyPath".to_owned(),
                value: Some("C:\\tablebases folder".to_owned()),
            },
        ),
    ];

    for (text, expected) in cases {
        assert_eq!(UciCommand::parse(text).expect("parse setoption"), expected);
        assert_eq!(expected.to_string(), text);
    }

    for invalid in [
        "setoption",
        "setoption value 1",
        "setoption name",
        "setoption name Threads value",
        "setoption foo Threads value 1",
    ] {
        assert!(
            matches!(UciCommand::parse(invalid), Err(EngineError::InvalidUci(_))),
            "'{invalid}' must be rejected"
        );
    }
}

#[test]
fn uci_position_round_trips() {
    let start = UciCommand::Position {
        setup: PositionSetup::StartPos,
        moves: Vec::new(),
    };
    assert_eq!(start.to_string(), "position startpos");
    assert_eq!(
        UciCommand::parse("position startpos").expect("parse"),
        start
    );

    let start_moves = UciCommand::Position {
        setup: PositionSetup::StartPos,
        moves: vec!["e2e4".to_owned(), "e7e5".to_owned(), "g1f3".to_owned()],
    };
    assert_eq!(
        start_moves.to_string(),
        "position startpos moves e2e4 e7e5 g1f3"
    );
    assert_eq!(
        UciCommand::parse("position startpos moves e2e4 e7e5 g1f3").expect("parse"),
        start_moves
    );

    let fen = "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1";
    let fen_command = UciCommand::Position {
        setup: PositionSetup::Fen(fen.to_owned()),
        moves: vec!["e1g1".to_owned()],
    };
    let text = format!("position fen {fen} moves e1g1");
    assert_eq!(fen_command.to_string(), text);
    assert_eq!(UciCommand::parse(&text).expect("parse"), fen_command);

    let fen_only = format!("position fen {fen}");
    assert_eq!(
        UciCommand::parse(&fen_only).expect("parse"),
        UciCommand::Position {
            setup: PositionSetup::Fen(fen.to_owned()),
            moves: Vec::new(),
        }
    );

    for invalid in [
        "position",
        "position fen",
        "position fen 8/8/8/8/8/8/8/8 w - - 0",
        "position startpos e2e4",
        "position startpos moves e2e9",
        "position startpos moves e7e8Q",
        "position startpos moves e2e2",
        "position fen 8/8/8/8/8/8/8/8 w - - 0 1 moves e2e4e5",
    ] {
        assert!(
            matches!(UciCommand::parse(invalid), Err(EngineError::InvalidUci(_))),
            "'{invalid}' must be rejected"
        );
    }

    assert!(is_uci_move_token("e2e4"));
    assert!(is_uci_move_token("a7a8q"));
    assert!(is_uci_move_token("h2h1n"));
    assert!(!is_uci_move_token("e2e4k"));
    assert!(!is_uci_move_token("i2i4"));
    assert!(!is_uci_move_token("e2e4 "));
}

#[test]
fn uci_go_round_trips() {
    assert_eq!(
        UciCommand::parse("go").expect("go"),
        UciCommand::Go(GoParams::default())
    );
    assert_eq!(UciCommand::Go(GoParams::default()).to_string(), "go");
    assert_eq!(GoParams::movetime(1000).to_string(), "go movetime 1000");
    assert_eq!(GoParams::depth(12).to_string(), "go depth 12");
    assert_eq!(GoParams::infinite().to_string(), "go infinite");
    assert_eq!(
        GoParams::default()
            .with_clock(60_000, 59_000, 1_000, 500)
            .to_string(),
        "go wtime 60000 btime 59000 winc 1000 binc 500"
    );

    let text = "go searchmoves e2e4 d2d4 ponder wtime 60000 btime 60000 winc 1000 binc 1000 movestogo 20 depth 12 nodes 5000 mate 3 movetime 250 infinite";
    let parsed = UciCommand::parse(text).expect("parse full go");
    let UciCommand::Go(params) = &parsed else {
        panic!("expected Go command");
    };
    assert_eq!(params.searchmoves, ["e2e4", "d2d4"]);
    assert!(params.ponder);
    assert_eq!(params.wtime, Some(60_000));
    assert_eq!(params.btime, Some(60_000));
    assert_eq!(params.winc, Some(1_000));
    assert_eq!(params.binc, Some(1_000));
    assert_eq!(params.movestogo, Some(20));
    assert_eq!(params.depth, Some(12));
    assert_eq!(params.nodes, Some(5_000));
    assert_eq!(params.mate, Some(3));
    assert_eq!(params.movetime, Some(250));
    assert!(params.infinite);
    assert_eq!(parsed.to_string(), text);

    let searchmoves_only = UciCommand::parse("go searchmoves e2e4 e7e5").expect("parse");
    assert_eq!(searchmoves_only.to_string(), "go searchmoves e2e4 e7e5");

    for invalid in [
        "go depth",
        "go depth abc",
        "go depth -1",
        "go wtime 1.5",
        "go movetime 99999999999999999999999999",
        "go searchmoves depth 3",
        "go searchmoves e2e9",
        "go foo",
        "go infinite 1",
    ] {
        assert!(
            matches!(UciCommand::parse(invalid), Err(EngineError::InvalidUci(_))),
            "'{invalid}' must be rejected"
        );
    }
}

#[test]
fn uci_bestmove_and_basic_responses() {
    assert_eq!(
        UciResponse::parse("uciok").expect("uciok"),
        UciResponse::UciOk
    );
    assert_eq!(
        UciResponse::parse("readyok").expect("readyok"),
        UciResponse::ReadyOk
    );
    assert_eq!(
        UciResponse::parse("id name Stockfish 16.1").expect("id name"),
        UciResponse::IdName("Stockfish 16.1".to_owned())
    );
    assert_eq!(
        UciResponse::parse("id author The Stockfish developers").expect("id author"),
        UciResponse::IdAuthor("The Stockfish developers".to_owned())
    );
    assert_eq!(
        UciResponse::parse("registration checking").expect("unknown"),
        UciResponse::Unknown("registration checking".to_owned())
    );
    assert_eq!(
        UciResponse::parse("  uciok\r\n")
            .expect("trimmed")
            .to_string(),
        "uciok"
    );

    assert!(matches!(
        UciResponse::parse("id"),
        Err(EngineError::InvalidUci(_))
    ));
    assert!(matches!(
        UciResponse::parse("id name"),
        Err(EngineError::InvalidUci(_))
    ));
    assert!(matches!(
        UciResponse::parse("uciok extra"),
        Err(EngineError::InvalidUci(_))
    ));
    assert!(matches!(
        UciResponse::parse(""),
        Err(EngineError::InvalidUci(_))
    ));

    let best = UciResponse::parse("bestmove e2e4").expect("bestmove");
    assert_eq!(
        best,
        UciResponse::BestMove(crate::uci::BestMove {
            best_move: Some("e2e4".to_owned()),
            ponder: None,
        })
    );
    assert_eq!(best.to_string(), "bestmove e2e4");

    let with_ponder = UciResponse::parse("bestmove e7e8q ponder d7d8q").expect("bestmove ponder");
    assert_eq!(
        with_ponder,
        UciResponse::BestMove(crate::uci::BestMove {
            best_move: Some("e7e8q".to_owned()),
            ponder: Some("d7d8q".to_owned()),
        })
    );
    assert_eq!(with_ponder.to_string(), "bestmove e7e8q ponder d7d8q");

    let none = UciResponse::parse("bestmove (none)").expect("bestmove none");
    assert_eq!(
        none,
        UciResponse::BestMove(crate::uci::BestMove {
            best_move: None,
            ponder: None,
        })
    );
    assert_eq!(none.to_string(), "bestmove (none)");

    let null = UciResponse::parse("bestmove 0000").expect("bestmove null");
    assert_eq!(null, none);

    for invalid in [
        "bestmove",
        "bestmove e9e4",
        "bestmove e2e4 ponder",
        "bestmove e2e4 ponder e7e5 extra",
        "bestmove e2e4 foo e7e5",
        "bestmove e2e4 ponder e7e9",
    ] {
        assert!(
            matches!(UciResponse::parse(invalid), Err(EngineError::InvalidUci(_))),
            "'{invalid}' must be rejected"
        );
    }
}

#[test]
fn uci_option_responses_round_trip() {
    let cases = [
        (
            "option name Threads type spin default 1 min 1 max 1024",
            UciOption {
                name: "Threads".to_owned(),
                kind: UciOptionKind::Spin,
                default: Some("1".to_owned()),
                min: Some(1),
                max: Some(1024),
                vars: Vec::new(),
            },
        ),
        (
            "option name Ponder type check default false",
            UciOption {
                name: "Ponder".to_owned(),
                kind: UciOptionKind::Check,
                default: Some("false".to_owned()),
                min: None,
                max: None,
                vars: Vec::new(),
            },
        ),
        (
            "option name Style type combo default Normal var Solid var Normal var Risky",
            UciOption {
                name: "Style".to_owned(),
                kind: UciOptionKind::Combo,
                default: Some("Normal".to_owned()),
                min: None,
                max: None,
                vars: vec!["Solid".to_owned(), "Normal".to_owned(), "Risky".to_owned()],
            },
        ),
        (
            "option name Clear Hash type button",
            UciOption {
                name: "Clear Hash".to_owned(),
                kind: UciOptionKind::Button,
                default: None,
                min: None,
                max: None,
                vars: Vec::new(),
            },
        ),
        (
            "option name SyzygyPath type string default <empty>",
            UciOption {
                name: "SyzygyPath".to_owned(),
                kind: UciOptionKind::String,
                default: Some("<empty>".to_owned()),
                min: None,
                max: None,
                vars: Vec::new(),
            },
        ),
    ];

    for (text, expected) in cases {
        let parsed = UciResponse::parse(text).expect("parse option");
        assert_eq!(parsed, UciResponse::Option(expected.clone()));
        assert_eq!(parsed.to_string(), text);
    }

    for invalid in [
        "option name Foo",
        "option type spin",
        "option name Foo type spin min x",
        "option name Foo type spin max",
        "option name Foo type combo var",
        "option name Foo type spin unknown 1",
        "option name Foo type spin default",
    ] {
        assert!(
            matches!(UciResponse::parse(invalid), Err(EngineError::InvalidUci(_))),
            "'{invalid}' must be rejected"
        );
    }
}

#[test]
fn uci_info_round_trips() {
    let text =
        "info depth 12 seldepth 20 time 345 nodes 123456 multipv 2 score cp 35 pv e2e4 e7e5 g1f3";
    let parsed = UciResponse::parse(text).expect("parse info");
    let UciResponse::Info(info) = &parsed else {
        panic!("expected Info response");
    };
    assert_eq!(
        info,
        &Info {
            depth: Some(12),
            seldepth: Some(20),
            time_ms: Some(345),
            nodes: Some(123_456),
            multipv: Some(2),
            score: Some(Score::Centipawns {
                value: 35,
                bound: None,
            }),
            pv: vec!["e2e4".to_owned(), "e7e5".to_owned(), "g1f3".to_owned()],
            string: None,
        }
    );
    assert_eq!(parsed.to_string(), text);
    assert_eq!(
        UciResponse::parse(&parsed.to_string()).expect("reparse"),
        parsed
    );

    let mate =
        UciResponse::parse("info depth 5 score mate -3 upperbound nodes 10 pv d2d4").expect("mate");
    let UciResponse::Info(info) = &mate else {
        panic!("expected Info");
    };
    assert_eq!(
        info.score,
        Some(Score::Mate {
            moves: -3,
            bound: Some(ScoreBound::Upper),
        })
    );
    assert_eq!(info.depth, Some(5));
    assert_eq!(info.nodes, Some(10));
    assert_eq!(info.pv, ["d2d4"]);
    assert_eq!(
        mate.to_string(),
        "info depth 5 nodes 10 score mate -3 upperbound pv d2d4"
    );
    assert_eq!(
        UciResponse::parse(&mate.to_string()).expect("reparse"),
        mate
    );

    let lower = UciResponse::parse("info score cp -50 lowerbound").expect("lowerbound");
    assert_eq!(lower.to_string(), "info score cp -50 lowerbound");

    let string =
        UciResponse::parse("info string NNUE evaluation using nn-abc.nnue").expect("string");
    assert_eq!(
        string,
        UciResponse::Info(Info {
            string: Some("NNUE evaluation using nn-abc.nnue".to_owned()),
            ..Info::default()
        })
    );
    assert_eq!(
        string.to_string(),
        "info string NNUE evaluation using nn-abc.nnue"
    );
    assert_eq!(
        UciResponse::parse(&string.to_string()).expect("reparse"),
        string
    );

    let noisy = UciResponse::parse(
        "info depth 7 currmove e2e4 currmovenumber 1 nps 100000 hashfull 5 tbhits 0 pv e2e4 e7e5",
    )
    .expect("noisy info");
    let UciResponse::Info(info) = &noisy else {
        panic!("expected Info");
    };
    assert_eq!(info.depth, Some(7));
    assert_eq!(info.pv, ["e2e4", "e7e5"]);

    let empty = UciResponse::parse("info").expect("empty info");
    assert_eq!(empty, UciResponse::Info(Info::default()));
    assert_eq!(empty.to_string(), "info");

    for invalid in [
        "info depth abc",
        "info depth -1",
        "info score cp",
        "info score mate",
        "info score foo 1",
        "info multipv 0",
        "info multipv x",
        "info pv",
        "info pv e2e9",
        "info pv e2e4 notamove",
        "info string",
    ] {
        assert!(
            matches!(UciResponse::parse(invalid), Err(EngineError::InvalidUci(_))),
            "'{invalid}' must be rejected"
        );
    }
}

// ---------------------------------------------------------------------------
// Configuration tests
// ---------------------------------------------------------------------------

#[test]
fn engine_config_defaults_and_builders() {
    let default = EngineConfig::default();
    assert_eq!(default.binary_path, PathBuf::from("stockfish"));
    assert_eq!(default.threads, DEFAULT_THREADS);
    assert_eq!(default.hash_mb, DEFAULT_HASH_MB);
    assert_eq!(default.multipv, DEFAULT_MULTIPV);
    assert_eq!(default.difficulty, DifficultyProfile::Medium);
    assert_eq!(default.move_time_ms, DEFAULT_MOVE_TIME_MS);
    assert_eq!(default.handshake_timeout, DEFAULT_HANDSHAKE_TIMEOUT);
    assert_eq!(default.ready_timeout, DEFAULT_READY_TIMEOUT);
    assert_eq!(default.search_timeout, DEFAULT_SEARCH_TIMEOUT);
    assert_eq!(default.stop_timeout, DEFAULT_STOP_TIMEOUT);
    assert_eq!(default.quit_timeout, DEFAULT_QUIT_TIMEOUT);
    default.validate().expect("default config is valid");

    let config = EngineConfig::new("/opt/stockfish/stockfish")
        .with_threads(4)
        .with_hash_mb(256)
        .with_multipv(3)
        .with_difficulty(DifficultyProfile::Hard)
        .with_move_time_ms(2_500)
        .with_handshake_timeout(Duration::from_secs(7))
        .with_ready_timeout(Duration::from_secs(3))
        .with_search_timeout(Duration::from_secs(12))
        .with_stop_timeout(Duration::from_millis(900))
        .with_quit_timeout(Duration::from_millis(700));
    config.validate().expect("custom config is valid");
    assert_eq!(
        config.binary_path,
        PathBuf::from("/opt/stockfish/stockfish")
    );
    assert_eq!(config.threads, 4);
    assert_eq!(config.hash_mb, 256);
    assert_eq!(config.multipv, 3);
    assert_eq!(config.difficulty, DifficultyProfile::Hard);
    assert_eq!(config.move_time_ms, 2_500);
    assert_eq!(config.handshake_timeout, Duration::from_secs(7));
    assert_eq!(config.ready_timeout, Duration::from_secs(3));
    assert_eq!(config.search_timeout, Duration::from_secs(12));
    assert_eq!(config.stop_timeout, Duration::from_millis(900));
    assert_eq!(config.quit_timeout, Duration::from_millis(700));

    EngineConfig::new("sf")
        .with_threads(MAX_THREADS)
        .with_hash_mb(MAX_HASH_MB)
        .with_multipv(MAX_MULTIPV)
        .validate()
        .expect("boundary values are valid");
}

fn assert_invalid_config(config: EngineConfig, expected_fragment: &str) {
    let error = config.validate().expect_err("config must be rejected");
    match error {
        EngineError::InvalidConfig(message) => assert!(
            message.contains(expected_fragment),
            "message '{message}' should contain '{expected_fragment}'"
        ),
        other => panic!("expected InvalidConfig, got {other:?}"),
    }
}

#[test]
fn engine_config_validation_rejects_bad_values() {
    assert_invalid_config(EngineConfig::new(""), "binary_path");
    assert_invalid_config(EngineConfig::new("sf").with_threads(0), "threads");
    assert_invalid_config(
        EngineConfig::new("sf").with_threads(MAX_THREADS + 1),
        "threads",
    );
    assert_invalid_config(EngineConfig::new("sf").with_hash_mb(0), "hash_mb");
    assert_invalid_config(
        EngineConfig::new("sf").with_hash_mb(MAX_HASH_MB + 1),
        "hash_mb",
    );
    assert_invalid_config(EngineConfig::new("sf").with_multipv(0), "multipv");
    assert_invalid_config(
        EngineConfig::new("sf").with_multipv(MAX_MULTIPV + 1),
        "multipv",
    );
    assert_invalid_config(
        EngineConfig::new("sf").with_move_time_ms(MIN_MOVE_TIME_MS - 1),
        "move_time_ms",
    );
    assert_invalid_config(
        EngineConfig::new("sf").with_move_time_ms(MAX_MOVE_TIME_MS + 1),
        "move_time_ms",
    );
    assert_invalid_config(
        EngineConfig::new("sf").with_handshake_timeout(Duration::ZERO),
        "handshake_timeout",
    );
    assert_invalid_config(
        EngineConfig::new("sf").with_ready_timeout(Duration::ZERO),
        "ready_timeout",
    );
    assert_invalid_config(
        EngineConfig::new("sf").with_search_timeout(Duration::ZERO),
        "search_timeout",
    );
    assert_invalid_config(
        EngineConfig::new("sf").with_stop_timeout(Duration::ZERO),
        "stop_timeout",
    );
    assert_invalid_config(
        EngineConfig::new("sf").with_quit_timeout(Duration::ZERO),
        "quit_timeout",
    );

    // Invalid config is rejected before any spawn attempt.
    let error = match Engine::start(EngineConfig::new("definitely-not-spawned").with_threads(0)) {
        Err(error) => error,
        Ok(_) => panic!("invalid config must fail"),
    };
    assert!(matches!(error, EngineError::InvalidConfig(_)));
}

// ---------------------------------------------------------------------------
// Search request tests
// ---------------------------------------------------------------------------

#[test]
fn search_request_builders() {
    let start = SearchRequest::startpos(GoParams::movetime(500));
    assert_eq!(start.setup, PositionSetup::StartPos);
    assert!(start.moves.is_empty());
    assert_eq!(start.limits, GoParams::movetime(500));

    let mut game = Game::new();
    game.play_uci("e2e4").expect("e4");
    game.play_uci("e7e5").expect("e5");
    let request = SearchRequest::from_game(&game, GoParams::depth(6));
    assert_eq!(request.setup, PositionSetup::StartPos);
    assert_eq!(request.moves, ["e2e4", "e7e5"]);
    assert_eq!(request.limits, GoParams::depth(6));

    let fen = "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1";
    let mut setup_game = Game::from_fen(fen).expect("valid fen");
    setup_game.play_uci("e1g1").expect("O-O");
    let request = SearchRequest::from_game(&setup_game, GoParams::infinite());
    assert_eq!(request.setup, PositionSetup::Fen(fen.to_owned()));
    assert_eq!(request.moves, ["e1g1"]);
    assert!(request.limits.infinite);

    let position =
        Position::from_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1")
            .expect("valid fen");
    let request = SearchRequest::from_position(&position, GoParams::movetime(100));
    assert_eq!(request.setup, PositionSetup::Fen(position.to_fen()));
    assert!(request.moves.is_empty());
    assert_eq!(request.limits, GoParams::movetime(100));
}

#[test]
fn cancel_token_is_shared_and_resettable() {
    let token = CancelToken::new();
    let clone = token.clone();
    assert!(!token.is_cancelled());
    clone.cancel();
    assert!(token.is_cancelled());
    assert!(clone.is_cancelled());
    token.reset();
    assert!(!clone.is_cancelled());
}

// ---------------------------------------------------------------------------
// Fake UCI engine (runs in a child copy of this test binary)
// ---------------------------------------------------------------------------

const FAKE_ENGINE_CHILD_ENV: &str = "CHESS_ENGINE_FAKE_CHILD";
const FAKE_ENGINE_MODE_ENV: &str = "CHESS_ENGINE_FAKE_MODE";

#[test]
fn fake_engine_child_process_entrypoint() {
    if std::env::var_os(FAKE_ENGINE_CHILD_ENV).is_some() {
        run_fake_engine();
    }
}

fn run_fake_engine() {
    let mode = std::env::var(FAKE_ENGINE_MODE_ENV).unwrap_or_else(|_| "normal".to_owned());

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    // Finish the line libtest printed before starting the test ("test ... ... ")
    // so protocol output starts on a clean line.
    let _ = writeln!(out);
    let _ = out.flush();

    if mode == "normal" {
        // Far more than a pipe buffer of stderr output: the parent must drain it
        // concurrently or the child would block here.
        let stderr = io::stderr();
        let mut err = stderr.lock();
        for index in 0..2048 {
            let _ = writeln!(err, "fake engine stderr line {index}");
        }
        let _ = err.flush();
    }

    let mut searching = false;
    let mut recorded_setoptions: Vec<String> = Vec::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("uci") => {
                let _ = writeln!(out, "id name FakeEngine 1.0");
                let _ = writeln!(out, "id author Chess Engine Tests");
                if mode == "record_options" {
                    let _ = writeln!(out, "option name Threads type spin default 1 min 1 max 4");
                    let _ = writeln!(
                        out,
                        "option name Skill Level type spin default 20 min 0 max 20"
                    );
                    let _ = writeln!(
                        out,
                        "option name UCI_LimitStrength type check default false"
                    );
                    let _ = writeln!(
                        out,
                        "option name UCI_Elo type spin default 1320 min 1320 max 3190"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "option name Threads type spin default 1 min 1 max 1024"
                    );
                    let _ = writeln!(
                        out,
                        "option name Hash type spin default 16 min 1 max 33554432"
                    );
                    let _ = writeln!(out, "option name MultiPV type spin default 1 min 1 max 500");
                    let _ = writeln!(out, "option name Ponder type check default false");
                }
                let _ = writeln!(out, "uciok");
            }
            Some("isready") => {
                let _ = writeln!(out, "readyok");
            }
            Some("setoption") => {
                if mode == "record_options" {
                    recorded_setoptions.push(line.to_owned());
                }
            }
            Some("ucinewgame") | Some("position") => {}
            Some("go") => {
                if mode == "record_options" {
                    for recorded in recorded_setoptions.drain(..) {
                        let _ = writeln!(out, "info string recorded {recorded}");
                    }
                }
                let infinite = parts.any(|token| token == "infinite");
                if infinite {
                    searching = true;
                    let _ = writeln!(out, "info depth 1 score cp 10 nodes 1 pv e2e4");
                } else {
                    let _ = writeln!(
                        out,
                        "info depth 10 seldepth 12 time 5 nodes 1000 multipv 1 score cp 35 pv e2e4 e7e5 g1f3"
                    );
                    let _ = writeln!(out, "bestmove e2e4 ponder e7e5");
                }
            }
            Some("stop") => {
                if searching && mode != "ignore_stop" {
                    searching = false;
                    let _ = writeln!(out, "info depth 2 score cp 12 nodes 100 pv e2e4 e7e5");
                    let _ = writeln!(out, "bestmove e2e4 ponder e7e5");
                }
            }
            Some("quit") => {
                if mode == "ignore_quit" {
                    // Ignore quit (and stdin EOF) until the parent kills us.
                    let _ = out.flush();
                    loop {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
                let _ = out.flush();
                std::process::exit(0);
            }
            _ => {}
        }

        let _ = out.flush();
    }

    std::process::exit(0);
}

fn fake_engine_command(mode: Option<&str>) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("current test executable"));
    command
        .arg("--exact")
        .arg("tests::fake_engine_child_process_entrypoint")
        .arg("--nocapture")
        .env(FAKE_ENGINE_CHILD_ENV, "1")
        .env_remove(FAKE_ENGINE_MODE_ENV);
    if let Some(mode) = mode {
        command.env(FAKE_ENGINE_MODE_ENV, mode);
    }
    command
}

fn fake_engine_config() -> EngineConfig {
    EngineConfig::new("fake-engine")
        .with_threads(2)
        .with_hash_mb(32)
        .with_multipv(1)
        .with_handshake_timeout(Duration::from_secs(10))
        .with_ready_timeout(Duration::from_secs(5))
        .with_search_timeout(Duration::from_secs(5))
        .with_stop_timeout(Duration::from_secs(2))
        .with_quit_timeout(Duration::from_secs(2))
}

fn start_fake_engine(mode: Option<&str>, config: EngineConfig) -> Engine {
    let process =
        EngineProcess::spawn_command(fake_engine_command(mode)).expect("spawn fake engine");
    Engine::from_process(process, config).expect("initialize fake engine")
}

/// Reads lines until `expected` appears or `timeout` elapses.
fn read_until_line(process: &mut EngineProcess, expected: &str, timeout: Duration) -> Vec<String> {
    let deadline = Instant::now() + timeout;
    let mut lines = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for '{expected}'; received: {lines:?}"
        );
        let slice = remaining.min(Duration::from_millis(200));
        if let Some(line) = process.recv_line(slice).expect("read engine line") {
            let done = line == expected;
            lines.push(line);
            if done {
                return lines;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Process tests using the fake engine
// ---------------------------------------------------------------------------

#[test]
fn process_sends_commands_and_drains_pipes_without_deadlock() {
    let mut process =
        EngineProcess::spawn_command(fake_engine_command(None)).expect("spawn fake engine");
    assert!(process.pid() > 0);
    assert!(process.is_running());

    process.send_command(&UciCommand::Uci).expect("send uci");
    let lines = read_until_line(&mut process, "uciok", Duration::from_secs(10));
    assert!(lines.iter().any(|line| line == "id name FakeEngine 1.0"));
    assert!(
        lines
            .iter()
            .any(|line| line.contains("option name Threads type spin"))
    );

    process
        .send_command(&UciCommand::IsReady)
        .expect("send isready");
    let lines = read_until_line(&mut process, "readyok", Duration::from_secs(5));
    assert_eq!(lines.last().map(String::as_str), Some("readyok"));

    let outcome = process
        .shutdown(Duration::from_secs(5))
        .expect("graceful shutdown");
    assert!(matches!(outcome, ShutdownOutcome::Exited(_)));
    assert!(!process.is_running());

    let tail = process.stderr_tail();
    assert!(!tail.is_empty());
    assert!(tail.len() <= 32, "stderr tail must stay bounded");
    assert!(
        tail.last()
            .is_some_and(|line| line.contains("fake engine stderr line 2047")),
        "unexpected stderr tail: {tail:?}"
    );

    // Repeated shutdown returns the same outcome without blocking.
    assert!(matches!(
        process
            .shutdown(Duration::from_secs(1))
            .expect("second shutdown"),
        ShutdownOutcome::Exited(_)
    ));
}

#[test]
fn process_handles_spawn_errors_and_unexpected_exit() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let missing = std::env::temp_dir().join(format!(
        "chess-engine-missing-{}-{nanos}-{id}.exe",
        std::process::id()
    ));
    let error = match EngineProcess::spawn(&EngineConfig::new(&missing)) {
        Err(error) => error,
        Ok(_) => panic!("spawn must fail for a missing binary"),
    };
    assert!(matches!(error, EngineError::Spawn { .. }));

    let mut process =
        EngineProcess::spawn_command(fake_engine_command(None)).expect("spawn fake engine");
    process.send_command(&UciCommand::Uci).expect("send uci");
    read_until_line(&mut process, "uciok", Duration::from_secs(10));

    process.send_line("quit").expect("send quit");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut exited = false;
    while Instant::now() < deadline {
        match process.recv_line(Duration::from_millis(200)) {
            Ok(_) => {}
            Err(EngineError::Exited(_)) => {
                exited = true;
                break;
            }
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
    assert!(exited, "engine exit must surface as EngineError::Exited");

    let error = process
        .send_line("isready")
        .expect_err("writing to a dead engine must fail");
    assert!(matches!(error, EngineError::Exited(_)));
}

#[test]
fn process_shutdown_kills_engine_that_ignores_quit() {
    let mut process = EngineProcess::spawn_command(fake_engine_command(Some("ignore_quit")))
        .expect("spawn fake engine");
    process.send_command(&UciCommand::Uci).expect("send uci");
    read_until_line(&mut process, "uciok", Duration::from_secs(10));

    let started = Instant::now();
    let outcome = process
        .shutdown(Duration::from_millis(150))
        .expect("forced shutdown");
    let elapsed = started.elapsed();
    assert!(matches!(outcome, ShutdownOutcome::Killed));
    assert!(
        elapsed >= Duration::from_millis(100),
        "shutdown returned before the grace period elapsed: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "shutdown took too long: {elapsed:?}"
    );
    assert!(!process.is_running());
}

// ---------------------------------------------------------------------------
// High-level Engine tests using the fake engine
// ---------------------------------------------------------------------------

#[test]
fn engine_handshake_reports_info_and_searches() {
    let config = fake_engine_config()
        .with_threads(8)
        .with_hash_mb(128)
        .with_multipv(2);
    let mut engine = start_fake_engine(None, config.clone());

    assert_eq!(engine.config(), &config);
    assert_eq!(engine.info().name.as_deref(), Some("FakeEngine 1.0"));
    assert_eq!(engine.info().author.as_deref(), Some("Chess Engine Tests"));

    let threads = engine.info().option("Threads").expect("Threads option");
    assert_eq!(threads.kind, UciOptionKind::Spin);
    assert_eq!(threads.default.as_deref(), Some("1"));
    assert_eq!(threads.min, Some(1));
    assert_eq!(threads.max, Some(1024));
    assert_eq!(
        engine.info().option("Ponder").expect("Ponder option").kind,
        UciOptionKind::Check
    );
    assert!(engine.info().option("Missing").is_none());

    engine.new_game().expect("ucinewgame + isready");

    let mut game = Game::new();
    game.play_uci("e2e4").expect("e4");
    game.play_uci("e7e5").expect("e5");

    let request = SearchRequest::from_game(&game, GoParams::depth(5));
    let result = engine
        .search(&request, &CancelToken::new())
        .expect("search");
    assert_eq!(result.outcome, SearchOutcome::Completed);
    assert!(!result.is_cancelled());
    assert_eq!(result.best_move.as_deref(), Some("e2e4"));
    assert_eq!(result.ponder.as_deref(), Some("e7e5"));
    assert_eq!(result.info.len(), 1);
    let info = &result.info[0];
    assert_eq!(info.depth, Some(10));
    assert_eq!(info.seldepth, Some(12));
    assert_eq!(info.time_ms, Some(5));
    assert_eq!(info.nodes, Some(1000));
    assert_eq!(info.multipv, Some(1));
    assert_eq!(
        info.score,
        Some(Score::Centipawns {
            value: 35,
            bound: None,
        })
    );
    assert_eq!(info.pv, ["e2e4", "e7e5", "g1f3"]);

    // The engine remains usable for another search.
    let second = engine
        .search(
            &SearchRequest::startpos(GoParams::movetime(50)),
            &CancelToken::new(),
        )
        .expect("second search");
    assert_eq!(second.outcome, SearchOutcome::Completed);
    assert_eq!(second.best_move.as_deref(), Some("e2e4"));

    let outcome = engine.quit().expect("quit");
    assert!(matches!(outcome, ShutdownOutcome::Exited(_)));
}

#[test]
fn engine_search_cancellation_and_preexisting_cancel() {
    let mut engine = start_fake_engine(None, fake_engine_config());

    let token = CancelToken::new();
    let canceller = token.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        canceller.cancel();
    });

    let result = engine
        .search(&SearchRequest::startpos(GoParams::infinite()), &token)
        .expect("cancelled search");
    handle.join().expect("canceller thread");

    assert_eq!(result.outcome, SearchOutcome::Cancelled);
    assert!(result.is_cancelled());
    assert_eq!(result.best_move.as_deref(), Some("e2e4"));
    assert_eq!(result.ponder.as_deref(), Some("e7e5"));
    assert!(!result.info.is_empty());
    assert!(result.info[0].pv.contains(&"e2e4".to_owned()));

    // A token cancelled before the call returns immediately without searching.
    let pre_cancelled = CancelToken::new();
    pre_cancelled.cancel();
    let result = engine
        .search(
            &SearchRequest::startpos(GoParams::movetime(100)),
            &pre_cancelled,
        )
        .expect("pre-cancelled search");
    assert_eq!(result.outcome, SearchOutcome::Cancelled);
    assert_eq!(result.best_move, None);
    assert!(result.info.is_empty());

    // The same token can be reset and reused; the engine is still responsive.
    pre_cancelled.reset();
    assert!(!pre_cancelled.is_cancelled());
    let result = engine
        .search(
            &SearchRequest::startpos(GoParams::movetime(100)),
            &pre_cancelled,
        )
        .expect("search after reset");
    assert_eq!(result.outcome, SearchOutcome::Completed);
    assert_eq!(result.best_move.as_deref(), Some("e2e4"));

    assert!(matches!(
        engine.quit().expect("quit"),
        ShutdownOutcome::Exited(_)
    ));
}

#[test]
fn engine_search_timeout_stops_search_gracefully() {
    let config = fake_engine_config()
        .with_search_timeout(Duration::from_millis(150))
        .with_stop_timeout(Duration::from_secs(2));
    let mut engine = start_fake_engine(None, config);

    let started = Instant::now();
    let result = engine
        .search(
            &SearchRequest::startpos(GoParams::infinite()),
            &CancelToken::new(),
        )
        .expect("timed out search should still return bestmove");
    let elapsed = started.elapsed();
    assert_eq!(result.outcome, SearchOutcome::TimedOut);
    assert_eq!(result.best_move.as_deref(), Some("e2e4"));
    assert_eq!(result.ponder.as_deref(), Some("e7e5"));
    assert!(!result.info.is_empty());
    assert!(elapsed >= Duration::from_millis(100));
    assert!(elapsed < Duration::from_secs(5));

    let next = engine
        .search(
            &SearchRequest::startpos(GoParams::movetime(50)),
            &CancelToken::new(),
        )
        .expect("search after timeout");
    assert_eq!(next.outcome, SearchOutcome::Completed);

    assert!(matches!(
        engine.quit().expect("quit"),
        ShutdownOutcome::Exited(_)
    ));
}

#[test]
fn engine_search_kills_process_when_stop_times_out() {
    let config = fake_engine_config()
        .with_search_timeout(Duration::from_millis(100))
        .with_stop_timeout(Duration::from_millis(150))
        .with_quit_timeout(Duration::from_millis(150));
    let mut engine = start_fake_engine(Some("ignore_stop"), config);

    let started = Instant::now();
    let error = engine
        .search(
            &SearchRequest::startpos(GoParams::infinite()),
            &CancelToken::new(),
        )
        .expect_err("search must time out when engine ignores stop");
    let elapsed = started.elapsed();
    match error {
        EngineError::Timeout(message) => assert!(
            message.contains("stop"),
            "unexpected timeout message: {message}"
        ),
        other => panic!("expected Timeout, got {other:?}"),
    }
    assert!(elapsed >= Duration::from_millis(150));
    assert!(elapsed < Duration::from_secs(5));
    assert!(!engine.process_mut().is_running());

    // The process was already killed; quit reports the stored outcome.
    assert!(matches!(
        engine.quit().expect("quit after kill"),
        ShutdownOutcome::Killed
    ));
}

#[test]
fn engine_quit_kills_engine_that_ignores_quit() {
    let config = fake_engine_config().with_quit_timeout(Duration::from_millis(150));
    let engine = start_fake_engine(Some("ignore_quit"), config);

    let started = Instant::now();
    let outcome = engine.quit().expect("forced quit");
    let elapsed = started.elapsed();
    assert!(matches!(outcome, ShutdownOutcome::Killed));
    assert!(elapsed >= Duration::from_millis(100));
    assert!(elapsed < Duration::from_secs(5));
}

#[test]
fn difficulty_profile_round_trips_and_validates() {
    for profile in DifficultyProfile::ALL {
        let key = profile.as_str();
        assert_eq!(profile.to_string(), key);
        assert_eq!(DifficultyProfile::parse(key).expect("parse"), profile);
        assert_eq!(
            DifficultyProfile::parse(&key.to_ascii_uppercase()).expect("case-insensitive"),
            profile
        );
        assert_eq!(key.parse::<DifficultyProfile>().expect("FromStr"), profile);
        assert!(profile.default_move_time_ms() >= MIN_MOVE_TIME_MS);
        assert!(profile.default_move_time_ms() <= MAX_MOVE_TIME_MS);
    }

    assert!(matches!(
        DifficultyProfile::parse("grandmaster"),
        Err(EngineError::InvalidConfig(_))
    ));
}

#[test]
fn engine_applies_only_advertised_options_and_clamps_bounds() {
    let config = fake_engine_config()
        .with_threads(16)
        .with_hash_mb(128)
        .with_multipv(3)
        .with_difficulty(DifficultyProfile::Beginner);
    let mut engine = start_fake_engine(Some("record_options"), config);

    let first = engine
        .search(
            &SearchRequest::startpos(GoParams::movetime(50)),
            &CancelToken::new(),
        )
        .expect("search after init");
    let recorded: Vec<&str> = first
        .info
        .iter()
        .filter_map(|info| info.string.as_deref())
        .filter_map(|text| text.strip_prefix("recorded "))
        .collect();

    assert_eq!(
        recorded,
        [
            "setoption name Threads value 4",
            "setoption name Skill Level value 1",
            "setoption name UCI_LimitStrength value true",
            "setoption name UCI_Elo value 1350",
        ]
    );

    engine
        .apply_profile(DifficultyProfile::Expert)
        .expect("apply expert profile");
    assert_eq!(engine.config().difficulty, DifficultyProfile::Expert);

    let second = engine
        .search(
            &SearchRequest::startpos(GoParams::movetime(50)),
            &CancelToken::new(),
        )
        .expect("search after profile switch");
    let recorded: Vec<&str> = second
        .info
        .iter()
        .filter_map(|info| info.string.as_deref())
        .filter_map(|text| text.strip_prefix("recorded "))
        .collect();

    assert_eq!(
        recorded,
        [
            "setoption name Skill Level value 20",
            "setoption name UCI_LimitStrength value false",
        ]
    );

    assert!(matches!(
        engine.quit().expect("quit"),
        ShutdownOutcome::Exited(_)
    ));
}
