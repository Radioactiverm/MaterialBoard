//! What the app needs from the system around it, in the words both systems share.

use crate::os;

pub const APP_ID: &str = "io.github.radioactiverm.MaterialBoard";

/// The mic to use when none was chosen: the system default, unless that is our own.
pub fn default_microphone(mics: &[(String, String)]) -> Option<String> {
    let name = os::system_microphone()?;
    mics.iter()
        .find(|m| m.0 == name)
        .or(mics.first())
        .map(|m| m.0.clone())
}

/// Something missing from this system, and what fixes it.
#[derive(PartialEq, Clone, Debug)]
pub struct Problem {
    pub title: &'static str,
    pub help: &'static str,
    /// To run in a terminal.
    pub command: Option<String>,
    /// Where to download it.
    pub link: Option<&'static str>,
}
