//! What a case file says. The fields are explained in bench/cases/README.md.

use serde::Deserialize;
use tonic::{Code, Status};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub about: String,
    pub service: Service,
    /// How many addresses the client puts in its filter.
    #[serde(default = "one")]
    pub addresses: usize,
    pub streams: Vec<Stream>,
    pub result: Outcome,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Geyser,
    Shredstream,
}

/// What one subscription gets. The first subscription gets the first stream, and so on.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub live: u64,
    pub until: u64,
    pub oldest: Option<u64>,
    #[serde(default)]
    pub refuse_position: bool,
    #[serde(default = "one")]
    pub times: usize,
    #[serde(default)]
    pub shuffled: bool,
    pub then: Then,
}

fn one() -> usize {
    1
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Then {
    Silence,
    Status(String),
}

/// What the application should end up with.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    /// Inclusive ranges of slots, each slot counted once.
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

impl Case {
    /// Reads a case file.
    ///
    /// # Panics
    /// When the file is not a case, or names a status that gRPC does not have.
    pub fn read(path: impl AsRef<std::path::Path>) -> Self {
        let path = path.as_ref();
        let case: Self = serde_json::from_slice(&std::fs::read(path).unwrap())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for stream in &case.streams {
            if let Then::Status(name) = &stream.then {
                assert!(CODES.contains(&name.as_str()), "no gRPC status {name}");
            }
        }
        case
    }
}

impl Stream {
    /// The slots to send, in order, or the refusal of the position.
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

    /// The error that ends the stream, `Ok` for a clean end, or `None` to stay silent.
    pub fn end(&self) -> Option<Result<(), Status>> {
        let Then::Status(name) = &self.then else {
            return None;
        };
        let code = CODES.iter().position(|code| code == name)?;
        Some(match Code::from(code as i32) {
            Code::Ok => Ok(()),
            code => Err(Status::new(code, "the case ends the stream here")),
        })
    }
}
