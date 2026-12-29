//! Chess board rendering: geometry, palette, squares, pieces, highlights and
//! the promotion modal.
//!
//! Pointer handling lives in [`crate::input`]; this module only asks
//! [`BoardInput`] what is selected / dragged and paints the result.

use std::time::{Duration, Instant};

use chess_core::{Board, Color, Piece, Position, Role, Square};
use egui::{
    Align2, Color32, Context, CursorIcon, FontFamily, FontId, Id, Modal, Painter, Pos2, Rect,
    Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::input::{BoardInput, BoardInputAction, PROMOTION_ROLES};

/// Selectable board colour themes persisted in `AppSettings::board_theme`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoardTheme {
    #[default]
    Classic,
    Emerald,
    Graphite,
}

impl BoardTheme {
    pub const ALL: [BoardTheme; 3] = [Self::Classic, Self::Emerald, Self::Graphite];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Emerald => "emerald",
            Self::Graphite => "graphite",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Classic => "Классика",
            Self::Emerald => "Изумруд",
            Self::Graphite => "Графит",
        }
    }

    pub fn from_setting(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "emerald" | "green" => Self::Emerald,
            "graphite" | "slate" | "gray" => Self::Graphite,
            _ => Self::Classic,
        }
    }
}

/// Colours used to draw the board in the current application theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardPalette {
    pub light_square: Color32,
    pub dark_square: Color32,
    pub last_move: Color32,
    pub selected: Color32,
    pub check: Color32,
    pub legal_target: Color32,
    pub drag_target: Color32,
    pub coord_on_light: Color32,
    pub coord_on_dark: Color32,
    pub white_piece: Color32,
    pub white_piece_edge: Color32,
    pub black_piece: Color32,
    pub black_piece_edge: Color32,
}

impl BoardPalette {
    /// Warm wooden board for the light theme.
    pub const LIGHT: Self = Self {
        light_square: Color32::from_rgb(240, 217, 181),
        dark_square: Color32::from_rgb(181, 136, 99),
        last_move: Color32::from_rgba_premultiplied(86, 82, 22, 105),
        selected: Color32::from_rgba_premultiplied(64, 116, 44, 150),
        check: Color32::from_rgba_premultiplied(150, 26, 22, 150),
        legal_target: Color32::from_rgba_premultiplied(18, 18, 18, 80),
        drag_target: Color32::from_rgba_premultiplied(40, 40, 40, 40),
        coord_on_light: Color32::from_rgb(150, 108, 74),
        coord_on_dark: Color32::from_rgb(240, 217, 181),
        white_piece: Color32::from_rgb(250, 248, 244),
        white_piece_edge: Color32::from_rgba_premultiplied(20, 17, 14, 200),
        black_piece: Color32::from_rgb(28, 26, 24),
        black_piece_edge: Color32::from_rgba_premultiplied(150, 146, 140, 180),
    };

    /// Cool green board for the dark theme.
    pub const DARK: Self = Self {
        light_square: Color32::from_rgb(235, 236, 208),
        dark_square: Color32::from_rgb(115, 149, 82),
        last_move: Color32::from_rgba_premultiplied(90, 84, 22, 110),
        selected: Color32::from_rgba_premultiplied(92, 74, 18, 155),
        check: Color32::from_rgba_premultiplied(160, 30, 26, 160),
        legal_target: Color32::from_rgba_premultiplied(12, 16, 8, 105),
        drag_target: Color32::from_rgba_premultiplied(45, 45, 45, 45),
        coord_on_light: Color32::from_rgb(115, 149, 82),
        coord_on_dark: Color32::from_rgb(235, 236, 208),
        white_piece: Color32::from_rgb(250, 248, 244),
        white_piece_edge: Color32::from_rgba_premultiplied(18, 16, 14, 210),
        black_piece: Color32::from_rgb(24, 24, 26),
        black_piece_edge: Color32::from_rgba_premultiplied(140, 140, 140, 190),
    };

