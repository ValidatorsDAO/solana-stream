//! What a case file says. The fields are explained in bench/cases/README.md.

use std::path::Path;

use serde::Deserialize;
use tonic::{Code, Status};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub about: String,
    pub service: Service,
    /// How many addresses the client puts in its filters. The server checks it.
    pub addresses: Option<usize>,
    pub streams: Vec<Stream>,
    pub result: Outcome,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Geyser,
    Shredstream,
}

/// What one subscription gets.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub live: u64,
    pub until: u64,
    #[serde(default)]
    pub cut_short: bool,
    pub oldest: Option<u64>,
    #[serde(default)]
    pub refuse_position: bool,
    #[serde(default = "once")]
    pub times: usize,
    #[serde(default)]
    pub shuffled: bool,
    pub per_second: Option<u32>,
    pub end: Option<End>,
}

fn once() -> usize {
    1
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct End {
    pub status: String,
    #[serde(default)]
    pub message: String,
}

/// What the application should end up with.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    /// Inclusive ranges of slots that it must have whole.
    pub slots: Vec<[u64; 2]>,
    /// Whether it must hear that updates may be missing.
    pub missed: bool,
}

/// The names of the gRPC status codes, in the order of their numbers.
const CODES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

impl End {
    /// # Panics
    /// When gRPC has no status of this name.
    pub fn code(&self) -> Code {
        let number = CODES.iter().position(|name| *name == self.status);
        Code::from(number.unwrap_or_else(|| panic!("no gRPC status {}", self.status)) as i32)
    }
}

impl Case {
    /// # Panics
    /// When the file is not a case.
    pub fn read(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        let case: Self = serde_json::from_slice(&std::fs::read(path).unwrap())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(!case.streams.is_empty(), "a case needs a stream");
        case.streams.iter().flat_map(|s| &s.end).for_each(|end| {
            end.code();
        });
        case
    }

    /// The stream of the subscription with this number, from 0. After the last one, a client
    /// that subscribes again gets the last one again.
    pub fn stream(&self, number: usize) -> &Stream {
        &self.streams[number.min(self.streams.len() - 1)]
    }
}

impl Stream {
    /// The slots to send, in order, or the refusal of the position. The texts are those of
    /// the Geyser server.
    pub fn slots(&self, from_slot: Option<u64>) -> Result<Vec<u64>, Status> {
        if let Some(from) = from_slot {
            if self.refuse_position {
                return Err(Status::internal("from_slot is not supported"));
            }
            if let Some(oldest) = self.oldest.filter(|oldest| from < *oldest) {
                return Err(Status::out_of_range(format!(
                    "broadcast from {from} is not available, last available: {oldest}"
                )));
            }
        }
        let first = from_slot.unwrap_or(self.live);
        let mut slots: Vec<_> = (first..=self.until)
            .flat_map(|slot| std::iter::repeat_n(slot, self.times))
            .collect();
        if self.shuffled {
            // Every group of four arrives backwards.
            slots.chunks_mut(4).for_each(<[u64]>::reverse);
        }
        Ok(slots)
    }
}
