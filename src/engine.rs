//! A small alpha-beta chess engine built on top of `shakmaty`'s move generator.
//!
//! Iterative deepening, transposition table, quiescence search, MVV-LVA move
//! ordering, killer moves and a tapered piece-square-table evaluation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shakmaty::zobrist::Zobrist64;
use shakmaty::{Chess, Color, EnPassantMode, Move, Position, Role, Square};

const INF: i32 = 1_000_000;
const MATE: i32 = 100_000;

/// How strong the computer plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strength {
    Beginner,
    Casual,
    Intermediate,
    Advanced,
    Expert,
}

impl Strength {
    pub const ALL: [Strength; 5] = [
        Strength::Beginner,
        Strength::Casual,
        Strength::Intermediate,
        Strength::Advanced,
        Strength::Expert,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Strength::Beginner => "Beginner",
            Strength::Casual => "Casual",
            Strength::Intermediate => "Intermediate",
            Strength::Advanced => "Advanced",
            Strength::Expert => "Expert",
        }
    }

    pub fn index(self) -> u32 {
        Strength::ALL.iter().position(|s| *s == self).unwrap() as u32
    }

    pub fn from_index(i: u32) -> Strength {
        Strength::ALL[(i as usize).min(4)]
    }

    /// (max depth, time budget, evaluation noise in centipawns)
    fn params(self) -> (i32, Duration, i32) {
        match self {
            Strength::Beginner => (1, Duration::from_millis(150), 180),
            Strength::Casual => (2, Duration::from_millis(400), 70),
            Strength::Intermediate => (4, Duration::from_millis(900), 20),
            Strength::Advanced => (64, Duration::from_millis(1800), 0),
            Strength::Expert => (64, Duration::from_millis(4000), 0),
        }
    }
}

