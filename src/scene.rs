//! Visual state of the board: animated pieces, camera and highlights.

use glam::{Mat4, Quat, Vec3};
use shakmaty::{Board, CastlingSide, Color, File, Move, Piece, Rank, Role, Square};

pub const SQ: f32 = 0.058;
pub const BOARD_Y: f32 = 0.014;

pub fn square_center(sq: Square) -> Vec3 {
    let f = u32::from(sq.file()) as f32;
    let r = u32::from(sq.rank()) as f32;
    Vec3::new((f - 3.5) * SQ, BOARD_Y, (3.5 - r) * SQ)
}

pub fn square_at(p: Vec3) -> Option<Square> {
    let f = (p.x / SQ + 4.0).floor();
    let r = (4.0 - p.z / SQ).floor();
    if (0.0..8.0).contains(&f) && (0.0..8.0).contains(&r) {
        Some(Square::from_coords(File::new(f as u32), Rank::new(r as u32)))
    } else {
        None
    }
}

/// Height of each piece model (for picking).
/// How much bigger than the source models the pieces are drawn.
pub const PIECE_SCALE: f32 = 1.3;

pub fn piece_height(role: Role) -> f32 {
    PIECE_SCALE * match role {
        Role::Pawn => 0.045,
        Role::Knight => 0.065,
        Role::Bishop => 0.07,
        Role::Rook => 0.055,
        Role::Queen => 0.085,
        Role::King => 0.095,
    }
}

pub fn piece_radius(role: Role) -> f32 {
    PIECE_SCALE * match role {
        Role::Pawn => 0.0125,
        Role::Knight => 0.016,
        Role::Bishop => 0.016,
        Role::Rook => 0.0155,
        Role::Queen => 0.017,
        Role::King => 0.0172,
    }
}

// ---------------------------------------------------------------- matrices

pub fn look_at(eye: Vec3, center: Vec3, up: Vec3) -> Mat4 {
    let f = (center - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    Mat4::from_cols(
        glam::Vec4::new(s.x, u.x, -f.x, 0.0),
        glam::Vec4::new(s.y, u.y, -f.y, 0.0),
        glam::Vec4::new(s.z, u.z, -f.z, 0.0),
        glam::Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fov_y * 0.5).tan();
    let nf = 1.0 / (near - far);
    Mat4::from_cols(
        glam::Vec4::new(f / aspect, 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, f, 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, (far + near) * nf, -1.0),
        glam::Vec4::new(0.0, 0.0, 2.0 * far * near * nf, 0.0),
    )
}

pub fn ortho(l: f32, r: f32, b: f32, t: f32, n: f32, f: f32) -> Mat4 {
    Mat4::from_cols(
        glam::Vec4::new(2.0 / (r - l), 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, 2.0 / (t - b), 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, -2.0 / (f - n), 0.0),
        glam::Vec4::new(-(r + l) / (r - l), -(t + b) / (t - b), -(f + n) / (f - n), 1.0),
    )
}

// ---------------------------------------------------------------- easing

pub fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

pub fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

pub fn ease_out_bounce(t: f32) -> f32 {
    let n1 = 7.5625;
    let d1 = 2.75;
    if t < 1.0 / d1 {
        n1 * t * t
    } else if t < 2.0 / d1 {
        let t = t - 1.5 / d1;
        n1 * t * t + 0.75
    } else if t < 2.5 / d1 {
        let t = t - 2.25 / d1;
        n1 * t * t + 0.9375
    } else {
        let t = t - 2.625 / d1;
        n1 * t * t + 0.984375
    }
}

fn progress(now: f64, start: f64, dur: f64) -> f32 {
    if dur <= 0.0 { 1.0 } else { ((now - start) / dur).clamp(0.0, 1.0) as f32 }
}

// ---------------------------------------------------------------- pieces

#[derive(Clone, Copy)]
struct Motion {
    from: Vec3,
    to: Vec3,
    start: f64,
    dur: f64,
    arc: f32,
    bounce: bool,
}

#[derive(Clone, Copy)]
struct Fade {
    start: f64,
    dur: f64,
    from: f32,
    to: f32,
    sink: bool,
}

#[derive(Clone)]
pub struct VPiece {
    pub piece: Piece,
    /// Square the piece logically stands on (None while it is being removed).
    pub sq: Option<Square>,
    pub pos: Vec3,
    pub alpha: f32,
    pub scale: f32,
    /// Extra height (selection lift / drag)
    pub lift: f32,
    pub lift_target: f32,
    /// Position override while dragging.
    pub drag_pos: Option<Vec3>,
    motion: Option<Motion>,
    fade: Option<Fade>,
    promote: Option<(Role, f64)>,
    topple: Option<f64>,
    topple_angle: f32,
    sink: f32,
    dead: bool,
}

impl VPiece {
    fn new(piece: Piece, sq: Square) -> VPiece {
        VPiece {
            piece,
            sq: Some(sq),
            pos: square_center(sq),
            alpha: 1.0,
            scale: 1.0,
            lift: 0.0,
            lift_target: 0.0,
            drag_pos: None,
            motion: None,
            fade: None,
            promote: None,
            topple: None,
            topple_angle: 0.0,
            sink: 0.0,
            dead: false,
        }
    }

    pub fn render_pos(&self) -> Vec3 {
        self.drag_pos.unwrap_or(self.pos) + Vec3::Y * (self.lift - self.sink)
    }

    pub fn model_matrix(&self) -> Mat4 {
        let p = self.render_pos();
        // Knights face the opponent.
        let yaw = match self.piece.color {
            Color::White => 0.0,
            Color::Black => std::f32::consts::PI,
        };
        let base = Mat4::from_translation(p);
        let topple = if self.topple_angle != 0.0 {
            // fall over sideways around the base edge
            let r = piece_radius(self.piece.role);
            let pivot = Vec3::new(r, 0.0, 0.0);
            Mat4::from_translation(pivot)
                * Mat4::from_quat(Quat::from_rotation_z(-self.topple_angle))
                * Mat4::from_translation(-pivot)
        } else {
            Mat4::IDENTITY
        };
        base * topple * Mat4::from_rotation_y(yaw) * Mat4::from_scale(Vec3::splat(self.scale * PIECE_SCALE))
    }

    pub fn busy(&self) -> bool {
        self.motion.is_some() || self.fade.is_some() || self.promote.is_some()
    }
}

// ---------------------------------------------------------------- camera

pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub target_yaw: f32,
    pub target_pitch: f32,
    pub target_dist: f32,
}