    /// Cool slate/graphite board theme.
    pub const GRAPHITE: Self = Self {
        light_square: Color32::from_rgb(206, 211, 218),
        dark_square: Color32::from_rgb(92, 102, 114),
        last_move: Color32::from_rgba_premultiplied(70, 96, 128, 105),
        selected: Color32::from_rgba_premultiplied(54, 118, 152, 150),
        check: Color32::from_rgba_premultiplied(168, 36, 36, 155),
        legal_target: Color32::from_rgba_premultiplied(20, 24, 30, 95),
        drag_target: Color32::from_rgba_premultiplied(40, 44, 52, 45),
        coord_on_light: Color32::from_rgb(76, 84, 96),
        coord_on_dark: Color32::from_rgb(212, 218, 226),
        white_piece: Color32::from_rgb(248, 249, 250),
        white_piece_edge: Color32::from_rgba_premultiplied(18, 20, 24, 215),
        black_piece: Color32::from_rgb(26, 28, 32),
        black_piece_edge: Color32::from_rgba_premultiplied(160, 168, 178, 190),
    };

    /// Picks the palette matching the selected board colour theme.
    pub fn for_board_theme(theme: BoardTheme) -> Self {
        match theme {
            BoardTheme::Classic => Self::LIGHT,
            BoardTheme::Emerald => Self::DARK,
            BoardTheme::Graphite => Self::GRAPHITE,
        }
    }
}

/// Screen-space placement of the 8×8 board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardGeometry {
    rect: Rect,
    flipped: bool,
}

impl BoardGeometry {
    /// Creates geometry for a square `rect`; `flipped` puts Black at the bottom.
    pub fn new(rect: Rect, flipped: bool) -> Self {
        Self { rect, flipped }
    }

    /// Outer rectangle of the board.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Side length of a single square in pixels.
    pub fn square_size(&self) -> f32 {
        self.rect.width() / 8.0
    }

    /// Screen column (0 = left) and row (0 = top) of a square.
    pub fn screen_coords(&self, square: Square) -> (usize, usize) {
        let file = square.file().to_u32() as usize;
        let rank = square.rank().to_u32() as usize;
        if self.flipped {
            (7 - file, rank)
        } else {
            (file, 7 - rank)
        }
    }

    /// Screen rectangle of a square.
    pub fn square_rect(&self, square: Square) -> Rect {
        let (col, row) = self.screen_coords(square);
        let size = self.square_size();
        Rect::from_min_size(
            self.rect.min + vec2(col as f32 * size, row as f32 * size),
            Vec2::splat(size),
        )
    }

    /// Centre point of a square.
    pub fn center(&self, square: Square) -> Pos2 {
        self.square_rect(square).center()
    }

    /// Square at a screen position, or `None` when outside the board.
    pub fn square_at(&self, pos: Pos2) -> Option<Square> {
        if !self.rect.contains(pos) {
            return None;
        }
        let size = self.square_size();
        let col = ((pos.x - self.rect.left()) / size).floor().clamp(0.0, 7.0) as usize;
        let row = ((pos.y - self.rect.top()) / size).floor().clamp(0.0, 7.0) as usize;
        let (file, rank) = if self.flipped {
            (7 - col, row)
        } else {
            (col, 7 - row)
        };
        Some(Square::new((rank * 8 + file) as u32))
    }
}

/// One-shot glide animation for a recently moved piece.
#[derive(Clone, Copy, Debug)]
pub struct MoveAnimation {
    pub from: Square,
    pub to: Square,
    pub piece: Piece,
    pub started_at: Instant,
    pub duration: Duration,
}

impl MoveAnimation {
    /// Returns eased progress in `0.0..1.0`, or `None` once finished.
    pub fn progress(&self, now: Instant) -> Option<f32> {
        if self.duration.is_zero() {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.started_at);
        if elapsed >= self.duration {
            return None;
        }
        let t = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        Some(eased)
    }
}

/// Per-frame rendering options for [`show_board`].
#[derive(Clone, Copy, Debug)]
pub struct BoardOptions {
    /// Show the board from Black's perspective.
    pub flipped: bool,
    /// Draw file/rank coordinates in the border squares.
    pub show_coordinates: bool,
    /// Whether the human player may interact with pieces.
    pub interactive: bool,
    /// Origin and destination of the last move, for highlighting.
    pub last_move: Option<(Square, Square)>,
    /// King square to highlight when the side to move is in check.
    pub check_square: Option<Square>,
    /// Active piece glide animation, if any.
    pub animation: Option<MoveAnimation>,
}

impl Default for BoardOptions {
    fn default() -> Self {
        Self {
            flipped: false,
            show_coordinates: true,
            interactive: false,
            last_move: None,
            check_square: None,
            animation: None,
        }
    }
}

