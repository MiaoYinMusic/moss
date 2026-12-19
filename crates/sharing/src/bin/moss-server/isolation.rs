//! Irreversible restrictions for the standalone Linux server.

#[cfg(target_os = "linux")]
pub use files::{keep_out_of_name_folder, restrict_files};

#[cfg(target_os = "linux")]
mod files {
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};

    // linux/landlock.h. ABI 3 handles every right through REFER and TRUNCATE.
    const CREATE_RULESET_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: u32 = 1;
    const RULE_NET_PORT: u32 = 2;
    const BIND_TCP: u64 = 1;
    const CONNECT_TCP: u64 = 1 << 1;
    const ALL_FS: u64 = (1 << 15) - 1;
    const EXECUTE: u64 = 1;
    const READ_FILE: u64 = 1 << 2;
    const MAKE_CHAR: u64 = 1 << 6;
    const MAKE_SOCK: u64 = 1 << 9;
    const MAKE_FIFO: u64 = 1 << 10;
    const MAKE_BLOCK: u64 = 1 << 11;
    const MAKE_SYM: u64 = 1 << 12;

    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: libc::c_int,
    }

    fn allow(rules: &OwnedFd, path: &Path, allowed_access: u64) -> io::Result<()> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_CLOEXEC)
            .open(path)?;
        let rule = PathBeneath {
            allowed_access,
            parent_fd: file.as_raw_fd(),
        };
        // SAFETY: Both descriptors and the packed path rule live through the call.
        let result = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                rules.as_raw_fd(),
                RULE_PATH_BENEATH,
                &raw const rule,
                0u32,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Where glibc finds the settings for name lookups.
    pub(super) struct Names<'a> {
        pub(super) etc: &'a Path,
        pub(super) run: &'a Path,
        /// Root ignores file permissions, so only Landlock would keep the network process
        /// from every secret in a folder. Root keeps the single files.
        pub(super) root: bool,
    }

    impl Names<'_> {
        fn system() -> Names<'static> {
            Names {
                etc: Path::new("/etc"),
                run: Path::new("/run"),
                // SAFETY: geteuid takes no arguments and always succeeds.
                root: unsafe { libc::geteuid() } == 0,
            }
        }

        /// systemd-resolved, NetworkManager and Tailscale replace resolv.conf
        /// with a new file, and glibc reads it again. A rule for a file keeps
        /// only the old one, so the network process may also read the folder that holds
        /// the current file: the settings folder, or one below the runtime
        /// folder. A file anywhere else keeps a rule of its own.
        pub(super) fn folder(&self) -> Option<PathBuf> {
            if self.root {
                return None;
            }
            let file = fs::canonicalize(self.etc.join("resolv.conf")).ok()?;
            let folder = file.parent()?;
            let etc = fs::canonicalize(self.etc).ok()?;
            let run = fs::canonicalize(self.run).ok()?;
            (folder == etc || (folder.starts_with(&run) && folder != run))
                .then(|| folder.to_owned())
        }

        pub(super) fn keep_out(&self, paths: &[&Path]) -> io::Result<()> {
            let Some(folder) = self.folder() else {
                return Ok(());
            };
            for path in paths {
                if fs::canonicalize(path)?.starts_with(&folder) {
                    return Err(io::Error::other(format!(
                        "Move {} out of {}. The network process may read files there to look up names.",
                        path.display(),
                        folder.display()
                    )));
                }
            }
            Ok(())
        }
    }

    /// Check the data folder and the key file before starting the network process.
    pub fn keep_out_of_name_folder(paths: &[&Path]) -> io::Result<()> {
        Names::system().keep_out(paths)
    }

    /// Call before creating threads so that every worker inherits the rules.
    pub fn restrict_files(folder: &Path) -> io::Result<()> {
        restrict(Some(folder), &[]).map(|_| ())
    }

    pub(super) fn restrict(folder: Option<&Path>, ports: &[u16]) -> io::Result<bool> {
        restrict_with(folder, ports, &Names::system())
    }

    /// Landlock applies to the calling thread and the threads it starts.
    pub(super) fn restrict_with(
        folder: Option<&Path>,
        ports: &[u16],
        names: &Names,
    ) -> io::Result<bool> {
        // SAFETY: PR_SET_NO_NEW_PRIVS takes one unsigned long and three zeroes.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1u64, 0u64, 0u64, 0u64) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: The version query requires a null attribute and size zero.
        let abi = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<u64>(),
                0usize,
                CREATE_RULESET_VERSION,
            )
        };
        if abi < 3 {
            return Err(io::Error::other(
                "Use Linux 6.2 or newer with Landlock ABI 3 or newer enabled.",
            ));
        }

        // Both listeners are already bound. Only grant outbound connections.
        let network = folder.is_none() && abi >= 4;
        let attributes = [ALL_FS, BIND_TCP | CONNECT_TCP];
        // SAFETY: ABI 3 reads just the first u64. Both words live through the call.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                attributes.as_ptr(),
                if network {
                    size_of::<[u64; 2]>()
                } else {
                    size_of::<u64>()
                },
                0u32,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: A successful creation returns a new, owned file descriptor.
        let rules = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
        if let Some(folder) = folder {
            let excluded = EXECUTE | MAKE_CHAR | MAKE_BLOCK | MAKE_SOCK | MAKE_FIFO | MAKE_SYM;
            allow(&rules, folder, ALL_FS & !excluded)?;
            allow(&rules, Path::new("/dev/urandom"), READ_FILE)?;
        } else {
            // glibc can resolve names with a subset of these. Interface
            // discovery uses route netlink. Optional file probes may fail.
            for name in [
                "hosts",
                "resolv.conf",
                "nsswitch.conf",
                "host.conf",
                "gai.conf",
            ] {
                if let Err(e) = allow(&rules, &names.etc.join(name), READ_FILE)
                    && e.kind() != io::ErrorKind::NotFound
                {
                    return Err(e);
                }
            }
            if let Some(folder) = names.folder() {
                allow(&rules, &folder, READ_FILE)?;
            }
        }
        if network {
            for &port in ports {
                // landlock_net_port_attr has two u64 fields in host byte order.
                let rule = [CONNECT_TCP, u64::from(port)];
                // SAFETY: The ruleset and both words live through the call.
                let result = unsafe {
                    libc::syscall(
                        libc::SYS_landlock_add_rule,
                        rules.as_raw_fd(),
                        RULE_NET_PORT,
                        rule.as_ptr(),
                        0u32,
                    )
                };
                if result < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        // SAFETY: The ruleset stays open until the kernel has applied it.
        if unsafe { libc::syscall(libc::SYS_landlock_restrict_self, rules.as_raw_fd(), 0u32) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(network)
    }
}

// Linux classic BPF, also interpreted by the tests on macOS. Both targets
// use little-endian seccomp_data { int nr, u32 arch, u64 ip, u64 args[6] }.
#[cfg(target_os = "linux")]
use libc::sock_filter as Instruction;
#[cfg(not(target_os = "linux"))]
#[derive(Clone, Copy)]
struct Instruction {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

const X86_64: u32 = 0xc000_003e;
const AARCH64: u32 = 0xc000_00b7;
const LOAD: u16 = 0x20; // LD W ABS
const EQUAL: u16 = 0x15; // JMP JEQ K
const BIT_SET: u16 = 0x45; // JMP JSET K
const AND: u16 = 0x54; // ALU AND K
const RETURN: u16 = 0x06; // RET K
const KILL: u32 = 0x8000_0000;
const DENY: u32 = 0x0005_0001; // ERRNO | EPERM
const UNIMPLEMENTED: u32 = 0x0005_0026; // ERRNO | ENOSYS
const ALLOW: u32 = 0x7fff_0000;

fn instruction(code: u16, k: u32, jt: u8, jf: u8) -> Instruction {
    Instruction { code, jt, jf, k }
}

fn ret(action: u32) -> Instruction {
    instruction(RETURN, action, 0, 0)
}

fn load(offset: u32) -> Instruction {
    instruction(LOAD, offset, 0, 0)
}

// The kernel takes commands and flags as 32-bit integers. Pointers need
// both words, even if one of them happens to be zero.
fn arg(index: u32) -> Instruction {
    load(16 + index * 8)
}

// A matching arm must return. A miss skips its entire body, preserving
// the accumulator for the next comparison.
fn case(code: &mut Vec<Instruction>, value: u32, body: &[Instruction]) {
    let skip = u8::try_from(body.len()).expect("short seccomp rule");
    code.push(instruction(EQUAL, value, 0, skip));
    code.extend_from_slice(body);
}

fn one_of(index: u32, values: &[u32]) -> Vec<Instruction> {
    let mut code = vec![arg(index)];
    for &value in values {
        case(&mut code, value, &[ret(ALLOW)]);
    }
    code.push(ret(DENY));
    code
}

fn flag(index: u32, mask: u32, when_set: u32, otherwise: u32) -> [Instruction; 4] {
    [
        arg(index),
        instruction(BIT_SET, mask, 0, 1),
        ret(when_set),
        ret(otherwise),
    ]
}

fn descriptor_flags() -> Vec<Instruction> {
    let mut code = vec![arg(1)];
    // F_GETFD, F_SETFD, F_GETFL, F_DUPFD_CLOEXEC.
    for command in [1, 2, 3, 1030] {
        case(&mut code, command, &[ret(ALLOW)]);
    }
    // The panic hook needs F_SETFL for nonblocking stderr. Never enable O_ASYNC.
    case(&mut code, 4, &flag(2, 0x2000, DENY, ALLOW));
    code.push(ret(DENY));
    code
}

fn socket_options() -> Vec<Instruction> {
    let mut code = vec![arg(1)];
    // SOL_SOCKET: SO_RCVTIMEO, SO_SNDTIMEO. IPPROTO_TCP: TCP_NODELAY.
    case(&mut code, 1, &one_of(2, &[20, 21]));
    case(&mut code, 6, &one_of(2, &[1]));
    code.push(ret(DENY));
    code
}

fn send_to() -> Vec<Instruction> {
    let mut code = Vec::new();
    for word in [arg(4), load(16 + 4 * 8 + 4)] {
        code.extend([word, instruction(EQUAL, 0, 1, 0), ret(DENY)]);
    }
    code.extend(one_of(3, &[0x4000])); // MSG_NOSIGNAL, so never MSG_FASTOPEN
    code
}

// Rust and glibc only wait and wake here. The operations that lend priority
// take any thread of the machine as an owner, and have had kernel bugs.
fn futex() -> Vec<Instruction> {
    // Without FUTEX_PRIVATE_FLAG and FUTEX_CLOCK_REALTIME.
    let mut code = vec![arg(1), instruction(AND, !0x180, 0, 0)];
    // LOCK_PI, UNLOCK_PI, TRYLOCK_PI, WAIT_REQUEUE_PI, CMP_REQUEUE_PI, LOCK_PI2.
    for operation in [6, 7, 8, 11, 12, 13] {
        case(&mut code, operation, &[ret(DENY)]);
    }
    code.push(ret(ALLOW));
    code
}

fn socket_types(types: &[u32]) -> Vec<Instruction> {
    // SOCK_NONBLOCK and SOCK_CLOEXEC may accompany any type.
    let mut code = vec![arg(1), instruction(AND, !0x80800, 0, 0)];
    for &kind in types {
        case(&mut code, kind, &[ret(ALLOW)]);
    }
    code.push(ret(DENY));
    code
}

fn sockets(pair: bool) -> Vec<Instruction> {
    let mut code = vec![arg(0)];
    if pair {
        case(&mut code, 1, &socket_types(&[1, 2])); // AF_UNIX
        code.push(ret(DENY));
        return code;
    }
    // Landlock's port rules know TCP only, so leave no MPTCP or SCTP.
    let mut internet = vec![arg(2)];
    for protocol in [0, 6, 17] {
        case(&mut internet, protocol, &socket_types(&[1, 2]));
    }
    internet.push(ret(DENY));
    for family in [2, 10] {
        // INET, INET6
        case(&mut code, family, &internet);
    }
    let mut route = vec![arg(2)];
    case(&mut route, 0, &socket_types(&[2, 3])); // NETLINK_ROUTE
    route.push(ret(DENY));
    case(&mut code, 16, &route);
    code.push(ret(DENY));
    code
}

fn filter(arch: u32, door: bool) -> Vec<Instruction> {
    let mut code = vec![load(4), instruction(EQUAL, arch, 1, 0), ret(KILL), load(0)];
    // Linux syscall numbers in x86_64 and aarch64 order. Compare the
    // complete number throughout, so x32 never matches a native entry.
    let nr = |x86, arm| match arch {
        X86_64 => x86,
        AARCH64 => arm,
        _ => unreachable!("unsupported audit architecture"),
    };
    for number in [
        // Files, stderr (including libc diagnostics), stdout.
        nr(0, 63),   // read
        nr(1, 64),   // write
        nr(20, 66),  // writev
        nr(3, 57),   // close
        nr(257, 56), // openat (Landlock checks paths)
        nr(73, 32),  // flock
        // Directory scans and free space. glibc versions differ on fstat.
        nr(217, 61),  // getdents64
        nr(332, 291), // statx
        nr(5, 80),    // fstat
        nr(262, 79),  // newfstatat
        nr(137, 43),  // statfs
        // Project creation, publishing uploads, stale parts and torn logs.
        nr(83, 34),  // mkdir / mkdirat
        nr(82, 38),  // rename / renameat
        nr(263, 35), // unlinkat
        nr(8, 62),   // lseek
        nr(74, 82),  // fsync
        nr(77, 46),  // ftruncate
        // One inherited listener and the streams it accepts.
        nr(51, 204),  // getsockname
        nr(288, 242), // accept4
        nr(48, 210),  // shutdown
        // glibc allocation, stack reclamation and hash table seeds.
        nr(12, 214),  // brk
        nr(11, 215),  // munmap
        nr(25, 216),  // mremap
        nr(28, 233),  // madvise
        nr(318, 278), // getrandom
        // pthread creation, Rust stack guards, thread and process exit.
        nr(39, 172),  // getpid
        nr(186, 178), // gettid
        nr(204, 123), // sched_getaffinity
        nr(273, 99),  // set_robust_list
        nr(334, 293), // rseq
        nr(13, 134),  // rt_sigaction
        nr(14, 135),  // rt_sigprocmask
        nr(131, 132), // sigaltstack
        nr(15, 139),  // rt_sigreturn
        nr(60, 93),   // exit
        nr(231, 94),  // exit_group
        // Parking, channel contention and timeouts (including vDSO fallback).
        nr(24, 124),  // sched_yield
        nr(219, 128), // restart_syscall
        nr(228, 113), // clock_gettime
        // thread::sleep, while another server still holds the folder's lock.
        nr(35, 101),  // nanosleep
        nr(230, 115), // clock_nanosleep
    ] {
        case(&mut code, number, &[ret(ALLOW)]);
    }
    if arch == X86_64 {
        case(&mut code, 87, &[ret(ALLOW)]); // unlink
    }

    if door {
        case(&mut code, nr(41, 198), &sockets(false));
        case(&mut code, nr(53, 199), &sockets(true)); // socketpair
        for number in [
            nr(42, 203),
            nr(49, 200),
            nr(52, 205), // connect, bind, getpeername
            nr(54, 208),
            nr(55, 209), // setsockopt, getsockopt
            nr(45, 207),
            nr(47, 212),
            nr(299, 243), // recvfrom, recvmsg, recvmmsg
            nr(291, 20),
            nr(233, 21),
            nr(281, 22),
            441, // epoll
            nr(290, 19),
            nr(271, 73),
            nr(270, 72), // eventfd2, ppoll, pselect6
            nr(19, 65),
            nr(17, 67),
            nr(267, 78), // readv, pread64, readlinkat
            nr(96, 169), // gettimeofday
            nr(102, 174),
            nr(107, 175),
            nr(104, 176),
            nr(108, 177), // user/group IDs
            nr(63, 160),
            nr(99, 179), // uname, sysinfo
        ] {
            case(&mut code, number, &[ret(ALLOW)]);
        }
        // MSG_FASTOPEN connects without asking Landlock.
        for (number, flags) in [(nr(44, 206), 3), (nr(46, 211), 2), (nr(307, 269), 3)] {
            // sendto, sendmsg, sendmmsg
            case(&mut code, number, &flag(flags, 0x2000_0000, DENY, ALLOW));
        }
        if arch == X86_64 {
            for number in [7, 23, 89, 232] {
                // poll, select, readlink, epoll_wait
                case(&mut code, number, &[ret(ALLOW)]);
            }
        }
        // FIONBIO, FIONREAD and read-only interface queries.
        case(
            &mut code,
            nr(16, 29),
            &one_of(
                1,
                &[
                    0x5421, 0x541b, 0x8910, 0x8912, 0x8913, 0x8915, 0x8921, 0x8933,
                ],
            ),
        );
    }

    // clone3 takes an indirect argument block. Ask glibc to use clone,
    // whose CLONE_THREAD bit we can inspect directly.
    case(&mut code, 435, &[ret(UNIMPLEMENTED)]);
    case(&mut code, nr(56, 220), &flag(0, 0x10000, ALLOW, DENY));
    case(&mut code, nr(157, 167), &one_of(0, &[15])); // prctl(PR_SET_NAME)
    for number in [nr(9, 222), nr(10, 226)] {
        // mmap, mprotect
        case(&mut code, number, &flag(2, 4, DENY, ALLOW)); // PROT_EXEC
    }

    case(&mut code, nr(72, 25), &descriptor_flags()); // fcntl
    if !door {
        case(&mut code, nr(16, 29), &one_of(1, &[0x5421])); // ioctl(FIONBIO)
        case(&mut code, nr(54, 208), &socket_options());
        case(&mut code, nr(44, 206), &send_to());
        case(&mut code, nr(45, 207), &one_of(3, &[0])); // recvfrom without flags
    }
    case(&mut code, nr(202, 98), &futex());
    code.push(ret(DENY));
    code
}

/// Install before starting any threads. All descendants inherit the filter.
#[cfg(target_os = "linux")]
pub fn restrict_calls() -> std::io::Result<()> {
    install(false)
}

fn door_ports(server: u16, relay: u16, lookup: moss_sharing_network::Lookup) -> Vec<u16> {
    // With no public lookup both destinations are numeric loopback addresses.
    let mut ports = vec![server, relay];
    if matches!(lookup, moss_sharing_network::Lookup::Iroh) {
        ports.push(53); // Names too long for a datagram. Public lookups use UDP.
    }
    ports
}

#[cfg(target_os = "linux")]
pub fn restrict_door(
    server: u16,
    relay: u16,
    lookup: moss_sharing_network::Lookup,
) -> std::io::Result<bool> {
    let network = files::restrict(None, &door_ports(server, relay, lookup))?;
    install(true)?;
    Ok(network)
}

#[cfg(target_os = "linux")]
fn install(door: bool) -> std::io::Result<()> {
    use std::io;
    #[cfg(target_arch = "x86_64")]
    let mut code = filter(X86_64, door);
    #[cfg(target_arch = "aarch64")]
    let mut code = filter(AARCH64, door);
    let program = libc::sock_fprog {
        len: u16::try_from(code.len()).map_err(io::Error::other)?,
        filter: code.as_mut_ptr(),
    };
    // SAFETY: The kernel copies the program and its live instruction array.
    let result = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            0u32,
            &raw const program,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Interpret the actual offsets and jumps, including the fall-through
    // paths. Use Linux values here even when running on macOS.
    fn run(program: &[Instruction], arch: u32, number: u32, args: &[u64]) -> u32 {
        let mut words = [0; 16];
        words[0] = number;
        words[1] = arch;
        for (i, &value) in args.iter().enumerate() {
            words[4 + i * 2] = value as u32;
            words[5 + i * 2] = (value >> 32) as u32;
        }
        let mut a = 0;
        let mut pc = 0;
        loop {
            let insn = program[pc];
            pc += 1;
            let take = match insn.code {
                0x20 => {
                    assert_eq!(insn.k % 4, 0);
                    a = words[insn.k as usize / 4];
                    continue;
                }
                0x54 => {
                    a &= insn.k;
                    continue;
                }
                0x15 => a == insn.k,
                0x45 => a & insn.k != 0,
                0x06 => return insn.k,
                _ => panic!("unexpected BPF opcode"),
            };
            pc += usize::from(if take { insn.jt } else { insn.jf });
        }
    }

    // systemd-resolved replaced resolv.conf on a running server, and the network process
    // could no longer look up iroh's servers, so it never learned its public
    // address. Landlock limits only the thread that calls it.
    #[cfg(target_os = "linux")]
    #[test]
    fn replaced_name_settings_stay_readable() {
        use std::path::{Path, PathBuf};
        use std::{fs, io, os::unix::fs::symlink, sync::mpsc, thread};
        let root = std::env::temp_dir().join(format!("moss-names-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (etc, run) = (root.join("etc"), root.join("run"));
        let resolve = run.join("resolve");
        for folder in [&etc, &resolve, &run.join("other")] {
            fs::create_dir_all(folder).unwrap();
        }
        let replace = |path: &Path, text: &str| {
            let new = path.with_extension("new");
            fs::write(&new, text).unwrap();
            fs::rename(new, path).unwrap();
        };
        replace(&resolve.join("stub.conf"), "one");
        symlink("../run/resolve/stub.conf", etc.join("resolv.conf")).unwrap();
        for path in [etc.join("hosts"), etc.join("other"), run.join("other/file")] {
            fs::write(path, "one").unwrap();
        }
        // The server's own check passes for a private folder.
        keep_out_of_name_folder(&[&root]).unwrap();
        let names = files::Names {
            etc: &etc,
            run: &run,
            root: false,
        };
        let keep_out = |paths: &[&PathBuf]| {
            let paths: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
            names.keep_out(&paths)
        };
        assert_eq!(names.folder(), Some(fs::canonicalize(&resolve).unwrap()));
        let root_user = files::Names {
            root: true,
            ..names
        };
        assert_eq!(root_user.folder(), None);
        keep_out(&[&root, &etc, &run.join("other")]).unwrap();
        assert!(keep_out(&[&etc, &resolve]).is_err());
        assert!(keep_out(&[&resolve.join("stub.conf")]).is_err());

        let (replaced, wait) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        thread::scope(|scope| {
            let (etc, run, names) = (&etc, &run, &names);
            let door = scope.spawn(move || {
                files::restrict_with(None, &[], names).unwrap();
                let read = |path: PathBuf| fs::read_to_string(path);
                let denied = |path: PathBuf| {
                    let error = read(path).unwrap_err();
                    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
                };
                assert_eq!(read(etc.join("resolv.conf")).unwrap(), "one");
                assert_eq!(read(etc.join("hosts")).unwrap(), "one");
                denied(etc.join("other"));
                denied(run.join("other/file"));
                ready.send(()).unwrap();
                wait.recv_timeout(std::time::Duration::from_secs(60))
                    .unwrap();
                assert_eq!(read(etc.join("resolv.conf")).unwrap(), "two");
                // A rule for a file keeps only the file that was there.
                denied(etc.join("hosts"));
            });
            started
                .recv_timeout(std::time::Duration::from_secs(60))
                .unwrap();
            replace(&resolve.join("stub.conf"), "two");
            replace(&etc.join("hosts"), "two");
            replaced.send(()).unwrap();
            door.join().unwrap();
        });
        // A plain file in the settings folder opens all of that folder.
        fs::remove_file(etc.join("resolv.conf")).unwrap();
        fs::write(etc.join("resolv.conf"), "one").unwrap();
        assert_eq!(names.folder(), Some(fs::canonicalize(&etc).unwrap()));
        assert!(keep_out(&[&etc.join("other")]).is_err());
        // The runtime folder itself and other places only get the file.
        for target in [run.join("stub.conf"), root.join("stub.conf")] {
            fs::write(&target, "one").unwrap();
            fs::remove_file(etc.join("resolv.conf")).unwrap();
            symlink(&target, etc.join("resolv.conf")).unwrap();
            assert_eq!(names.folder(), None);
            keep_out(&[&root]).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_public_lookup_adds_the_dns_port() {
        use moss_sharing_network::Lookup;
        assert_eq!(door_ports(1234, 2345, Lookup::None), [1234, 2345]);
        assert_eq!(door_ports(1234, 2345, Lookup::Iroh), [1234, 2345, 53]);
    }

    #[test]
    fn door_allows_networking_but_no_process_control() {
        for (arch, index) in [(X86_64, 0), (AARCH64, 1)] {
            let code = filter(arch, true);
            let check = |numbers: [u32; 2], args: &[u64], expected| {
                let n = numbers[index];
                assert_eq!(
                    run(&code, arch, n, args),
                    expected,
                    "{arch:x} {n} {args:x?}"
                );
                assert_eq!(run(&code, arch, n | (1 << 30), args), DENY);
                assert_eq!(run(&code, 0x4000_0003, n, args), KILL);
            };
            for call in [
                [42, 203],
                [49, 200],
                [44, 206],
                [46, 211],
                [47, 212],
                [291, 20],
                [288, 242],
                [299, 243],
                [307, 269],
            ] {
                check(call, &[], ALLOW);
            }
            for call in [
                [59, 221],
                [322, 281],
                [101, 117],
                [310, 270],
                [311, 271],
                [62, 129],
                [200, 130],
                [234, 131],
                [165, 40],
                [321, 280],
                [425; 2],
                [426; 2],
                [427; 2],
                [175, 105],
                [176, 106],
                [313, 273],
                [248, 217],
                [249, 218],
                [250, 219],
                [424; 2],
                [438; 2],
                [u32::MAX; 2],
            ] {
                check(call, &[], DENY);
            }
            let socket = [41, 198];
            let pair = [53, 199];
            for kind in [1, 0x80802] {
                check(pair, &[1, kind], ALLOW);
                check(socket, &[1, kind], DENY);
                for family in [2, 10] {
                    check(socket, &[family, kind], ALLOW);
                    check(pair, &[family, kind], DENY);
                    check(socket, &[family, 3], DENY);
                }
            }
            check(pair, &[1, 3], DENY);
            check(socket, &[16, 0x80003, 0], ALLOW);
            check(socket, &[16, 3, 1], DENY);
            check(socket, &[17, 2], DENY);
            check(socket, &[2, 5], DENY);
            for family in [2, 10] {
                check(socket, &[family, 1, 6], ALLOW);
                check(socket, &[family, 0x80802, 17], ALLOW);
                check(socket, &[family, 1, 262], DENY); // MPTCP
                check(socket, &[family, 1, 132], DENY); // SCTP
            }
            for (call, flags) in [([44, 206], 3), ([46, 211], 2), ([307, 269], 3)] {
                let mut args = [0; 4];
                args[flags] = 0x4040; // MSG_NOSIGNAL and MSG_DONTWAIT
                check(call, &args, ALLOW);
                args[flags] |= 0x2000_0000;
                check(call, &args, DENY);
            }
        }
    }

    #[test]
    fn only_native_calls_with_safe_arguments_pass() {
        for (arch, index) in [(0xc000_003e, 0), (0xc000_00b7, 1)] {
            let code = filter(arch, false);
            let check = |numbers: [u32; 2], args: &[u64], expected| {
                let number = numbers[index];
                assert_eq!(
                    run(&code, arch, number, args),
                    expected,
                    "{arch:x} {number} {args:x?}"
                );
                assert_eq!(run(&code, arch, number | (1 << 30), args), DENY);
                assert_eq!(run(&code, 0x4000_0003, number, args), KILL);
            };
            for call in [
                [0, 63],
                [1, 64],
                [257, 56],
                [77, 46],
                [288, 242],
                [202, 98],
                [231, 94],
                [35, 101],
                [230, 115],
            ] {
                check(call, &[], ALLOW);
            }
            for call in [
                [41, 198],
                [42, 203],
                [49, 200],
                [50, 201],
                [46, 211],
                [307, 269],
                [59, 221],
                [62, 129],
                [234, 131],
                [101, 117],
                [302, 261],
                [294, 26],
                [319, 279],
                [425, 425],
                [u32::MAX; 2],
            ] {
                check(call, &[], DENY);
            }
            let high = 1u64 << 32;
            check([435; 2], &[], UNIMPLEMENTED);
            check([56, 220], &[0x3d0f00], ALLOW);
            check([56, 220], &[high | 17], DENY);
            for call in [[9, 222], [10, 226]] {
                check(call, &[0, 4096, 3], ALLOW);
                check(call, &[0, 4096, high | 5], DENY);
            }
            check([44, 206], &[3, 1, 1, 0x4000, 0], ALLOW);
            for flags in [0, 1, 0x4001, 0x2000_4000] {
                check([44, 206], &[3, 1, 1, flags, 0], DENY);
            }
            for address in [1, high] {
                check([44, 206], &[3, 1, 1, 0x4000, address], DENY);
            }
            check([45, 207], &[3, 1, 1, high], ALLOW);
            for flags in [1, 2, 0x4000_0000] {
                check([45, 207], &[3, 1, 1, flags], DENY);
            }
            for flags in [0, 0x80, 0x180] {
                for operation in [0, 1, 3, 4, 5, 9, 10] {
                    check([202, 98], &[1, high | flags | operation], ALLOW);
                }
                for operation in [6, 7, 8, 11, 12, 13] {
                    check([202, 98], &[1, high | flags | operation], DENY);
                }
            }
            for command in [1, 2, 3, 4, 1030] {
                check([72, 25], &[3, high | command], ALLOW);
            }
            check([72, 25], &[3, 4, 0x800], ALLOW);
            check([72, 25], &[3, high | 4, 0x2800], DENY);
            for command in [8, 10, 15, 1024, 1026] {
                check([72, 25], &[3, high | command], DENY);
            }
            check([16, 29], &[3, high | 0x5421], ALLOW);
            for command in [0x8901, 0x8902, 0x5412] {
                check([16, 29], &[3, high | command], DENY);
            }
            for (level, option, result) in [
                (1, 20, ALLOW),
                (1, 21, ALLOW),
                (6, 1, ALLOW),
                (1, 1, DENY),
                (6, 20, DENY),
                (1, 2, DENY),
                (0, 1, DENY),
            ] {
                check([54, 208], &[3, high | level, high | option], result);
            }
            check([157, 167], &[15], ALLOW);
            check([157, 167], &[high | 1], DENY);
        }
    }
}