impl Camera {
    pub fn new() -> Camera {
        Camera {
            // start slightly turned and far away for an intro sweep
            yaw: -0.9,
            pitch: 1.25,
            dist: 1.6,
            target_yaw: 0.0,
            target_pitch: 55f32.to_radians(),
            target_dist: 0.98,
        }
    }

    pub fn update(&mut self, dt: f32) {
        let k = 1.0 - (-dt * 5.0).exp();
        self.yaw += (self.target_yaw - self.yaw) * k;
        self.pitch += (self.target_pitch - self.pitch) * k;
        self.dist += (self.target_dist - self.dist) * k;
    }

    pub fn settled(&self) -> bool {
        (self.target_yaw - self.yaw).abs() < 1e-3
            && (self.target_pitch - self.pitch).abs() < 1e-3
            && (self.target_dist - self.dist).abs() < 1e-3
    }

    pub fn eye(&self) -> Vec3 {
        let c = self.pitch.cos();
        Vec3::new(self.yaw.sin() * c, self.pitch.sin(), self.yaw.cos() * c) * self.dist
            + self.focus()
    }

    pub fn focus(&self) -> Vec3 {
        // aim slightly towards the viewer so the near edge isn't cropped
        Vec3::new(self.yaw.sin() * 0.025, BOARD_Y, self.yaw.cos() * 0.025)
    }

    pub fn view(&self) -> Mat4 {
        look_at(self.eye(), self.focus(), Vec3::Y)
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        // keep the board in frame on narrow windows
        let half = 0.3153f32.max(0.40 / aspect);
        let fov = 2.0 * half.atan();
        perspective(fov, aspect, 0.02, 20.0)
    }

    /// Rotate to face the given side, keeping the shortest path.
    pub fn face(&mut self, color: Color) {
        let want = if color == Color::White { 0.0 } else { std::f32::consts::PI };
        let tau = std::f32::consts::TAU;
        let mut diff = (want - self.target_yaw) % tau;
        if diff > std::f32::consts::PI {
            diff -= tau;
        } else if diff < -std::f32::consts::PI {
            diff += tau;
        }
        self.target_yaw += diff;
    }
}

// ---------------------------------------------------------------- highlights

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Fill,
    Outline,
    Glow,
}

#[derive(Clone, Copy)]
pub struct Highlight {
    pub sq: Square,
    pub color: [f32; 4],
    pub mark: Mark,
}

// ---------------------------------------------------------------- scene

pub struct Scene {
    pub pieces: Vec<VPiece>,
    pub camera: Camera,
    pub speed: f64,
}

impl Scene {
    pub fn new(board: &Board, now: f64) -> Scene {
        let mut s = Scene { pieces: vec![], camera: Camera::new(), speed: 1.0 };
        s.spawn_all(board, now, 0.35);
        s
    }

    fn spawn_all(&mut self, board: &Board, now: f64, delay: f64) {
        for (i, (sq, piece)) in board.into_iter().enumerate() {
            let mut v = VPiece::new(piece, sq);
            let start = now + delay + i as f64 * 0.025;
            v.drop_in(start, 0.65 * self.speed);
            self.pieces.push(v);
        }
    }