// Piece-square tables (from white's point of view, a8 first), PeSTO values.
#[rustfmt::skip]
const MG_PAWN: [i32; 64] = [
      0,   0,   0,   0,   0,   0,  0,   0,
     98, 134,  61,  95,  68, 126, 34, -11,
     -6,   7,  26,  31,  65,  56, 25, -20,
    -14,  13,   6,  21,  23,  12, 17, -23,
    -27,  -2,  -5,  12,  17,   6, 10, -25,
    -26,  -4,  -4, -10,   3,   3, 33, -12,
    -35,  -1, -20, -23, -15,  24, 38, -22,
      0,   0,   0,   0,   0,   0,  0,   0,
];
#[rustfmt::skip]
const EG_PAWN: [i32; 64] = [
      0,   0,   0,   0,   0,   0,   0,   0,
    178, 173, 158, 134, 147, 132, 165, 187,
     94, 100,  85,  67,  56,  53,  82,  84,
     32,  24,  13,   5,  -2,   4,  17,  17,
     13,   9,  -3,  -7,  -7,  -8,   3,  -1,
      4,   7,  -6,   1,   0,  -5,  -1,  -8,
     13,   8,   8,  10,  13,   0,   2,  -7,
      0,   0,   0,   0,   0,   0,   0,   0,
];
#[rustfmt::skip]
const MG_KNIGHT: [i32; 64] = [
    -167, -89, -34, -49,  61, -97, -15, -107,
     -73, -41,  72,  36,  23,  62,   7,  -17,
     -47,  60,  37,  65,  84, 129,  73,   44,
      -9,  17,  19,  53,  37,  69,  18,   22,
     -13,   4,  16,  13,  28,  19,  21,   -8,
     -23,  -9,  12,  10,  19,  17,  25,  -16,
     -29, -53, -12,  -3,  -1,  18, -14,  -19,
    -105, -21, -58, -33, -17, -28, -19,  -23,
];
#[rustfmt::skip]
const EG_KNIGHT: [i32; 64] = [
    -58, -38, -13, -28, -31, -27, -63, -99,
    -25,  -8, -25,  -2,  -9, -25, -24, -52,
    -24, -20,  10,   9,  -1,  -9, -19, -41,
    -17,   3,  22,  22,  22,  11,   8, -18,
    -18,  -6,  16,  25,  16,  17,   4, -18,
    -23,  -3,  -1,  15,  10,  -3, -20, -22,
    -42, -20, -10,  -5,  -2, -20, -23, -44,
    -29, -51, -23, -15, -22, -18, -50, -64,
];
#[rustfmt::skip]
const MG_BISHOP: [i32; 64] = [
    -29,   4, -82, -37, -25, -42,   7,  -8,
    -26,  16, -18, -13,  30,  59,  18, -47,
    -16,  37,  43,  40,  35,  50,  37,  -2,
     -4,   5,  19,  50,  37,  37,   7,  -2,
     -6,  13,  13,  26,  34,  12,  10,   4,
      0,  15,  15,  15,  14,  27,  18,  10,
      4,  15,  16,   0,   7,  21,  33,   1,
    -33,  -3, -14, -21, -13, -12, -39, -21,
];
#[rustfmt::skip]
const EG_BISHOP: [i32; 64] = [
    -14, -21, -11,  -8, -7,  -9, -17, -24,
     -8,  -4,   7, -12, -3, -13,  -4, -14,
      2,  -8,   0,  -1, -2,   6,   0,   4,
     -3,   9,  12,   9, 14,  10,   3,   2,
     -6,   3,  13,  19,  7,  10,  -3,  -9,
    -12,  -3,   8,  10, 13,   3,  -7, -15,
    -14, -18,  -7,  -1,  4,  -9, -15, -27,
    -23,  -9, -23,  -5, -9, -16,  -5, -17,
];
#[rustfmt::skip]
const MG_ROOK: [i32; 64] = [
     32,  42,  32,  51, 63,  9,  31,  43,
     27,  32,  58,  62, 80, 67,  26,  44,
     -5,  19,  26,  36, 17, 45,  61,  16,
    -24, -11,   7,  26, 24, 35,  -8, -20,
    -36, -26, -12,  -1,  9, -7,   6, -23,
    -45, -25, -16, -17,  3,  0,  -5, -33,
    -44, -16, -20,  -9, -1, 11,  -6, -71,
    -19, -13,   1,  17, 16,  7, -37, -26,
];
#[rustfmt::skip]
const EG_ROOK: [i32; 64] = [
    13, 10, 18, 15, 12,  12,   8,   5,
    11, 13, 13, 11, -3,   3,   8,   3,
     7,  7,  7,  5,  4,  -3,  -5,  -3,
     4,  3, 13,  1,  2,   1,  -1,   2,
     3,  5,  8,  4, -5,  -6,  -8, -11,
    -4,  0, -5, -1, -7, -12,  -8, -16,
    -6, -6,  0,  2, -9,  -9, -11,  -3,
    -9,  2,  3, -1, -5, -13,   4, -20,
];
#[rustfmt::skip]
const MG_QUEEN: [i32; 64] = [
    -28,   0,  29,  12,  59,  44,  43,  45,
    -24, -39,  -5,   1, -16,  57,  28,  54,
    -13, -17,   7,   8,  29,  56,  47,  57,
    -27, -27, -16, -16,  -1,  17,  -2,   1,
     -9, -26,  -9, -10,  -2,  -4,   3,  -3,
    -14,   2, -11,  -2,  -5,   2,  14,   5,
    -35,  -8,  11,   2,   8,  15,  -3,   1,
     -1, -18,  -9,  10, -15, -25, -31, -50,
];
#[rustfmt::skip]
const EG_QUEEN: [i32; 64] = [
     -9,  22,  22,  27,  27,  19,  10,  20,
    -17,  20,  32,  41,  58,  25,  30,   0,
    -20,   6,   9,  49,  47,  35,  19,   9,
      3,  22,  24,  45,  57,  40,  57,  36,
    -18,  28,  19,  47,  31,  34,  39,  23,
    -16, -27,  15,   6,   9,  17,  10,   5,
    -22, -23, -30, -16, -16, -23, -36, -32,
    -33, -28, -22, -43,  -5, -32, -20, -41,
];
#[rustfmt::skip]
const MG_KING: [i32; 64] = [
    -65,  23,  16, -15, -56, -34,   2,  13,
     29,  -1, -20,  -7,  -8,  -4, -38, -29,
     -9,  24,   2, -16, -20,   6,  22, -22,
    -17, -20, -12, -27, -30, -25, -14, -36,
    -49,  -1, -27, -39, -46, -44, -33, -51,
    -14, -14, -22, -46, -44, -30, -15, -27,
      1,   7,  -8, -64, -43, -16,   9,   8,
    -15,  36,  12, -54,   8, -28,  24,  14,
];
#[rustfmt::skip]
const EG_KING: [i32; 64] = [
    -74, -35, -18, -18, -11,  15,   4, -17,
    -12,  17,  14,  17,  17,  38,  23,  11,
     10,  17,  23,  15,  20,  45,  44,  13,
     -8,  22,  24,  27,  26,  33,  26,   3,
    -18,  -4,  21,  24,  27,  23,   9, -11,
    -19,  -3,  11,  21,  23,  16,   7,  -9,
    -27, -11,   4,  13,  14,   4,  -5, -17,
    -53, -34, -21, -11, -28, -14, -24, -43,
];

