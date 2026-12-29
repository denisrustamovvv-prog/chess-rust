use crate::{CastlingSide, Color, CoreError, Game, GameStatus, Move, Position, Role, Square};

fn sq(name: &str) -> Square {
    Square::from_ascii(name.as_bytes()).expect("valid square")
}

#[test]
fn initial_position() {
    let pos = Position::new();

    assert_eq!(
        pos.to_fen(),
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
    );
    assert_eq!(pos.turn(), Color::White);
    assert_eq!(pos.halfmoves(), 0);
    assert_eq!(pos.fullmoves(), 1);
    assert!(!pos.is_check());
    assert!(!pos.is_checkmate());
    assert!(!pos.is_stalemate());
    assert!(!pos.is_insufficient_material());
    assert_eq!(pos.legal_moves().len(), 20);

    let roundtrip = Position::from_fen(&pos.to_fen()).expect("FEN roundtrip");
    assert_eq!(roundtrip, pos);

    let mut uci = pos.legal_moves_uci();
    uci.sort();
    assert_eq!(uci.len(), 20);
    assert!(uci.contains(&"e2e4".to_owned()));
    assert!(uci.contains(&"e2e3".to_owned()));
    assert!(uci.contains(&"g1f3".to_owned()));
    assert!(uci.contains(&"b1c3".to_owned()));
    assert!(!uci.contains(&"e2e5".to_owned()));
}

#[test]
fn legal_move_lookup_and_validation() {
    let pos = Position::new();

    let e4 = pos
        .find_move(sq("e2"), sq("e4"), None)
        .expect("e2e4 is legal");
    assert!(pos.is_legal(e4));
    assert_eq!(Position::move_to_uci(e4), "e2e4");
    assert!(pos.find_move(sq("e2"), sq("e5"), None).is_none());
    assert!(pos.find_move(sq("e7"), sq("e5"), None).is_none());
    assert_eq!(pos.legal_moves_from(sq("e2")).len(), 2);
    assert_eq!(pos.legal_moves_from(sq("g1")).len(), 2);

    let next = pos.play(e4).expect("e2e4");
    assert_eq!(next.turn(), Color::Black);
    assert_eq!(next.piece_at(sq("e4")), Some(Color::White.pawn()));
    assert_eq!(next.piece_at(sq("e2")), None);
    assert_eq!(
        next.to_fen(),
        "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1"
    );

    let e5 = next.parse_uci("e7e5").expect("e7e5 is legal for Black");
    assert!(next.is_legal(e5));
}

#[test]
fn invalid_fens_are_rejected() {
    assert!(matches!(
        Position::from_fen("not a fen"),
        Err(CoreError::InvalidFen(_))
    ));
    assert!(matches!(
        Position::from_fen("8/8/8/8/8/8/8/8 w - - 0 1"),
        Err(CoreError::IllegalPosition(_))
    ));
    assert!(matches!(
        Game::from_fen("8/8/8/8/8/8/8/8 w - - 0 1"),
        Err(CoreError::IllegalPosition(_))
    ));
}

#[test]
fn castling_kingside_and_queenside() {
    let pos = Position::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").expect("valid FEN");

    let kingside = pos.find_move(sq("e1"), sq("g1"), None).expect("white O-O");
    assert!(kingside.is_castle());
    assert_eq!(kingside.castling_side(), Some(CastlingSide::KingSide));
    assert_eq!(Position::move_to_uci(kingside), "e1g1");

    let after_kingside = pos.play(kingside).expect("white O-O");
    assert_eq!(after_kingside.piece_at(sq("g1")), Some(Color::White.king()));
    assert_eq!(after_kingside.piece_at(sq("f1")), Some(Color::White.rook()));
    assert_eq!(after_kingside.piece_at(sq("h1")), None);
    assert_eq!(after_kingside.piece_at(sq("e1")), None);
    assert_eq!(
        after_kingside.to_fen(),
        "r3k2r/8/8/8/8/8/8/R4RK1 b kq - 1 1"
    );

    let queenside = pos
        .find_move(sq("e1"), sq("c1"), None)
        .expect("white O-O-O");
    assert!(queenside.is_castle());
    assert_eq!(queenside.castling_side(), Some(CastlingSide::QueenSide));
    assert_eq!(Position::move_to_uci(queenside), "e1c1");

    let after_queenside = pos.play(queenside).expect("white O-O-O");
    assert_eq!(
        after_queenside.piece_at(sq("c1")),
        Some(Color::White.king())
    );
    assert_eq!(
        after_queenside.piece_at(sq("d1")),
        Some(Color::White.rook())
    );
    assert_eq!(after_queenside.piece_at(sq("a1")), None);
    assert_eq!(after_queenside.piece_at(sq("e1")), None);

    let mut game = Game::from_fen("r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1").expect("valid FEN");
    game.play_uci("e8g8").expect("black O-O");
    assert_eq!(
        game.position().piece_at(sq("g8")),
        Some(Color::Black.king())
    );
    assert_eq!(
        game.position().piece_at(sq("f8")),
        Some(Color::Black.rook())
    );
    assert_eq!(game.last_move().expect("history").san(), "O-O");
}

