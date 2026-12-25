//! How a second launch talks to the running app: a socket only you can reach.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::{env, fs};

use anyhow::{Context, Result};

fn socket_path() -> PathBuf {
    let dir = env::var_os("XDG_RUNTIME_DIR").map_or_else(env::temp_dir, PathBuf::from);
    dir.join("materialboard.sock")
}

/// The running app, if there is one.
pub fn connect() -> Option<impl Write> {
    UnixStream::connect(socket_path()).ok()
}

/// Everyone who connects from now on.
pub fn listen() -> Result<impl Iterator<Item = impl Read> + Send> {
    let path = socket_path();
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(path).context("cannot create the control socket")?;
    Ok(std::iter::from_fn(move || {
        listener.incoming().find_map(Result::ok)
    }))
}

pub fn hang_up() {
    let _ = fs::remove_file(socket_path());
}
