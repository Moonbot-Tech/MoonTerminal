//! A run a connected core makes: the same library, reached over MoonProto.
//!
//! The core takes the request [`crate::session`] gives the library here, byte for byte; the
//! transport frames the history and the run's key itself, so what it needs of this crate is the
//! rows ([`crate::request::Source::wire`]), the conditions after them, and the reading of the
//! answer. It is the way of a program that cannot load the library: the station is a static musl
//! binary, and the library asks for glibc.

use crate::pool::{Answers, Job};
use crate::reply::{self, Malformed};
use crate::request::{self, InputError};

/// The conditions of a job, as they follow its history in a request.
pub fn conditions(job: &Job) -> Result<Vec<u8>, InputError> {
    request::encode_batch(&job.setup, &job.variants.iter().collect::<Vec<_>>())
}

/// Read the answer of a job.
///
/// Args:
///     job: What was asked.
///     answers: The first of the reply's three sections; in a batch the others are empty.
pub fn answers(job: &Job, answers: &[u8]) -> Result<Answers, Malformed> {
    reply::batch_of(answers, job.variants.len())
}