const MG_VALUE: [i32; 6] = [82, 337, 365, 477, 1025, 0];
const EG_VALUE: [i32; 6] = [94, 281, 297, 512, 936, 0];
const PHASE_INC: [i32; 6] = [0, 1, 1, 2, 4, 0];

fn role_idx(r: Role) -> usize {
    match r {
        Role::Pawn => 0,
        Role::Knight => 1,
        Role::Bishop => 2,
        Role::Rook => 3,
        Role::Queen => 4,
        Role::King => 5,
    }
}

fn tables(r: Role) -> (&'static [i32; 64], &'static [i32; 64]) {
    match r {
        Role::Pawn => (&MG_PAWN, &EG_PAWN),
        Role::Knight => (&MG_KNIGHT, &EG_KNIGHT),
        Role::Bishop => (&MG_BISHOP, &EG_BISHOP),
        Role::Rook => (&MG_ROOK, &EG_ROOK),
        Role::Queen => (&MG_QUEEN, &EG_QUEEN),
        Role::King => (&MG_KING, &EG_KING),
    }
}

/// Static evaluation from the side to move's perspective.
pub fn evaluate(pos: &Chess) -> i32 {
    let mut mg = [0i32; 2];
    let mut eg = [0i32; 2];
    let mut phase = 0;
    for (sq, piece) in pos.board() {
        let file = u32::from(sq.file()) as usize;
        let rank = u32::from(sq.rank()) as usize;
        let idx = match piece.color {
            Color::White => (7 - rank) * 8 + file,
            Color::Black => rank * 8 + file,
        };
        let ri = role_idx(piece.role);
        let (mgt, egt) = tables(piece.role);
        let c = if piece.color == Color::White { 0 } else { 1 };
        mg[c] += MG_VALUE[ri] + mgt[idx];
        eg[c] += EG_VALUE[ri] + egt[idx];
        phase += PHASE_INC[ri];
    }
    let phase = phase.min(24);
    let (us, them) = if pos.turn() == Color::White { (0, 1) } else { (1, 0) };
    let mg_score = mg[us] - mg[them];
    let eg_score = eg[us] - eg[them];
    // small tempo bonus
    (mg_score * phase + eg_score * (24 - phase)) / 24 + 10
}

fn piece_value(r: Role) -> i32 {
    MG_VALUE[role_idx(r)].max(1) + if r == Role::King { 2000 } else { 0 }
}