#[test]
fn castling_restrictions() {
    // Black rook on f2 attacks f1, so kingside castling is forbidden,
    // while queenside castling remains legal.
    let pos = Position::from_fen("r3k2r/8/8/8/8/8/5r2/R3K2R w KQkq - 0 1").expect("valid FEN");
    assert!(pos.find_move(sq("e1"), sq("g1"), None).is_none());
    assert!(pos.find_move(sq("e1"), sq("c1"), None).is_some());

    // No castling rights means no castling moves.
    let pos = Position::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w - - 0 1").expect("valid FEN");
    assert!(pos.find_move(sq("e1"), sq("g1"), None).is_none());
    assert!(pos.find_move(sq("e1"), sq("c1"), None).is_none());

    // Moving the h1 rook and returning it loses only kingside castling.
    let mut game = Game::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").expect("valid FEN");
    for uci in ["h1h2", "a8a7", "h2h1", "a7a8"] {
        game.play_uci(uci).expect("legal rook move");
    }
    assert!(
        game.position()
            .find_move(sq("e1"), sq("g1"), None)
            .is_none()
    );
    assert!(
        game.position()
            .find_move(sq("e1"), sq("c1"), None)
            .is_some()
    );
}

#[test]
fn en_passant_capture() {
    let mut game = Game::new();
    for uci in ["e2e4", "a7a6", "e4e5", "d7d5"] {
        game.play_uci(uci).expect("legal move");
    }

    assert_eq!(
        game.position().to_fen(),
        "rnbqkbnr/1pp1pppp/p7/3pP3/8/8/PPPP1PPP/RNBQKBNR w KQkq d6 0 3"
    );

    let ep = game
        .position()
        .find_move(sq("e5"), sq("d6"), None)
        .expect("en passant is legal");
    assert!(ep.is_en_passant());
    assert_eq!(Position::move_to_uci(ep), "e5d6");

    game.play(ep).expect("en passant");
    assert_eq!(
        game.position().piece_at(sq("d6")),
        Some(Color::White.pawn())
    );
    assert_eq!(game.position().piece_at(sq("d5")), None);
    assert_eq!(game.position().piece_at(sq("e5")), None);
    assert_eq!(game.position().turn(), Color::Black);
    assert_eq!(
        game.position().to_fen(),
        "rnbqkbnr/1pp1pppp/p2P4/8/8/8/PPPP1PPP/RNBQKBNR b KQkq - 0 3"
    );

    let last = game.last_move().expect("history");
    assert_eq!(last.uci(), "e5d6");
    assert_eq!(last.san(), "exd6");
}

#[test]
fn en_passant_expires_and_can_be_illegal_due_to_pin() {
    // The en passant opportunity disappears after any other move.
    let mut game = Game::new();
    for uci in ["e2e4", "a7a6", "e4e5", "d7d5", "g1f3", "g8f6"] {
        game.play_uci(uci).expect("legal move");
    }
    assert!(
        game.position()
            .find_move(sq("e5"), sq("d6"), None)
            .is_none()
    );
    assert!(
        !game
            .position()
            .legal_moves()
            .iter()
            .any(|m| m.is_en_passant())
    );

    // Capturing en passant would expose the white king on h5 to the rook a5.
    let pinned = Position::from_fen("4k3/8/8/r2pP2K/8/8/8/8 w - d6 0 1").expect("valid FEN");
    assert!(pinned.find_move(sq("e5"), sq("d6"), None).is_none());
    assert!(!pinned.legal_moves().iter().any(|m| m.is_en_passant()));
}