/// Paints the board and processes pointer input for the current frame.
///
/// Returns the move (or pending promotion) produced by the player's click or
/// drag gesture, if any. The caller is responsible for applying it to the game.
pub fn show_board(
    ui: &mut Ui,
    position: &Position,
    input: &mut BoardInput,
    options: &BoardOptions,
    palette: &BoardPalette,
) -> BoardInputAction {
    let avail = ui.available_rect_before_wrap();
    let side = avail.width().min(avail.height()).floor().max(120.0);
    let board_rect = Rect::from_min_size(
        pos2(avail.center().x - side * 0.5, avail.top()),
        Vec2::splat(side),
    );
    ui.allocate_rect(
        Rect::from_min_size(avail.min, vec2(avail.width(), side)),
        Sense::hover(),
    );

    let response = ui.interact(
        board_rect,
        ui.scope_id().with("chess_board_surface"),
        Sense::click_and_drag(),
    );
    let geometry = BoardGeometry::new(board_rect, options.flipped);

    let action = input.handle_pointer(&response, position, &geometry, options.interactive);

    if let Some((from, _)) = input.dragging() {
        let piece_movable = position
            .piece_at(from)
            .is_some_and(|piece| piece.color == position.turn());
        if piece_movable {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    } else if let Some(hover) = response.hover_pos().and_then(|pos| geometry.square_at(pos))
        && options.interactive
        && position
            .piece_at(hover)
            .is_some_and(|piece| piece.color == position.turn())
    {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }

    if options
        .animation
        .is_some_and(|anim| anim.progress(Instant::now()).is_some())
    {
        ui.ctx().request_repaint();
    }

    let painter = ui.painter_at(board_rect);
    paint_board(
        &painter,
        position.board(),
        position,
        input,
        &geometry,
        options,
        palette,
    );

    action
}

fn paint_board(
    painter: &Painter,
    board: &Board,
    position: &Position,
    input: &BoardInput,
    geometry: &BoardGeometry,
    options: &BoardOptions,
    palette: &BoardPalette,
) {
    let size = geometry.square_size();

    // 1. Squares.
    for index in 0..64_u32 {
        let square = Square::new(index);
        let (col, row) = geometry.screen_coords(square);
        let rect = geometry.square_rect(square);
        let color = if (col + row) % 2 == 0 {
            palette.light_square
        } else {
            palette.dark_square
        };
        painter.rect_filled(rect, 0.0, color);
    }

    // 2. Last move.
    if let Some((from, to)) = options.last_move {
        painter.rect_filled(geometry.square_rect(from), 0.0, palette.last_move);
        painter.rect_filled(geometry.square_rect(to), 0.0, palette.last_move);
    }

    // 3. Check highlight (stronger towards the king).
    if let Some(king_square) = options.check_square {
        let center = geometry.center(king_square);
        let radius = size * 0.46;
        painter.circle_filled(center, radius, palette.check);
        painter.circle_filled(center, radius * 0.72, palette.check);
    }

    // 4. Selection and legal targets.
    if let Some(selected) = input.selected() {
        painter.rect_filled(geometry.square_rect(selected), 0.0, palette.selected);
    }
    for target in input.legal_targets(position) {
        let rect = geometry.square_rect(target);
        if position.piece_at(target).is_some() {
            let stroke = Stroke::new((size * 0.07).max(3.0), palette.legal_target);
            painter.circle_stroke(rect.center(), size * 0.43, stroke);
        } else {
            painter.circle_filled(rect.center(), size * 0.15, palette.legal_target);
        }
    }
    if let Some((from, pointer)) = input.dragging()
        && let Some(target) = geometry.square_at(pointer)
        && target != from
    {
        painter.rect_filled(geometry.square_rect(target), 0.0, palette.drag_target);
    }

    // 5. Coordinates in the corner squares.
    if options.show_coordinates {
        let pad = (size * 0.045).clamp(3.0, 6.0);
        let coord_size = (size * 0.2).clamp(10.0, 16.0);
        let coord_font = FontId::new(coord_size, FontFamily::Proportional);
        for col in 0..8 {
            let file = if options.flipped { 7 - col } else { col };
            let rank = if options.flipped { 7 } else { 0 };
            let square = Square::new((rank * 8 + file) as u32);
            let rect = geometry.square_rect(square);
            let color = coord_color(file, rank, palette);
            let label = (b'a' + file as u8) as char;
            painter.text(
                rect.left_bottom() + vec2(pad, -pad),
                Align2::LEFT_BOTTOM,
                label,
                coord_font.clone(),
                color,
            );
        }
        for row in 0..8 {
            let file = if options.flipped { 7 } else { 0 };
            let rank = if options.flipped { row } else { 7 - row };
            let square = Square::new((rank * 8 + file) as u32);
            let rect = geometry.square_rect(square);
            let color = coord_color(file, rank, palette);
            let label = (b'1' + rank as u8) as char;
            painter.text(
                rect.left_top() + vec2(pad, pad),
                Align2::LEFT_TOP,
                label,
                coord_font.clone(),
                color,
            );
        }
    }

    // 6. Pieces.
    let dragging = input.dragging().filter(|(from, _)| {
        position
            .piece_at(*from)
            .is_some_and(|piece| piece.color == position.turn())
    });
    let active_anim = options.animation.and_then(|anim| {
        if dragging.is_some_and(|(from, _)| from == anim.to) {
            return None;
        }
        anim.progress(Instant::now())
            .map(|progress| (anim, progress))
    });
    let piece_size = size * 0.86;
    for index in 0..64_u32 {
        let square = Square::new(index);
        if dragging.is_some_and(|(from, _)| from == square) {
            continue;
        }
        if active_anim.is_some_and(|(anim, _)| anim.to == square) {
            continue;
        }
        if let Some(piece) = board.piece_at(square) {
            paint_piece(
                painter,
                geometry.center(square),
                piece_size,
                piece,
                palette,
                1.0,
            );
        }
    }

    // 6b. Gliding piece animation.
    if let Some((anim, t)) = active_anim {
        let from_center = geometry.center(anim.from);
        let to_center = geometry.center(anim.to);
        let center = from_center + (to_center - from_center) * t;
        paint_piece(painter, center, piece_size, anim.piece, palette, 1.0);
    }

    // 7. Dragged piece follows the pointer.
    if let Some((from, pointer)) = dragging
        && let Some(piece) = board.piece_at(from)
    {
        let center = Pos2::new(
            pointer
                .x
                .clamp(geometry.rect().left(), geometry.rect().right()),
            pointer
                .y
                .clamp(geometry.rect().top(), geometry.rect().bottom()),
        );
        paint_piece(painter, center, piece_size * 1.08, piece, palette, 1.0);
    }
}

fn coord_color(file: usize, rank: usize, palette: &BoardPalette) -> Color32 {
    // a1 (file 0, rank 0) is a dark square.
    if (file + rank).is_multiple_of(2) {
        palette.coord_on_dark
    } else {
        palette.coord_on_light
    }
}

/// Draws a chess piece glyph centred at `center` with a contrasting outline.
///
/// Both colours use the filled glyph (`♚`-style) tinted to the piece colour,
/// because the bundled monochrome emoji font renders the outline glyphs very
/// thin at small sizes.
pub fn paint_piece(
    painter: &Painter,
    center: Pos2,
    size: f32,
    piece: Piece,
    palette: &BoardPalette,
    opacity: f32,
) {
    let glyph = piece.role.of(Color::Black).unicode_char().to_string();
    let font = FontId::new(size, FontFamily::Proportional);
    let (fill, edge) = match piece.color {
        Color::White => (palette.white_piece, palette.white_piece_edge),
        Color::Black => (palette.black_piece, palette.black_piece_edge),
    };
    let fill = with_opacity(fill, opacity);
    let edge = with_opacity(edge, opacity);

    let outline = (size * 0.028).max(1.0);
    for (dx, dy) in [
        (-outline, 0.0),
        (outline, 0.0),
        (0.0, -outline),
        (0.0, outline),
        (outline * 0.7, outline * 0.9),
    ] {
        painter.text(
            center + vec2(dx, dy),
            Align2::CENTER_CENTER,
            &glyph,
            font.clone(),
            edge,
        );
    }
    painter.text(center, Align2::CENTER_CENTER, glyph, font, fill);
}

fn with_opacity(color: Color32, opacity: f32) -> Color32 {
    if opacity >= 1.0 {
        return color;
    }
    let factor = opacity.clamp(0.0, 1.0);
    Color32::from_rgba_premultiplied(
        (f32::from(color.r()) * factor) as u8,
        (f32::from(color.g()) * factor) as u8,
        (f32::from(color.b()) * factor) as u8,
        (f32::from(color.a()) * factor) as u8,
    )
}

/// Shows the promotion piece picker modal while a promotion is pending.
///
/// Returns the chosen role once the player clicks a piece. Clicking outside
/// the modal or pressing Escape cancels the promotion.
pub fn show_promotion_modal(
    ctx: &Context,
    input: &mut BoardInput,
    palette: &BoardPalette,
) -> Option<Role> {
    let pending = input.pending_promotion()?;
    let mut chosen = None;

    let modal = Modal::new(Id::unique("chess_promotion_modal")).show(ctx, |ui| {
        ui.set_min_width(300.0);
        ui.vertical_centered(|ui| {
            ui.heading("Превращение пешки");
            ui.label("Выберите фигуру");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                for role in PROMOTION_ROLES {
                    let piece = Piece {
                        color: pending.color,
                        role,
                    };
                    let (rect, response) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::click());
                    let visuals = ui.style().interact(&response);
                    let painter = ui.painter();
                    painter.rect_filled(rect, 8.0, visuals.bg_fill);
                    painter.rect_stroke(rect, 8.0, visuals.bg_stroke, StrokeKind::Inside);
                    paint_piece(painter, rect.center(), 46.0, piece, palette, 1.0);
                    let response = response.on_hover_cursor(CursorIcon::PointingHand);
                    if response.clicked() {
                        chosen = Some(role);
                    }
                }
            });
        });
    });

    if modal.should_close() {
        // The caller resolves the chosen role via `find_move` and then calls
        // `BoardInput::finish_promotion`.
        input.cancel_promotion();
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sq(name: &[u8; 2]) -> Square {
        Square::from_ascii(name).expect("valid square")
    }

    fn geometry(flipped: bool) -> BoardGeometry {
        BoardGeometry::new(
            Rect::from_min_size(pos2(100.0, 50.0), Vec2::splat(800.0)),
            flipped,
        )
    }

    #[test]
    fn geometry_places_squares_from_white_and_black_perspectives() {
        let white = geometry(false);
        assert_eq!(white.screen_coords(sq(b"a8")), (0, 0));
        assert_eq!(white.screen_coords(sq(b"h1")), (7, 7));
        assert_eq!(white.center(sq(b"a8")), pos2(150.0, 100.0));
        assert_eq!(white.center(sq(b"h1")), pos2(850.0, 800.0));

        let black = geometry(true);
        assert_eq!(black.screen_coords(sq(b"h1")), (0, 0));
        assert_eq!(black.screen_coords(sq(b"a8")), (7, 7));
        assert_eq!(black.center(sq(b"h1")), pos2(150.0, 100.0));
    }

    #[test]
    fn square_at_maps_pointer_positions_for_both_perspectives() {
        let white = geometry(false);
        assert_eq!(white.square_at(pos2(100.0, 50.0)), Some(sq(b"a8")));
        assert_eq!(white.square_at(pos2(899.0, 849.0)), Some(sq(b"h1")));
        assert_eq!(white.square_at(pos2(550.0, 450.0)), Some(sq(b"e4")));

        let black = geometry(true);
        assert_eq!(black.square_at(pos2(100.0, 50.0)), Some(sq(b"h1")));
        assert_eq!(black.square_at(pos2(899.0, 849.0)), Some(sq(b"a8")));
        assert_eq!(black.square_at(pos2(550.0, 450.0)), Some(sq(b"d5")));

        assert_eq!(white.square_at(pos2(99.0, 50.0)), None);
        assert_eq!(white.square_at(pos2(500.0, 50.0 + 801.0)), None);
    }

    #[test]
    fn every_square_round_trips_through_geometry() {
        for flipped in [false, true] {
            let geom = geometry(flipped);
            for index in 0..64_u32 {
                let square = Square::new(index);
                let center = geom.center(square);
                assert_eq!(geom.square_at(center), Some(square));
            }
        }
    }

    #[test]
    fn coordinate_colors_follow_square_parity() {
        // a1 is dark, h1 is light, a8 is light.
        assert_eq!(
            coord_color(0, 0, &BoardPalette::DARK),
            BoardPalette::DARK.coord_on_dark
        );
        assert_eq!(
            coord_color(7, 0, &BoardPalette::DARK),
            BoardPalette::DARK.coord_on_light
        );
        assert_eq!(
            coord_color(0, 7, &BoardPalette::DARK),
            BoardPalette::DARK.coord_on_light
        );
    }
}
