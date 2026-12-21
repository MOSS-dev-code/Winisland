// Modified by MOSS-dev-code, 2026-12;
use std::fmt;

/// A user-facing failure. Messages are fixed Chinese strings so reports never carry
/// paths, URLs, response bodies, or any other data from the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub message: &'static str,
}

impl Failure {
    pub const fn new(code: &'static str, message: &'static str) -> Self {
        Self { code, message }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}
