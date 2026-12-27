//! `--direct` hands a socket and a pipe to a second process. Windows does that in another way,
//! and Moss does not do it yet.

use moss_sharing_network::Lookup;
use std::fs::File;
use std::io;
use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc;

fn unavailable<T>() -> io::Result<T> {
    Err(io::Error::other(
        "The option --direct is not available on Windows yet.",
    ))
}

pub fn spawn(_: &Path, _: TcpListener, _: u16, _: Lookup) -> io::Result<File> {
    unavailable()
}

pub fn monitor(_: File) -> io::Result<mpsc::Receiver<()>> {
    unavailable()
}

pub fn run() -> io::Result<()> {
    unavailable()
}

pub fn wait_ready(_: mpsc::Receiver<()>) -> io::Result<()> {
    unavailable()
}