fn hash(pos: &Chess) -> u64 {
    let z: Zobrist64 = pos.zobrist_hash(EnPassantMode::Legal);
    z.0
}

#[derive(Clone, Copy)]
enum Bound {
    Exact,
    Lower,
    Upper,
}

#[derive(Clone, Copy)]
struct TtEntry {
    key: u64,
    depth: i32,
    score: i32,
    bound: Bound,
    best: Option<Move>,
}

struct Searcher<'a> {
    tt: Vec<Option<TtEntry>>,
    nodes: u64,
    deadline: Instant,
    stop: &'a AtomicBool,
    aborted: bool,
    path: Vec<u64>,
    history: &'a [u64],
    killers: [[Option<Move>; 2]; 128],
    seed: u64,
    root_best: Option<Move>,
}

impl<'a> Searcher<'a> {
    fn rand(&mut self) -> u64 {
        // xorshift64*
        self.seed ^= self.seed >> 12;
        self.seed ^= self.seed << 25;
        self.seed ^= self.seed >> 27;
        self.seed.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn check_time(&mut self) {
        if self.nodes & 1023 == 0
            && (Instant::now() >= self.deadline || self.stop.load(Ordering::Relaxed))
        {
            self.aborted = true;
        }
    }

    fn order(&self, pos: &Chess, moves: &mut [Move], tt_move: Option<Move>, ply: usize) {
        let _ = pos;
        let killers = self.killers[ply.min(127)];
        moves.sort_by_cached_key(|m| {
            if Some(*m) == tt_move {
                return -10_000_000;
            }
            let mut s = 0;
            if let Some(c) = m.capture() {
                s -= 100_000 + piece_value(c) * 10 - piece_value(m.role()) / 10;
            } else if m.is_en_passant() {
                s -= 100_000 + 1000;
            } else if Some(*m) == killers[0] || Some(*m) == killers[1] {
                s -= 50_000;
            }
            if let Some(p) = m.promotion() {
                s -= 200_000 + piece_value(p);
            }
            s
        });
    }

    fn quiesce(&mut self, pos: &Chess, mut alpha: i32, beta: i32, ply: usize) -> i32 {
        self.nodes += 1;
        self.check_time();
        if self.aborted {
            return 0;
        }
        let in_check = pos.is_check();
        let mut moves = if in_check { pos.legal_moves() } else { pos.capture_moves() };
        if in_check && moves.is_empty() {
            return -MATE + ply as i32;
        }
        if !in_check {
            let stand = evaluate(pos);
            if stand >= beta {
                return stand;
            }
            if stand > alpha {
                alpha = stand;
            }
        }
        self.order(pos, &mut moves, None, ply);
        for m in moves {
            let mut next = pos.clone();
            next.play_unchecked(m);
            let score = -self.quiesce(&next, -beta, -alpha, ply + 1);
            if self.aborted {
                return 0;
            }
            if score >= beta {
                return score;
            }
            if score > alpha {
                alpha = score;
            }
        }
        alpha
    }

    fn is_repetition(&self, h: u64) -> bool {
        // the current position is the last element in `path`
        let n = self.path.len();
        self.path[..n.saturating_sub(1)].iter().rev().skip(1).step_by(2).any(|x| *x == h)
            || self.history.iter().any(|x| *x == h)
    }

    fn negamax(&mut self, pos: &Chess, depth: i32, mut alpha: i32, beta: i32, ply: usize) -> i32 {
        self.nodes += 1;
        self.check_time();
        if self.aborted {
            return 0;
        }
        let h = hash(pos);
        self.path.push(h);
        let r = self.negamax_inner(pos, h, depth, &mut alpha, beta, ply);
        self.path.pop();
        r
    }

    fn negamax_inner(
        &mut self,
        pos: &Chess,
        h: u64,
        depth: i32,
        alpha: &mut i32,
        beta: i32,
        ply: usize,
    ) -> i32 {
        if ply > 0 && (pos.halfmoves() >= 100 || self.is_repetition(h)) {
            return 0;
        }
        let in_check = pos.is_check();
        let depth = if in_check { depth + 1 } else { depth };
        if depth <= 0 {
            return self.quiesce(pos, *alpha, beta, ply);
        }

        let slot = (h as usize) % self.tt.len();
        let mut tt_move = None;
        if let Some(e) = self.tt[slot] {
            if e.key == h {
                tt_move = e.best;
                if ply > 0 && e.depth >= depth {
                    match e.bound {
                        Bound::Exact => return e.score,
                        Bound::Lower if e.score >= beta => return e.score,
                        Bound::Upper if e.score <= *alpha => return e.score,
                        _ => {}
                    }
                }
            }
        }

        let mut moves = pos.legal_moves();
        if moves.is_empty() {
            return if in_check { -MATE + ply as i32 } else { 0 };
        }
        if pos.is_insufficient_material() {
            return 0;
        }

        // Null move pruning
        if !in_check && depth >= 3 && ply > 0 && evaluate(pos) >= beta {
            let has_pieces = pos.board().by_color(pos.turn())
                & !pos.board().pawns()
                & !pos.board().kings();
            if has_pieces.any() {
                if let Ok(null) = pos.clone().swap_turn() {
                    let score = -self.negamax(&null, depth - 3, -beta, -beta + 1, ply + 1);
                    if self.aborted {
                        return 0;
                    }
                    if score >= beta {
                        return beta;
                    }
                }
            }
        }

        self.order(pos, &mut moves, tt_move, ply);
        let orig_alpha = *alpha;
        let mut best = -INF;
        let mut best_move = None;
        for (i, m) in moves.iter().enumerate() {
            let mut next = pos.clone();
            next.play_unchecked(*m);
            let quiet = !m.is_capture() && !m.is_promotion();
            let mut score;
            if i == 0 {
                score = -self.negamax(&next, depth - 1, -beta, -*alpha, ply + 1);
            } else {
                // late move reduction
                let reduce = if quiet && depth >= 3 && i >= 4 && !in_check { 1 } else { 0 };
                score = -self.negamax(&next, depth - 1 - reduce, -*alpha - 1, -*alpha, ply + 1);
                if score > *alpha && score < beta {
                    score = -self.negamax(&next, depth - 1, -beta, -*alpha, ply + 1);
                }
            }
            if self.aborted {
                return 0;
            }
            if score > best {
                best = score;
                best_move = Some(*m);
                if ply == 0 {
                    self.root_best = best_move;
                }
            }
            if score > *alpha {
                *alpha = score;
            }
            if *alpha >= beta {
                if quiet {
                    let k = &mut self.killers[ply.min(127)];
                    if k[0] != Some(*m) {
                        k[1] = k[0];
                        k[0] = Some(*m);
                    }
                }
                break;
            }
        }

        let bound = if best <= orig_alpha {
            Bound::Upper
        } else if best >= beta {
            Bound::Lower
        } else {
            Bound::Exact
        };
        self.tt[slot] = Some(TtEntry { key: h, depth, score: best, bound, best: best_move });
        best
    }
}

/// Searches `pos` and returns the best move found.
///
/// `history` holds the hashes of earlier positions in the game (for
/// repetition detection). `stop` aborts the search early.
pub fn best_move(pos: &Chess, history: &[u64], strength: Strength, stop: Arc<AtomicBool>) -> Option<Move> {
    let legal = pos.legal_moves();
    if legal.is_empty() {
        return None;
    }
    if legal.len() == 1 {
        return Some(legal[0]);
    }
    let (max_depth, budget, noise) = strength.params();
    let start = Instant::now();
    let seed = start.elapsed().as_nanos() as u64
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E3779B97F4A7C15)
        | 1;
    let mut s = Searcher {
        tt: vec![None; 1 << 18],
        nodes: 0,
        deadline: start + budget,
        stop: &stop,
        aborted: false,
        path: Vec::with_capacity(128),
        history,
        killers: [[None; 2]; 128],
        seed,
        root_best: None,
    };
    let mut best = Some(legal[0]);
    if noise > 0 {
        // Weaker levels: score every root move exactly, then pick one at random,
        // weighted towards the better moves.
        let mut scored: Vec<(i32, Move)> = Vec::new();
        for m in legal.iter() {
            let mut next = pos.clone();
            next.play_unchecked(*m);
            s.path.clear();
            s.path.push(hash(pos));
            let sc = -s.negamax(&next, max_depth - 1, -INF, INF, 1);
            if s.aborted {
                break;
            }
            scored.push((sc, *m));
        }
        if let Some(top) = scored.iter().map(|x| x.0).max() {
            let t = noise as f64 / 2.0;
            let weights: Vec<f64> = scored.iter().map(|(sc, _)| (((*sc - top) as f64) / t).exp()).collect();
            let total: f64 = weights.iter().sum();
            let mut r = (s.rand() % 1_000_000) as f64 / 1_000_000.0 * total;
            for (w, (_, m)) in weights.iter().zip(&scored) {
                r -= w;
                if r <= 0.0 {
                    return Some(*m);
                }
            }
            return scored.iter().max_by_key(|x| x.0).map(|x| x.1);
        }
        return best;
    }
    for depth in 1..=max_depth {
        s.root_best = None;
        s.negamax(pos, depth, -INF, INF, 0);
        if s.aborted {
            // keep a partial result only if it searched the previous best first
            if let Some(m) = s.root_best {
                if depth > 1 {
                    best = Some(m);
                }
            }
            break;
        }
        if s.root_best.is_some() {
            best = s.root_best;
        }
        // stop early if we've used half the budget: the next iteration won't finish
        if start.elapsed() > budget / 2 {
            break;
        }
    }
    if std::env::var_os("CHESS_DEBUG").is_some() {
        eprintln!(
            "engine: nodes={} aborted={} elapsed={:?} best={:?}",
            s.nodes,
            s.aborted,
            start.elapsed(),
            best.map(|m| shakmaty::uci::UciMove::from_standard(m).to_string())
        );
    }
    best
}