    pub fn piece_on(&self, sq: Square) -> Option<usize> {
        self.pieces.iter().position(|p| p.sq == Some(sq) && !p.dead)
    }

    pub fn animating(&self) -> bool {
        self.pieces.iter().any(|p| p.busy() || (p.lift - p.lift_target).abs() > 1e-4)
            || self.pieces.iter().any(|p| p.topple.is_some() && p.topple_angle < 1.40)
    }

    pub fn moving(&self) -> bool {
        self.pieces.iter().any(|p| p.busy())
    }

    pub fn stand_up_all(&mut self) {
        for p in &mut self.pieces {
            p.topple = None;
            p.topple_angle = 0.0;
        }
    }

    pub fn topple_king(&mut self, color: Color, now: f64) {
        for p in &mut self.pieces {
            if p.piece == (Piece { color, role: Role::King }) && p.sq.is_some() {
                p.topple = Some(now + 0.5 * self.speed);
            }
        }
    }

    /// Animate the visual pieces to match `board`. `hint` is the move that was
    /// just played (if any) so the moving piece is tracked precisely.
    pub fn sync(&mut self, board: &Board, hint: Option<Move>, now: f64) {
        let speed = self.speed;
        self.stand_up_all();
        let mut targets: Vec<(Square, Piece)> = board.into_iter().collect();
        let mut matched = vec![false; self.pieces.len()];
        let mut capture_delay = 0.0;

        let assign = |pieces: &mut Vec<VPiece>,
                          matched: &mut Vec<bool>,
                          targets: &mut Vec<(Square, Piece)>,
                          idx: usize,
                          to: Square,
                          knight_jump: bool|
         -> f64 {
            matched[idx] = true;
            let tpiece = targets.iter().find(|(s, _)| *s == to).map(|t| t.1);
            targets.retain(|(s, _)| *s != to);
            let p = &mut pieces[idx];
            let dur = p.move_to(to, now, speed, knight_jump);
            if let Some(tp) = tpiece {
                if tp != p.piece {
                    p.promote = Some((tp.role, now + dur));
                }
            }
            dur
        };

        if let Some(m) = hint {
            match m {
                Move::Castle { king, rook } => {
                    let color = if king.rank() == Rank::First { Color::White } else { Color::Black };
                    let side = if rook.file() > king.file() { CastlingSide::KingSide } else { CastlingSide::QueenSide };
                    if let Some(k) = self.alive_on(king, &matched) {
                        assign(&mut self.pieces, &mut matched, &mut targets, k, side.king_to(color), false);
                    }
                    if let Some(r) = self.alive_on(rook, &matched) {
                        let d = assign(&mut self.pieces, &mut matched, &mut targets, r, side.rook_to(color), false);
                        // rook starts a little later for a nicer feel
                        if let Some(mo) = self.pieces[r].motion.as_mut() {
                            mo.start += 0.2 * speed;
                            let _ = d;
                        }
                    }
                }
                _ => {
                    if let Some(from) = m.from() {
                        if let Some(i) = self.alive_on(from, &matched) {
                            let knight = m.role() == Role::Knight;
                            capture_delay =
                                assign(&mut self.pieces, &mut matched, &mut targets, i, m.to(), knight) * 0.8;
                        }
                    }
                }
            }
        }

        // pieces that did not move
        for (i, p) in self.pieces.iter().enumerate() {
            if matched[i] || p.sq.is_none() || p.dead {
                continue;
            }
            if let Some(pos) = targets.iter().position(|(s, pc)| Some(*s) == p.sq && *pc == p.piece) {
                matched[i] = true;
                targets.remove(pos);
            }
        }

        // pieces that moved somewhere else: nearest match of same kind
        let mut remaining = std::mem::take(&mut targets);
        remaining.sort_by_key(|(s, _)| u32::from(*s));
        for (sq, piece) in remaining.clone() {
            let dest = square_center(sq);
            let best = self
                .pieces
                .iter()
                .enumerate()
                .filter(|(i, p)| !matched[*i] && p.sq.is_some() && !p.dead && p.piece == piece)
                .min_by(|a, b| {
                    a.1.pos.distance(dest).partial_cmp(&b.1.pos.distance(dest)).unwrap()
                })
                .map(|(i, _)| i);
            if let Some(i) = best {
                matched[i] = true;
                let jump = piece.role == Role::Knight;
                self.pieces[i].move_to(sq, now, speed, jump);
                remaining.retain(|(s, _)| *s != sq);
            }
        }

        // leftovers disappear
        for (i, p) in self.pieces.iter_mut().enumerate() {
            if !matched[i] && p.sq.is_some() && !p.dead {
                p.sq = None;
                p.fade = Some(Fade {
                    start: now + capture_delay,
                    dur: 0.6 * speed,
                    from: p.alpha,
                    to: 0.0,
                    sink: true,
                });
            }
        }

        // new pieces appear
        for (k, (sq, piece)) in remaining.into_iter().enumerate() {
            let mut v = VPiece::new(piece, sq);
            v.drop_in(now + 0.1 * speed + k as f64 * 0.03, 0.55 * speed);
            self.pieces.push(v);
        }
    }

