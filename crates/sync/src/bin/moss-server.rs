use std::{env, io, thread};

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let usage = || io::Error::other("Usage: moss-server <folder> <port or IP:port>");
    let folder = args.next().ok_or_else(usage)?;
    let address = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or_else(usage)?;
    if args.next().is_some() {
        return Err(usage());
    }
    let server = moss_sync::Server::start(folder, address)?;
    println!("Moss listening on {}", server.address());
    loop {
        thread::park();
    }
}