#[test]
fn promotion_moves() {
    let pos = Position::from_fen("8/P6k/8/8/8/8/8/4K3 w - - 0 1").expect("valid FEN");

    let promotions: Vec<Move> = pos
        .legal_moves()
        .into_iter()
        .filter(|m| m.is_promotion())
        .collect();
    assert_eq!(promotions.len(), 4);

    for role in [Role::Queen, Role::Rook, Role::Bishop, Role::Knight] {
        let m = pos
            .find_move(sq("a7"), sq("a8"), Some(role))
            .expect("promotion move");
        assert_eq!(m.promotion(), Some(role));
        assert_eq!(Position::move_to_uci(m), format!("a7a8{}", role.char()));
    }
    assert!(pos.find_move(sq("a7"), sq("a8"), None).is_none());

    let mut game = Game::from_fen("8/P6k/8/8/8/8/8/4K3 w - - 0 1").expect("valid FEN");
    let m = game.play_uci("a7a8n").expect("underpromotion");
    assert!(m.is_promotion());
    assert_eq!(m.promotion(), Some(Role::Knight));
    assert_eq!(
        game.position().piece_at(sq("a8")),
        Some(Color::White.knight())
    );
    assert_eq!(game.position().piece_at(sq("a7")), None);
    assert_eq!(game.position().halfmoves(), 0);
    assert_eq!(game.last_move().expect("history").san(), "a8=N");

    let mut capture = Game::from_fen("1r6/P6k/8/8/8/8/8/4K3 w - - 0 1").expect("valid FEN");
    capture.play_uci("a7b8q").expect("capture promotion");
    assert_eq!(
        capture.position().piece_at(sq("b8")),
        Some(Color::White.queen())
    );
    assert_eq!(capture.last_move().expect("history").san(), "axb8=Q");
}

#[test]
fn check_and_check_resolution() {
    let mut game = Game::new();
    for uci in ["e2e4", "d7d5", "f1b5"] {
        game.play_uci(uci).expect("legal move");
    }
    assert_eq!(game.status(), GameStatus::Check);
    assert_eq!(game.last_move().expect("history").san(), "Bb5+");

    game.play_uci("c7c6").expect("block the check");
    assert_eq!(game.status(), GameStatus::InProgress);

    let checked = Game::from_fen("4k3/8/8/8/8/8/4r3/4K3 w - - 0 1").expect("valid FEN");
    assert_eq!(checked.status(), GameStatus::Check);
    assert!(checked.position().is_check());
    assert!(!checked.position().is_checkmate());
}

#[test]
fn scholars_mate() {
    let mut game = Game::new();
    for uci in ["e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6"] {
        game.play_uci(uci).expect("legal move");
    }
    assert_eq!(game.status(), GameStatus::InProgress);

    game.play_uci("h5f7").expect("Qxf7#");
    assert_eq!(game.status(), GameStatus::Checkmate);
    assert!(game.position().is_check());
    assert!(game.position().is_checkmate());
    assert!(game.legal_moves().is_empty());
    assert_eq!(game.last_move().expect("history").san(), "Qxf7#");

    assert!(game.play_uci("e8f7").is_err());
    assert_eq!(game.status(), GameStatus::Checkmate);
}

#[test]
fn checkmate_takes_precedence_over_draw_rules() {
    let game = Game::from_fen("rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 100 60")
        .expect("valid FEN");

    assert_eq!(game.status(), GameStatus::Checkmate);
}

#[test]
fn stalemate_is_detected() {
    let mut game = Game::from_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").expect("valid FEN");

    assert_eq!(game.status(), GameStatus::Stalemate);
    assert!(game.position().is_stalemate());
    assert!(!game.position().is_check());
    assert!(game.legal_moves().is_empty());
    assert!(game.play_uci("h8g8").is_err());
    assert!(game.undo().is_none());
    assert_eq!(game.status(), GameStatus::Stalemate);
}

#[test]
fn insufficient_material_is_draw() {
    let mut game = Game::from_fen("7k/8/6K1/8/8/8/8/8 w - - 0 1").expect("valid FEN");

    assert!(game.position().is_insufficient_material());
    assert_eq!(game.status(), GameStatus::Draw);

    assert!(game.play_uci("g6f6").is_err());
    assert!(game.undo().is_none());
    assert_eq!(game.position().to_fen(), "7k/8/6K1/8/8/8/8/8 w - - 0 1");
}

#[test]
fn fifty_move_rule_draws_after_100_halfmoves() {
    let mut game = Game::from_fen("7k/8/6K1/8/8/8/8/R7 w - - 99 60").expect("valid FEN");
    assert_eq!(game.status(), GameStatus::InProgress);

    game.play_uci("a1a2").expect("quiet rook move");
    assert_eq!(game.position().halfmoves(), 100);
    assert_eq!(game.status(), GameStatus::Draw);
    assert!(game.play_uci("h8g8").is_err());

    game.undo().expect("undo move");
    assert_eq!(game.position().halfmoves(), 99);
    assert_eq!(game.status(), GameStatus::InProgress);

    game.redo().expect("redo move");
    assert_eq!(game.status(), GameStatus::Draw);
}