    /// Reset to a new board with pieces flying home.
    pub fn reset(&mut self, board: &Board, now: f64) {
        self.stand_up_all();
        self.sync(board, None, now);
    }

    fn alive_on(&self, sq: Square, matched: &[bool]) -> Option<usize> {
        self.pieces
            .iter()
            .enumerate()
            .position(|(i, p)| p.sq == Some(sq) && !p.dead && !matched[i])
    }

    pub fn update(&mut self, now: f64, dt: f32) {
        self.camera.update(dt);
        let speed = self.speed;
        for p in &mut self.pieces {
            // lift spring
            let k = 1.0 - (-dt * 18.0).exp();
            p.lift += (p.lift_target - p.lift) * k;

            if let Some(m) = p.motion {
                if now >= m.start {
                    let t = progress(now, m.start, m.dur);
                    let e = ease_in_out_cubic(t);
                    let mut pos = m.from.lerp(m.to, e);
                    pos.y += m.arc * (std::f32::consts::PI * t).sin();
                    if m.bounce && t > 0.85 {
                        // tiny settle
                        let s = (t - 0.85) / 0.15;
                        pos.y += 0.002 * (s * std::f32::consts::PI).sin();
                    }
                    p.pos = pos;
                    if t >= 1.0 {
                        p.pos = m.to;
                        p.motion = None;
                    }
                }
            }
            if let Some(f) = p.fade {
                if now >= f.start {
                    let t = progress(now, f.start, f.dur);
                    p.alpha = f.from + (f.to - f.from) * ease_out_cubic(t);
                    if f.sink {
                        p.sink = 0.02 * t * t;
                        p.scale = 1.0 - 0.25 * ease_out_cubic(t);
                    }
                    if t >= 1.0 {
                        p.fade = None;
                        if f.to <= 0.0 {
                            p.dead = true;
                        }
                    }
                }
            }
            if let Some((role, at)) = p.promote {
                let dur = 0.7 * speed;
                if now >= at {
                    let t = progress(now, at, dur);
                    if t < 0.5 {
                        p.scale = 1.0 - ease_in_out_cubic(t * 2.0);
                    } else {
                        p.piece.role = role;
                        p.scale = ease_out_back((t - 0.5) * 2.0);
                    }
                    if t >= 1.0 {
                        p.scale = 1.0;
                        p.promote = None;
                    }
                }
            }
            if let Some(start) = p.topple {
                let t = progress(now, start, 0.9 * speed);
                p.topple_angle = 1.42 * ease_out_bounce(t);
            }
        }
        self.pieces.retain(|p| !p.dead);
    }

    /// Return a dragged piece to its square.
    pub fn snap_back(&mut self, idx: usize, now: f64) {
        let speed = self.speed;
        if let Some(p) = self.pieces.get_mut(idx) {
            if let Some(sq) = p.sq {
                p.move_to(sq, now, speed * 0.6, false);
            }
        }
    }

    pub fn set_lift(&mut self, idx: Option<usize>) {
        for (i, p) in self.pieces.iter_mut().enumerate() {
            p.lift_target = if Some(i) == idx { 0.012 } else { 0.0 };
        }
    }
}

impl VPiece {
    fn drop_in(&mut self, start: f64, dur: f64) {
        let to = self.pos;
        self.alpha = 0.0;
        self.pos = to + Vec3::Y * 0.12;
        self.motion = Some(Motion { from: to + Vec3::Y * 0.12, to, start, dur, arc: 0.0, bounce: true });
        self.fade = Some(Fade { start, dur: dur * 0.5, from: 0.0, to: 1.0, sink: false });
    }

    /// Returns the duration of the animation.
    fn move_to(&mut self, sq: Square, now: f64, speed: f64, jump: bool) -> f64 {
        let from = self.drag_pos.take().map(|d| Vec3::new(d.x, self.pos.y, d.z)).unwrap_or(self.pos);
        let to = square_center(sq);
        let dist = from.distance(to);
        let dur = (0.55 + 0.1 * (dist / SQ).min(6.0) as f64) * speed;
        let arc = if jump { 0.045 } else { (0.008 + dist * 0.06).min(0.03) };
        self.sq = Some(sq);
        self.motion = Some(Motion { from, to, start: now, dur, arc, bounce: true });
        self.pos = from;
        dur
    }
}
