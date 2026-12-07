//! Printing errors together with their source chain.

use std::error::Error;
use std::iter;

/// Print an error with its whole source chain on one line to stderr.
pub fn print_error(e: &dyn Error) {
    let chain = Vec::from_iter(iter::successors(Some(e), |&e| e.source()).map(ToString::to_string));

    eprintln!("{}", chain.join(": "));
}
