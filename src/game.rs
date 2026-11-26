//! Game record: positions, moves, SAN notation and end-of-game detection.

use shakmaty::san::SanPlus;
use shakmaty::{Chess, Color, KnownOutcome, Move, Outcome, Position};

use crate::engine::position_hash;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Playing,
    Checkmate(Color),
    Stalemate,
    Insufficient,
    FiftyMoves,
    Repetition,
}

impl Status {
    pub fn is_over(self) -> bool {
        self != Status::Playing
    }

    pub fn heading(self) -> &'static str {
        match self {
            Status::Playing => "",
            Status::Checkmate(_) => "Checkmate",
            Status::Stalemate => "Stalemate",
            Status::Insufficient => "Insufficient Material",
            Status::FiftyMoves => "Fifty-Move Rule",
            Status::Repetition => "Threefold Repetition",
        }
    }

    pub fn result_text(self) -> &'static str {
        match self {
            Status::Playing => "",
            Status::Checkmate(Color::White) => "White wins!",
            Status::Checkmate(Color::Black) => "Black wins!",
            _ => "Draw!",
        }
    }
}

pub struct Game {
    positions: Vec<Chess>,
    moves: Vec<Move>,
    sans: Vec<String>,
    hashes: Vec<u64>,
}

impl Game {
    pub fn new() -> Game {
        let start = Chess::default();
        let h = position_hash(&start);
        Game { positions: vec![start], moves: vec![], sans: vec![], hashes: vec![h] }
    }

    pub fn pos(&self) -> &Chess {
        self.positions.last().unwrap()
    }

    pub fn turn(&self) -> Color {
        self.pos().turn()
    }

    pub fn ply(&self) -> usize {
        self.moves.len()
    }

    pub fn last_move(&self) -> Option<Move> {
        self.moves.last().copied()
    }

    pub fn sans(&self) -> &[String] {
        &self.sans
    }

    /// Hashes of all positions before the current one.
    pub fn history_hashes(&self) -> Vec<u64> {
        let n = self.hashes.len();
        self.hashes[..n - 1].to_vec()
    }

    pub fn is_legal(&self, m: Move) -> bool {
        self.pos().is_legal(m)
    }

    pub fn play(&mut self, m: Move) {
        let mut next = self.pos().clone();
        let san = SanPlus::from_move_and_play_unchecked(&mut next, m);
        let h = position_hash(&next);
        self.positions.push(next);
        self.moves.push(m);
        self.sans.push(san.to_string());
        self.hashes.push(h);
    }

    pub fn undo(&mut self) -> Option<Move> {
        if self.moves.is_empty() {
            return None;
        }
        self.positions.pop();
        self.hashes.pop();
        self.sans.pop();
        self.moves.pop()
    }

    pub fn status(&self) -> Status {
        let pos = self.pos();
        match pos.outcome() {
            Outcome::Known(KnownOutcome::Decisive { winner }) => return Status::Checkmate(winner),
            Outcome::Known(KnownOutcome::Draw) => {
                return if pos.legal_moves().is_empty() {
                    Status::Stalemate
                } else {
                    Status::Insufficient
                };
            }
            Outcome::Unknown => {}
        }
        if pos.halfmoves() >= 100 {
            return Status::FiftyMoves;
        }
        let h = *self.hashes.last().unwrap();
        if self.hashes.iter().filter(|x| **x == h).count() >= 3 {
            return Status::Repetition;
        }
        Status::Playing
    }
}
