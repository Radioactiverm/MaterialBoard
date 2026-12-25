//! A hidden window on its own thread. It owns the icon near the clock and the hotkeys, and
//! Windows tells it when the colours change.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use super::keys::{Keys, describe};
use super::system;
use crate::keys::message_for;
use crate::{Msg, post};

const FROM_ICON: u32 = WM_APP;
const NEW_KEYS: u32 = WM_APP + 1;
const APP_ENDS: u32 = WM_APP + 2;
/// How long the app gets to quit after another program asked it to.
const GRACE: Duration = Duration::from_secs(2);
/// The program's icon, put in by `build.rs`.
const ICON: PCWSTR = PCWSTR(1 as _);
type MenuItem = (&'static str, fn() -> Msg);
const MENU: [MenuItem; 4] = [
    ("Open MaterialBoard", || Msg::Show),
    ("Stop all sounds", || Msg::StopAll),
    ("Mute or unmute my voice", || Msg::ToggleMute),
    ("Quit", || Msg::Quit),
];

/// The app's end of the hidden window.
pub struct Shell {
    window: Handle,
    keys: Sender<BTreeMap<String, Keys>>,
}

#[derive(Clone, Copy)]
struct Handle(HWND);
// SAFETY: used only for PostMessage, which is made to be called from other threads.
unsafe impl Send for Handle {}

impl Shell {
    pub fn register(&self, keys: BTreeMap<String, Keys>) {
        let _ = self.keys.send(keys);
        self.window.post(NEW_KEYS);
    }
    pub fn closer(&self) -> Closer {
        Closer(self.window)
    }
}

impl Handle {
    fn post(self, message: u32) {
        // SAFETY: a window that is gone only makes this fail.
        let _ = unsafe { PostMessageW(Some(self.0), message, WPARAM(0), LPARAM(0)) };
    }
}

/// Takes the icon away when the app ends. Otherwise it stays until the mouse touches it.
pub struct Closer(Handle);

impl Drop for Closer {
    fn drop(&mut self) {
        // SAFETY: a window that is gone only makes this fail. Sending waits until it closed.
        unsafe { SendMessageW(self.0.0, APP_ENDS, None, None) };
    }
}

struct State {
    keys: Receiver<BTreeMap<String, Keys>>,
    /// The number in each is what Windows reports when it is pressed.
    registered: Vec<String>,
    /// Sent to everybody when the taskbar starts again and has lost all icons.
    taskbar_created: u32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn start() -> Result<Shell> {
    let (keys, new_keys) = mpsc::channel();
    let (opened, window) = mpsc::channel();
    thread::spawn(move || {
        // SAFETY: the window is made, used and destroyed on this thread.
        let made = unsafe { make_window(new_keys) };
        let ok = made.is_ok();
        let _ = opened.send(made.map(Handle));
        if !ok {
            return;
        }
        let mut message = MSG::default();
        // SAFETY: the pointer is valid during each call. Zero and -1 both mean the end.
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
            // SAFETY: the message comes from the call above.
            unsafe { DispatchMessageW(&message) };
        }
    });
    let window = window.recv().expect("the thread always answers")?;
    Ok(Shell { window, keys })
}

unsafe fn make_window(keys: Receiver<BTreeMap<String, Keys>>) -> Result<HWND> {
    unsafe {
        let program = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: program.into(),
            lpszClassName: w!("MaterialBoardShell"),
            ..Default::default()
        };
        RegisterClassW(&class);
        STATE.set(Some(State {
            keys,
            registered: vec![],
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        }));
        // An ordinary window that is never shown: message-only ones do not hear about
        // changed colours or a new taskbar.
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("MaterialBoard background"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(program.into()),
            None,
        )?;
        add_icon(window);
        post(Msg::Desktop(system::look()));
        Ok(window)
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            FROM_ICON => match l.0 as u32 & 0xffff {
                WM_LBUTTONUP => post(Msg::Show),
                WM_RBUTTONUP => open_menu(window),
                _ => {}
            },
            WM_HOTKEY => {
                let action = STATE.with_borrow(|s| {
                    let registered = &s.as_ref()?.registered;
                    registered.get(w.0).and_then(|action| message_for(action))
                });
                if let Some(msg) = action {
                    post(msg);
                }
            }
            NEW_KEYS => STATE.with_borrow_mut(|s| {
                if let Some(s) = s
                    && let Some(keys) = s.keys.try_iter().last()
                {
                    s.registered = register(window, s.registered.len(), keys);
                }
            }),
            WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
                post(Msg::Desktop(system::look()));
            }
            // An installer or the Task Manager wants the app gone. They close every window, also
            // the one that wakes the interface, so asking it to quit may go unheard.
            WM_CLOSE => {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon(window));
                post(Msg::Quit);
                thread::spawn(|| {
                    thread::sleep(GRACE);
                    std::process::exit(0);
                });
            }
            APP_ENDS => {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon(window));
                let _ = DestroyWindow(window);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => {
                let taskbar = STATE.with_borrow(|s| s.as_ref().map(|s| s.taskbar_created));
                if taskbar == Some(message) {
                    add_icon(window);
                }
                return DefWindowProcW(window, message, w, l);
            }
        }
        LRESULT(0)
    }
}

/// Replaces all hotkeys. Says which ones another program already has.
unsafe fn register(window: HWND, old: usize, keys: BTreeMap<String, Keys>) -> Vec<String> {
    let mut taken = vec![];
    unsafe {
        for id in 0..old {
            let _ = UnregisterHotKey(Some(window), id as i32);
        }
        for (id, (held, key)) in keys.values().enumerate() {
            let held = HOT_KEY_MODIFIERS(*held) | MOD_NOREPEAT;
            if RegisterHotKey(Some(window), id as i32, held, *key).is_err() {
                taken.push(describe((held.0 & !MOD_NOREPEAT.0, *key)));
            }
        }
    }
    if !taken.is_empty() {
        post(Msg::HotkeysFailed(format!(
            "another program already uses {}",
            taken.join(", ")
        )));
    }
    keys.into_keys().collect()
}

fn icon(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

unsafe fn add_icon(window: HWND) {
    let mut data = icon(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = FROM_ICON;
    for (to, from) in data.szTip.iter_mut().zip("MaterialBoard".encode_utf16()) {
        *to = from;
    }
    unsafe {
        let program = GetModuleHandleW(None).ok().map(Into::into);
        data.hIcon = LoadIconW(program, ICON)
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default();
        // At login the taskbar may not be there yet; it calls for the icon once it is.
        let _ = Shell_NotifyIconW(NIM_ADD, &data);
    }
}

unsafe fn open_menu(window: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for (i, (label, _)) in MENU.iter().enumerate() {
            if i == MENU.len() - 1 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(menu, MF_STRING, i + 1, &HSTRING::from(*label));
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu stays open when you click somewhere else.
        let _ = SetForegroundWindow(window);
        let picked = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            None,
            window,
            None,
        );
        let _ = DestroyMenu(menu);
        if let Some((_, make)) = (picked.0 as usize).checked_sub(1).and_then(|i| MENU.get(i)) {
            post(make());
        }
    }
}