pub fn position_hash(pos: &Chess) -> u64 {
    hash(pos)
}

#[allow(dead_code)]
pub fn square_name(sq: Square) -> String {
    sq.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::fen::Fen;
    use shakmaty::CastlingMode;

    fn bm(fen: &str, s: Strength) -> String {
        let p: Chess = fen.parse::<Fen>().unwrap().into_position(CastlingMode::Standard).unwrap();
        let m = best_move(&p, &[], s, Arc::new(AtomicBool::new(false))).unwrap();
        shakmaty::san::San::from_move(&p, m).to_string()
    }

    #[test]
    fn takes_hanging_queen() {
        for s in [Strength::Intermediate, Strength::Advanced] {
            assert_eq!(bm("rnb1kbnr/pppp1ppp/8/4p3/3qP3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 0 1", s), "Nxd4");
        }
    }

    #[test]
    fn mate_in_one() {
        assert_eq!(bm("6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1", Strength::Intermediate), "Rd8");
    }

    #[test]
    fn wins_queen_after_game_moves() {
        let mut g = crate::game::Game::new();
        for san in "Nc3 c5 Nd5 Nf6 e4 Qc7".split_whitespace() {
            let m = san.parse::<shakmaty::san::San>().unwrap().to_move(g.pos()).unwrap();
            g.play(m);
        }
        for s in [Strength::Intermediate, Strength::Advanced] {
            let m = best_move(g.pos(), &g.history_hashes(), s, Arc::new(AtomicBool::new(false))).unwrap();
            assert_eq!(shakmaty::san::San::from_move(g.pos(), m).to_string(), "Nxc7");
        }
    }
}
