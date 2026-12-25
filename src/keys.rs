//! Which hotkey does what, by name.

use crate::Msg;

pub const STOP_ALL: &str = "stop-all";
pub const MUTE: &str = "mute";

pub fn for_sound(id: u32) -> String {
    format!("sound-{id}")
}

pub fn message_for(id: &str) -> Option<Msg> {
    match id {
        STOP_ALL => Some(Msg::StopAll),
        MUTE => Some(Msg::ToggleMute),
        _ => id.strip_prefix("sound-")?.parse().ok().map(Msg::Trigger),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_ids_map_to_actions() {
        assert!(matches!(message_for("sound-12"), Some(Msg::Trigger(12))));
        assert!(matches!(message_for("stop-all"), Some(Msg::StopAll)));
        assert!(message_for("sound-x").is_none());
        assert!(message_for("other").is_none());
    }
}