#[test]
fn threefold_repetition_is_draw_and_survives_undo_redo() {
    let mut game = Game::new();

    for uci in ["g1f3", "g8f6", "f3g1", "f6g8"] {
        game.play_uci(uci).expect("legal move");
    }
    assert!(!game.is_threefold_repetition());
    assert_eq!(game.status(), GameStatus::InProgress);

    for uci in ["g1f3", "g8f6", "f3g1", "f6g8"] {
        game.play_uci(uci).expect("legal move");
    }
    assert!(game.is_threefold_repetition());
    assert_eq!(game.status(), GameStatus::Draw);
    assert_eq!(game.history().len(), 8);

    game.undo().expect("undo 4...Ng8");
    assert!(!game.is_threefold_repetition());
    assert_eq!(game.status(), GameStatus::InProgress);

    game.redo().expect("redo 4...Ng8");
    assert!(game.is_threefold_repetition());
    assert_eq!(game.status(), GameStatus::Draw);

    assert!(game.play_uci("e2e4").is_err());
    assert_eq!(game.history().len(), 8);
}

#[test]
fn undo_redo_and_history() {
    let mut game = Game::new();
    assert!(!game.can_undo());
    assert!(!game.can_redo());
    assert!(game.undo().is_none());
    assert!(game.redo().is_none());

    for uci in ["e2e4", "e7e5", "g1f3"] {
        game.play_uci(uci).expect("legal move");
    }

    assert_eq!(game.history().len(), 3);
    let sans: Vec<&str> = game.history().iter().map(|e| e.san()).collect();
    assert_eq!(sans, ["e4", "e5", "Nf3"]);
    let ucis: Vec<&str> = game.history().iter().map(|e| e.uci()).collect();
    assert_eq!(ucis, ["e2e4", "e7e5", "g1f3"]);
    assert_eq!(game.history()[0].position_after().turn(), Color::Black);
    assert_eq!(
        game.position().to_fen(),
        "rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2"
    );

    let undone = game.undo().expect("undo Nf3");
    assert_eq!(undone.uci(), "g1f3");
    assert_eq!(undone.san(), "Nf3");
    assert!(game.can_undo());
    assert!(game.can_redo());
    assert_eq!(game.turn(), Color::White);
    assert_eq!(
        game.position().to_fen(),
        "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq e6 0 2"
    );

    let redone = game.redo().expect("redo Nf3");
    assert_eq!(redone.uci(), "g1f3");
    assert!(!game.can_redo());
    assert_eq!(
        game.position().to_fen(),
        "rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2"
    );

    game.undo().expect("undo Nf3 again");
    game.undo().expect("undo e5");
    game.undo().expect("undo e4");
    assert!(!game.can_undo());
    assert!(game.undo().is_none());
    assert_eq!(
        game.position().to_fen(),
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
    );

    // A new move after undo clears the redo stack.
    game.play_uci("d2d4").expect("d2d4");
    assert!(!game.can_redo());
    assert!(game.redo().is_none());
    assert_eq!(
        game.position().to_fen(),
        "rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR b KQkq d3 0 1"
    );
}

#[test]
fn play_uci_rejects_invalid_and_stale_moves() {
    let mut game = Game::new();
    let initial_fen = game.position().to_fen();

    assert!(matches!(
        game.play_uci("e2e5"),
        Err(CoreError::IllegalMove(_))
    ));
    assert!(matches!(
        game.play_uci("not-a-move"),
        Err(CoreError::InvalidUciMove(_))
    ));
    assert!(matches!(
        game.play_uci("e7e5"),
        Err(CoreError::IllegalMove(_))
    ));
    assert_eq!(game.position().to_fen(), initial_fen);
    assert!(game.history().is_empty());

    game.play_uci("e2e4").expect("e2e4");
    let after_e4 = game.position().to_fen();

    // A move that was legal in the previous position must not be applied now.
    assert!(matches!(
        game.play_uci("e2e4"),
        Err(CoreError::IllegalMove(_))
    ));
    assert!(matches!(
        game.play_uci("0000"),
        Err(CoreError::IllegalMove(_))
    ));
    assert_eq!(game.position().to_fen(), after_e4);
    assert_eq!(game.history().len(), 1);
}
