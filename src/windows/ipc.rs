//! How a second launch talks to the running app: a named pipe that only you can write to.

use std::env;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::Pipes::*;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::HSTRING;

fn name() -> String {
    let user = env::var("USERNAME").unwrap_or_default();
    format!(r"\\.\pipe\materialboard-{user}")
}

/// The running app, if there is one.
pub fn connect() -> Option<impl Write> {
    // The app has two ends open at most, so while both are taken it is busy, not gone.
    let pipe = (0..20).find_map(|_| {
        let pipe = OpenOptions::new().write(true).open(name());
        match pipe {
            Err(e) if e.raw_os_error() == Some(231) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
                None
            }
            other => Some(other.ok()),
        }
    })??;
    // The window may only come to the front if the program you just started allows it.
    // SAFETY: no pointers are passed.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    Some(pipe)
}

fn open_end(first: bool) -> windows::core::Result<OwnedHandle> {
    let first = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        FILE_FLAGS_AND_ATTRIBUTES(0)
    };
    // SAFETY: the name lives through the call, and the new handle has no other owner.
    // Without a security description only you, and administrators, may write to the pipe.
    unsafe {
        let pipe = CreateNamedPipeW(
            &HSTRING::from(name()),
            PIPE_ACCESS_INBOUND | first,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            0,
            4096,
            0,
            None,
        );
        if pipe.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        Ok(OwnedHandle::from_raw_handle(pipe.0))
    }
}

/// Everyone who connects from now on.
pub fn listen() -> Result<impl Iterator<Item = impl Read> + Send> {
    let mut next = Some(open_end(true).context("cannot listen for other launches")?);
    Ok(std::iter::from_fn(move || {
        loop {
            let pipe = File::from(next.take()?);
            let handle = HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&pipe));
            // SAFETY: the handle is open for as long as `pipe` lives.
            let connected = unsafe { ConnectNamedPipe(handle, None) };
            // A new end before this one is read, so nobody finds the app missing.
            next = open_end(false).ok();
            match connected {
                Ok(()) => return Some(pipe),
                Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => return Some(pipe),
                Err(_) => {}
            }
        }
    }))
}

/// Pipes vanish with the program.
pub fn hang_up() {}
