# Rust Chess Desktop

A desktop chess application for windows built with **Rust (Edition 2024)**. It combines a native graphical interface powered by `egui`/`eframe`, chess rules and position handling through `shakmaty`, and optional integration with the Stockfish chess engine through the UCI protocol.

## Overview

| Area | Technology / Support |
|---|---|
| Platforms | Windows |
| Winedows - tested |
| Linux - planned, not yet tested |
| macOS - not supported |
| Language | Rust (Edition 2024) |
| Desktop UI | `egui` + `eframe` |
| Chess rules and positions | `shakmaty` |
| Engine integration | Stockfish via UCI |
| Chess data formats | PGN and FEN |

## Features

### Chess and game management
- Legal move handling, including castling, en passant, and promotion
- Check, checkmate, stalemate, and draw detection
- Human vs. Human local games
- Human vs. Stockfish games
- White, Black, or random side selection
- Resign and draw-offer controls
- Undo and redo
- Configurable time controls: Bullet, Blitz, Rapid, Classical, and Custom

### Board and interface
- Interactive 8×8 chessboard
- Click-to-move and drag-and-drop input
- Legal-move indicators and last-move highlighting
- Check indicator and promotion selection
- Board coordinates and board flipping
- Move history and turn indicator
- Light and dark interface themes, plus board color themes
- Smooth piece-movement animations

### Engine and analysis
- Stockfish integration through the Universal Chess Interface (UCI)
- Configurable difficulty presets: Beginner, Easy, Medium, Hard, and Expert
- Custom engine time limits
- Position evaluation, including centipawn and mate scores
- Best-move and MultiPV analysis lines
- Move-by-move navigation, evaluation graph, and blunder/inaccuracy markers

### Data, settings, and audio
- PGN import and export, including standard headers and game results
- FEN copy and loading
- Automatic saving and recovery of unfinished games
- Versioned application settings
- Move, capture, check, and game-over sound effects
- Volume control and mute toggle

The application is designed to remain usable for local chess play when Stockfish or an audio device is unavailable. Engine-dependent features require a working Stockfish installation.

## Architecture

The workspace is organized into separate crates with distinct responsibilities:

1. **`chess-core` — chess rules and game state**  
   Provides the central representation of positions, legal moves, game history, and game state. It is independent of the graphical interface, audio system, and Stockfish integration.

2. **`chess-engine` — engine communication**  
   Manages the Stockfish child process and UCI communication. Engine work is handled outside the main UI loop so that a search does not block interface rendering.

3. **`chess-data` — data and persistence**  
   Handles PGN/FEN parsing, settings, and application data storage.

4. **`chess-audio` — sound**  
   Handles sound effects and audio playback.

5. **`chess-app` — desktop application**  
   Connects the library crates and provides the graphical interface, board rendering, input handling, menus, and application screens.

The intended dependency direction is from the desktop application toward the supporting library crates, rather than from the libraries back into the application.

## Workspace Structure

```text
rust-chess/
├── Cargo.toml
├── Cargo.lock
├── README.md
├── crates/
│   ├── chess-core/          # Chess rules, positions, moves, and game state
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── position.rs
│   │       ├── game.rs
│   │       └── rules.rs
│   ├── chess-engine/        # Stockfish process management and UCI protocol
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── uci.rs
│   │       ├── process.rs
│   │       ├── search.rs
│   │       └── config.rs
│   ├── chess-data/          # PGN/FEN parsing, settings, and persistence
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── pgn.rs
│   │       ├── fen.rs
│   │       ├── settings.rs
│   │       └── storage.rs
│   ├── chess-audio/         # Sound effects and audio playback
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── sounds.rs
│   │       └── audio.rs
│   └── chess-app/           # Desktop GUI, board rendering, input, and menus
│       └── src/
│           ├── main.rs
│           ├── app.rs
│           ├── board.rs
│           ├── input.rs
│           ├── menu.rs
│           ├── analysis.rs
│           └── screens/
├── assets/
│   ├── pieces/
│   ├── sounds/
│   ├── fonts/
│   └── icons/
├── tests/
└── packaging/
```

## Dependencies

The workspace uses the following main crates:

| Purpose | Crates |
|---|---|
| Desktop GUI | `eframe`, `egui` |
| Chess rules and positions | `shakmaty` |
| Serialization | `serde` |
| Configuration | `toml` |
| Library error handling | `thiserror` |
| Application error handling | `anyhow` |
| Logging and diagnostics | `tracing`, `tracing-subscriber` |
| Audio playback | `rodio` |
| Property-based testing | `proptest` |
| Benchmarking | `criterion` |

## Requirements

- **Rust:** Stable toolchain with Rust 2024 Edition support.
- **Stockfish (optional):** Required for playing against the engine and using engine analysis. Local two-player games do not require it.
- **Platform build tools:** Install the standard build tools required by your operating system. On Windows, some test targets may require the MSVC linker and build tools.

### Stockfish configuration

The application can look for a Stockfish executable in the following locations:

1. A directory listed in `PATH`
2. A path configured through `CHESS_STOCKFISH_PATH`
3. The local `engines/` directory
4. Standard installation directories

Stockfish is not included in this repository. See the licensing note below.

## Build and Run

Run these commands from the workspace root.

```bash
# Check the workspace
cargo check --workspace

# Launch the desktop application
cargo run -p chess-app

# Build optimized release binaries
cargo build --workspace --release
```

## Formatting, Linting, and Tests

```bash
# Check formatting
cargo fmt --all -- --check

# Run unit and integration tests
cargo test --workspace

# Run Clippy across workspace targets and treat warnings as errors
cargo clippy --workspace --all-targets -- -D warnings
```

Some checks may require platform-specific development tools. For example, linking certain test targets on Windows requires the MSVC linker. Audio-related runtime checks may also depend on the availability of a local audio device.

## Implementation Notes

The current implementation includes:

- Chess rules and state management for legal moves, special moves, checks, checkmates, stalemates, draws, and game history
- UCI engine-process handling, including initialization, readiness checks, position setup, search requests, result parsing, stopping searches, and process shutdown
- Difficulty presets mapped to options supported by the installed Stockfish binary, where available
- Background engine communication to keep searches from blocking the UI
- PGN/FEN handling, automatic game saving, recovery, and settings persistence
- Audio playback with volume and mute controls, while allowing startup without an available audio device

## License

This project is dual-licensed under either of the following licenses, at your option:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

### External Engine Notice: Stockfish

Stockfish is **not bundled with this repository**. It is a separate third-party chess engine distributed by its authors under the **GNU General Public License, version 3 (GPL-3.0)**.

The application launches a Stockfish executable installed by the user as a separate child process and communicates with it through the Universal Chess Interface (UCI) protocol.

Stockfish is not covered by this project's MIT OR Apache-2.0 license. Its own license and any applicable requirements continue to apply. If you redistribute Stockfish or a package containing it, review and comply with the Stockfish distribution terms.

---

*This README describes the project structure and intended functionality. Availability of individual features may depend on the current build and local configuration.*
