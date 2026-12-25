//! Key combinations: which ones can be hotkeys, how they are called, and noticing them
//! while you choose. Windows is asked directly, so this works with every keyboard layout.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Which of Ctrl, Alt, Shift and Windows are held, and the key.
pub type Keys = (u32, u32);

const HELD: [(u32, u32, &str); 4] = [
    (MOD_CONTROL.0, VK_CONTROL.0 as u32, "Ctrl"),
    (MOD_ALT.0, VK_MENU.0 as u32, "Alt"),
    (MOD_SHIFT.0, VK_SHIFT.0 as u32, "Shift"),
    (MOD_WIN.0, VK_LWIN.0 as u32, "Win"),
];

/// Keys that nobody types with may stand alone. Others need company, or you could not
/// write that letter any more.
pub fn allowed((held, key): Keys) -> bool {
    let alone = matches!(
        key,
        0x60..=0x6f | 0x70..=0x87 | 0x13 | 0x91 | 0xa6..=0xb7 // number pad, F keys, Pause, Scroll Lock, media
    );
    alone || held & !MOD_SHIFT.0 != 0
}

fn down(key: u32) -> bool {
    // SAFETY: only reads the state of a key.
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

/// The combination held right now, once it has a real key in it.
pub fn pressed() -> Option<Keys> {
    let held = HELD
        .iter()
        .filter(|h| down(h.1))
        .fold(0, |all, h| all | h.0);
    let held = if down(VK_RWIN.0.into()) {
        held | MOD_WIN.0
    } else {
        held
    };
    // Below are mouse buttons. The ranges left out are Shift, Ctrl, Alt and the Windows keys,
    // in general and by side.
    (0x08..=0xfe)
        .filter(|k| !matches!(k, 0x10..=0x12 | 0x5b..=0x5c | 0xa0..=0xa5))
        .find(|k| down(*k))
        .map(|key| (held, key))
}

/// What is printed on the key, in the language of the keyboard.
pub fn describe((held, key): Keys) -> String {
    // SAFETY: only looks up names; the buffer is passed with its length.
    let name = unsafe {
        let code = MapVirtualKeyW(key, MAPVK_VK_TO_VSC_EX);
        let extended = u32::from(code & 0xff00 != 0);
        let mut text = [0u16; 64];
        let length = GetKeyNameTextW(((code & 0xff) << 16 | extended << 24) as i32, &mut text);
        String::from_utf16_lossy(&text[..length.max(0) as usize])
    };
    let name = if name.is_empty() {
        format!("Key {key}")
    } else {
        name
    };
    let held = HELD.iter().filter(|h| held & h.0 != 0).map(|h| h.2);
    held.chain([name.as_str()]).collect::<Vec<_>>().join(" + ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keys_need_company() {
        assert!(!allowed((0, 0x41)));
        assert!(!allowed((MOD_SHIFT.0, 0x41)));
        assert!(allowed((MOD_CONTROL.0, 0x41)));
        assert!(allowed((0, 0x74)), "F5");
        assert!(allowed((0, 0x61)), "number pad 1");
        assert!(!allowed((0, 0x20)), "space");
    }

    #[test]
    fn combinations_have_names() {
        let text = describe((MOD_CONTROL.0 | MOD_ALT.0, 0x74));
        assert!(text.starts_with("Ctrl + Alt + "), "{text}");
    }
}
