//! What a system does with a TCP socket whose time limit passes, or that closes with unread data.
//! Only for finding out: rustc -O sockets.rs && ./sockets
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (b, _) = listener.accept().unwrap();
    for s in [&a, &b] {
        s.set_nodelay(true).unwrap();
    }
    (a, b)
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn is_late(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

/// Byte number i of the stream. Its period is no power of two, so any loss shows.
fn byte(i: u64) -> u8 {
    (i % 251) as u8
}

fn first_wrong(bytes: &[u8]) -> Option<usize> {
    (0..bytes.len()).find(|&i| bytes[i] != byte(i as u64))
}

/// Reads with a limit of 1 ms go on after each limit.
fn reads(rounds: u64) {
    let (mut a, mut b) = pair();
    b.set_read_timeout(Some(ms(1))).unwrap();
    let writer = thread::spawn(move || {
        let (mut sent, mut seed) = (0_u64, 7_u64);
        for _ in 0..rounds {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let size = 1 + (seed >> 40) % 3000;
            let part: Vec<u8> = (sent..sent + size).map(byte).collect();
            a.write_all(&part).unwrap();
            sent += size;
            // Around the limit of the other end.
            let pause = Instant::now() + Duration::from_micros(200 + (seed >> 20) % 2600);
            while Instant::now() < pause {
                std::hint::spin_loop();
            }
        }
        sent
    });
    let (mut got, mut buffer, mut late) = (Vec::new(), [0; 8192], 0);
    let error = loop {
        match b.read(&mut buffer) {
            Ok(0) => break None,
            Ok(n) => got.extend(&buffer[..n]),
            Err(e) if is_late(&e) => late += 1,
            Err(e) => break Some(e),
        }
    };
    let sent = writer.join().unwrap();
    println!("reads: {late} limits, sent {sent}, got {}, first wrong {:?}, error {error:?}", got.len(), first_wrong(&got));
}

/// Writes with a limit send the same bytes again after each limit, to a slow reader.
fn writes(limit: Duration, rounds: usize) {
    let (mut a, mut b) = pair();
    a.set_write_timeout(Some(limit)).unwrap();
    let reader = thread::spawn(move || {
        let (mut got, mut buffer) = (Vec::new(), vec![0; 256 * 1024]);
        loop {
            thread::sleep(3 * limit);
            // Take enough that the other end can go on.
            for _ in 0..4 {
                match b.read(&mut buffer) {
                    Ok(0) => return (got, None),
                    Ok(n) => got.extend(&buffer[..n]),
                    Err(e) => return (got, Some(e)),
                }
            }
        }
    });
    let (mut sent, mut late, mut partial) = (0_u64, 0, 0);
    for _ in 0..rounds {
        let part: Vec<u8> = (sent..sent + 64 * 1024).map(byte).collect();
        let mut left = &part[..];
        while !left.is_empty() {
            match a.write(left) {
                Ok(n) => {
                    partial += usize::from(n < left.len());
                    sent += n as u64;
                    left = &left[n..];
                }
                Err(e) if is_late(&e) => late += 1,
                Err(e) => panic!("{e}"),
            }
        }
    }
    drop(a);
    let (got, error) = reader.join().unwrap();
    println!("writes ({limit:?}): {late} limits, {partial} partial, sent {sent}, got {}, first wrong {:?}, error {error:?}", got.len(), first_wrong(&got));
}

/// The last words before a close, while the other end has said something that nobody has read.
fn last_words(shut: bool, wait: bool) {
    let mut read = 0;
    let mut errors = Vec::new();
    for _ in 0..50 {
        let (mut a, mut b) = pair();
        a.write_all(&[1; 5000]).unwrap();
        thread::sleep(ms(2));
        b.write_all(b"goodbye").unwrap();
        if shut {
            b.shutdown(Shutdown::Both).unwrap();
        }
        drop(b);
        if wait {
            thread::sleep(ms(5));
        }
        let mut words = Vec::new();
        match a.read_to_end(&mut words) {
            Ok(_) if words == b"goodbye" => read += 1,
            Ok(_) => errors.push(format!("end after {}", words.len())),
            Err(e) => errors.push(format!("{:?} after {}", e.raw_os_error(), words.len())),
        }
    }
    errors.sort();
    errors.dedup();
    println!("last words (shutdown {shut}, late reader {wait}): {read} of 50 arrive; {errors:?}");
}

/// How long a blocked call takes to notice that another thread shuts the socket down.
fn wake() {
    let (a, _b) = pair();
    let mut reader = a.try_clone().unwrap();
    let blocked = thread::spawn(move || (reader.read(&mut [0; 9]).map_err(|e| e.kind()), Instant::now()));
    thread::sleep(ms(100));
    let start = Instant::now();
    a.shutdown(Shutdown::Both).unwrap();
    let (result, end) = blocked.join().unwrap();
    println!("shutdown wakes a read after {:?}: {result:?}", end - start);

    let (a, _b) = pair();
    a.set_write_timeout(Some(ms(2000))).unwrap();
    let mut writer = a.try_clone().unwrap();
    let blocked = thread::spawn(move || {
        let bytes = [0; 65536];
        loop {
            if let Err(e) = writer.write(&bytes) {
                return (e.kind(), Instant::now());
            }
        }
    });
    thread::sleep(ms(300));
    let start = Instant::now();
    a.shutdown(Shutdown::Both).unwrap();
    let (result, end) = blocked.join().unwrap();
    println!("shutdown wakes a write (limit 2 s) after {:?}: {result:?}", end - start);
}

fn refused() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let start = Instant::now();
    let error = TcpStream::connect(address).unwrap_err().kind();
    println!("nobody listens: {error:?} after {:?}", start.elapsed());
}

/// Whether a clock is as fine as the program thinks.
fn naps() {
    for wanted in [1, 2, 5] {
        let start = Instant::now();
        (0..100).for_each(|_| thread::sleep(ms(wanted)));
        println!("sleep {wanted} ms takes {:?}", start.elapsed() / 100);
    }
    let (_a, mut b) = pair();
    b.set_read_timeout(Some(ms(1))).unwrap();
    let start = Instant::now();
    (0..100).for_each(|_| assert!(b.read(&mut [0]).is_err()));
    println!("a read limit of 1 ms takes {:?}", start.elapsed() / 100);
}

fn main() {
    // Whatever hangs ends here, with a word about it.
    let done = Arc::new(AtomicBool::new(false));
    let seen = done.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(240));
        if !seen.load(Ordering::Relaxed) {
            println!("HANGS");
            std::process::exit(2);
        }
    });
    println!("{}", std::env::consts::OS);
    naps();
    (0..3).for_each(|_| reads(8000));
    (0..2).for_each(|_| writes(ms(20), 400));
    writes(ms(200), 100);
    for (shut, wait) in [(false, false), (false, true), (true, false), (true, true)] {
        last_words(shut, wait);
    }
    wake();
    refused();
    done.store(true, Ordering::Relaxed);
}
