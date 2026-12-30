//! A small seccomp-bpf filter for page-app handlers: no sockets.
//!
//! Landlock ABI 4 only mediates TCP `bind` and `connect`. A handler could still `connect(2)`
//! to the guest egress proxy's `AF_UNIX` socket (`/tmp/vam-egress.sock`, mode 0666, inside the
//! handler's read-write Landlock set), open `AF_VSOCK` to the host, or use UDP, raw and netlink
//! sockets. `connect` cannot be filtered by address family (the family sits behind a pointer),
//! so the filter denies the call that creates the socket.
//!
//! The filter, for one architecture (x86_64 or aarch64):
//!
//! - a foreign architecture (the 32-bit compat entry) kills the process;
//! - `socket(2)` fails with `EACCES` for every family;
//! - `socketpair(2)` is allowed only for `AF_UNIX` (anonymous, so it reaches nothing a path
//!   or address names; language runtimes use it to talk to their own children);
//! - `io_uring_setup`, `io_uring_enter` and `io_uring_register` fail with `EACCES` (io_uring
//!   can create and connect sockets without `socket(2)`);
//! - the x32 syscall bit (x86_64) fails with `EACCES`, so it cannot dodge the number match;
//! - everything else is allowed.
//!
//! The program is built before `fork`; [`SocketFilter::install`] only makes two syscalls and is
//! safe to call from `pre_exec`.
//!
//! [`CoreFilter`] is the longer list for the core of an app made of files (full-apps FA-R42),
//! which runs SQL that an agent wrote. It refuses what [`SocketFilter`] does, in the same way but
//! for `socketpair(2)`, which fails with `EPERM` for every family. It also refuses signals, new
//! processes, another priority or scheduling, changes of a file's mode, owner, times or
//! attributes, the kernel's keys, namespaces and a few calls more. A thread can still be made.

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_endian = "little"
))]
mod imp {
    use libc::{sock_filter, sock_fprog};

    #[cfg(target_arch = "x86_64")]
    const AUDIT_ARCH: u32 = 0xC000_003E; // AUDIT_ARCH_X86_64
    #[cfg(target_arch = "aarch64")]
    const AUDIT_ARCH: u32 = 0xC000_00B7; // AUDIT_ARCH_AARCH64

    const BPF_LD_W_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const BPF_JEQ_K: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
    const BPF_JSET_K: u16 = 0x45; // BPF_JMP | BPF_JSET | BPF_K
    const BPF_RET_K: u16 = 0x06; // BPF_RET | BPF_K

    // Numbers that are the same on x86_64 and aarch64; `libc` lacks some of them.
    const SYS_FCHMODAT2: u32 = 452;
    const SYS_SETXATTRAT: u32 = 463;
    const SYS_REMOVEXATTRAT: u32 = 466;
    const SYS_FILE_SETATTR: u32 = 469;
    const F_SETOWN: u32 = 8;
    const F_SETOWN_EX: u32 = 15;
    const FIOSETOWN: u32 = 0x8901;
    const SIOCSPGRP: u32 = 0x8902;

    const OFF_NR: u32 = 0;
    const OFF_ARCH: u32 = 4;
    const OFF_ARG0: u32 = 16;

    const RET_ALLOW: u32 = 0x7fff_0000;
    const RET_KILL_PROCESS: u32 = 0x8000_0000;
    const RET_ERRNO: u32 = 0x0005_0000;
    const X32_BIT: u32 = 0x4000_0000;

    /// The older forms of calls that the core is refused.
    #[cfg(target_arch = "x86_64")]
    const OLDER_FORMS: &[libc::c_long] = &[
        libc::SYS_fork,
        libc::SYS_vfork,
        libc::SYS_chmod,
        libc::SYS_chown,
        libc::SYS_lchown,
        libc::SYS_utime,
        libc::SYS_utimes,
        libc::SYS_futimesat,
    ];
    /// aarch64 has only the `..at` forms of them.
    #[cfg(target_arch = "aarch64")]
    const OLDER_FORMS: &[libc::c_long] = &[];

    fn stmt(code: u16, k: u32) -> sock_filter {
        sock_filter {
            code,
            jt: 0,
            jf: 0,
            k,
        }
    }

    fn jump(code: u16, k: u32, jt: u8, jf: u8) -> sock_filter {
        sock_filter { code, jt, jf, k }
    }

    /// A built filter, ready to install in a forked child.
    pub struct SocketFilter {
        prog: Vec<sock_filter>,
    }

    impl SocketFilter {
        pub fn new() -> Self {
            let deny = RET_ERRNO | libc::EACCES as u32;
            let prog = vec![
                /* 0 */ stmt(BPF_LD_W_ABS, OFF_ARCH),
                /* 1 */ jump(BPF_JEQ_K, AUDIT_ARCH, 1, 0),
                /* 2 */ stmt(BPF_RET_K, RET_KILL_PROCESS),
                /* 3 */ stmt(BPF_LD_W_ABS, OFF_NR),
                /* 4 */ jump(BPF_JSET_K, X32_BIT, 12, 0), // -> 17
                /* 5 */ jump(BPF_JEQ_K, libc::SYS_socket as u32, 11, 0), // -> 17
                /* 6 */ jump(BPF_JEQ_K, libc::SYS_io_uring_setup as u32, 10, 0),
                /* 7 */ jump(BPF_JEQ_K, libc::SYS_io_uring_enter as u32, 9, 0),
                /* 8 */ jump(BPF_JEQ_K, libc::SYS_io_uring_register as u32, 8, 0),
                // No reaching into another process of the same uid (a live run's processes
                // hold connected proxy sockets): ptrace, process_vm_*, pidfd_getfd.
                /* 9 */
                jump(BPF_JEQ_K, libc::SYS_ptrace as u32, 7, 0),
                /* 10 */ jump(BPF_JEQ_K, libc::SYS_process_vm_readv as u32, 6, 0),
                /* 11 */ jump(BPF_JEQ_K, libc::SYS_process_vm_writev as u32, 5, 0),
                /* 12 */ jump(BPF_JEQ_K, libc::SYS_pidfd_getfd as u32, 4, 0),
                /* 13 */ jump(BPF_JEQ_K, libc::SYS_socketpair as u32, 1, 0), // -> 15
                /* 14 */ stmt(BPF_RET_K, RET_ALLOW),
                /* 15 */ stmt(BPF_LD_W_ABS, OFF_ARG0),
                /* 16 */ jump(BPF_JEQ_K, libc::AF_UNIX as u32, 1, 0), // -> 18
                /* 17 */ stmt(BPF_RET_K, deny),
                /* 18 */ stmt(BPF_RET_K, RET_ALLOW),
            ];
            Self { prog }
        }

        /// Sets no_new_privs and loads the filter into the calling thread. Only raw syscalls:
        /// safe between `fork` and `exec`. Irreversible; a failure means the process must not
        /// run the handler.
        pub fn install(&self) -> std::io::Result<()> {
            lock_down(&self.prog)
        }

        #[cfg(test)]
        pub(super) fn program(&self) -> &[sock_filter] {
            &self.prog
        }
    }

    /// Sets no_new_privs and loads `prog` into the calling thread, with two raw syscalls.
    fn lock_down(prog: &[sock_filter]) -> std::io::Result<()> {
        let fprog = sock_fprog {
            len: prog.len() as u16,
            filter: prog.as_ptr() as *mut sock_filter,
        };
        // SAFETY: plain syscalls; `fprog` points at `prog`, which outlives the call.
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER as libc::c_ulong,
                &fprog as *const sock_fprog,
            ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    impl Default for SocketFilter {
        fn default() -> Self {
            Self::new()
        }
    }

    /// What the core's filter does with one call. `arg` counts from 0, and only the low half of
    /// an argument is looked at, which is all the kernel reads of the ones named here.
    #[derive(Clone, Copy)]
    enum Answer {
        /// Always this error.
        Error(i32),
        /// Allowed only with one of these bits in the argument, else `EPERM`.
        OnlyWithBit { arg: u32, bit: u32 },
        /// Allowed only when the argument is this, else this error.
        OnlyValue { arg: u32, value: u32, error: i32 },
        /// `EPERM` when the argument is one of these two, else allowed.
        NotValues { arg: u32, values: [u32; 2] },
    }

    /// The calls that the core's filter does not simply allow (FA-R42).
    fn core_calls() -> Vec<(u32, Answer)> {
        use Answer::{Error, NotValues, OnlyValue, OnlyWithBit};
        let nr = |n: libc::c_long| n as u32;
        let mut calls = Vec::new();

        // As `SocketFilter`, with its answer: no socket, no reaching into another process.
        for n in [
            libc::SYS_socket,
            libc::SYS_io_uring_setup,
            libc::SYS_io_uring_enter,
            libc::SYS_io_uring_register,
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_pidfd_getfd,
        ] {
            calls.push((nr(n), Error(libc::EACCES)));
        }

        let refused = [
            // The core has no child to talk to.
            libc::SYS_socketpair,
            // No signal to anything.
            libc::SYS_kill,
            libc::SYS_tkill,
            libc::SYS_tgkill,
            libc::SYS_rt_sigqueueinfo,
            libc::SYS_rt_tgsigqueueinfo,
            libc::SYS_pidfd_open,
            libc::SYS_pidfd_send_signal,
            // Out of the group that is killed with the core.
            libc::SYS_setsid,
            libc::SYS_setpgid,
            // No other priority or scheduling, for itself or for another process.
            libc::SYS_setpriority,
            libc::SYS_ioprio_set,
            libc::SYS_sched_setscheduler,
            libc::SYS_sched_setparam,
            libc::SYS_sched_setattr,
            libc::SYS_sched_setaffinity,
            // Landlock does not cover mode, owner, times and attributes of a file.
            libc::SYS_fchmod,
            libc::SYS_fchmodat,
            libc::SYS_fchown,
            libc::SYS_fchownat,
            libc::SYS_utimensat,
            libc::SYS_setxattr,
            libc::SYS_lsetxattr,
            libc::SYS_fsetxattr,
            libc::SYS_removexattr,
            libc::SYS_lremovexattr,
            libc::SYS_fremovexattr,
            // Namespaces, and parts of the kernel that the core has no use for.
            libc::SYS_unshare,
            libc::SYS_setns,
            libc::SYS_bpf,
            libc::SYS_perf_event_open,
            libc::SYS_userfaultfd,
            libc::SYS_keyctl,
            libc::SYS_add_key,
            libc::SYS_request_key,
        ];
        let refused = refused.iter().chain(OLDER_FORMS);
        calls.extend(refused.map(|&n| (nr(n), Error(libc::EPERM))));
        for n in [
            SYS_FCHMODAT2,
            SYS_SETXATTRAT,
            SYS_REMOVEXATTRAT,
            SYS_FILE_SETATTR,
        ] {
            calls.push((n, Error(libc::EPERM)));
        }

        // A thread, and no new process. `clone3` keeps its flags behind a pointer, so it is
        // answered as missing, and the C library takes `clone`.
        calls.push((
            nr(libc::SYS_clone),
            OnlyWithBit {
                arg: 0,
                bit: libc::CLONE_THREAD as u32,
            },
        ));
        calls.push((nr(libc::SYS_clone3), Error(libc::ENOSYS)));
        // Its own limits only, which the C library asks for with the process 0.
        calls.push((
            nr(libc::SYS_prlimit64),
            OnlyValue {
                arg: 0,
                value: 0,
                error: libc::EPERM,
            },
        ));
        // An owner of a descriptor gets a signal when it can be read or written: a way round
        // the refusal of `kill`.
        calls.push((
            nr(libc::SYS_fcntl),
            NotValues {
                arg: 1,
                values: [F_SETOWN, F_SETOWN_EX],
            },
        ));
        calls.push((
            nr(libc::SYS_ioctl),
            NotValues {
                arg: 1,
                values: [FIOSETOWN, SIOCSPGRP],
            },
        ));
        calls
    }

    /// The instructions for one call. Every way through them ends, and no jump is longer than
    /// the block itself, however long the list gets.
    fn block(number: u32, answer: Answer) -> Vec<sock_filter> {
        let error = |e: i32| stmt(BPF_RET_K, RET_ERRNO | e as u32);
        let allow = stmt(BPF_RET_K, RET_ALLOW);
        let load = |arg: u32| stmt(BPF_LD_W_ABS, OFF_ARG0 + 8 * arg);
        let body = match answer {
            Answer::Error(e) => vec![error(e)],
            Answer::OnlyWithBit { arg, bit } => vec![
                load(arg),
                jump(BPF_JSET_K, bit, 0, 1),
                allow,
                error(libc::EPERM),
            ],
            Answer::OnlyValue {
                arg,
                value,
                error: e,
            } => vec![load(arg), jump(BPF_JEQ_K, value, 0, 1), allow, error(e)],
            Answer::NotValues { arg, values } => vec![
                load(arg),
                jump(BPF_JEQ_K, values[0], 2, 0),
                jump(BPF_JEQ_K, values[1], 1, 0),
                allow,
                error(libc::EPERM),
            ],
        };
        let mut block = vec![jump(BPF_JEQ_K, number, 0, body.len() as u8)];
        block.extend(body);
        block
    }

    /// The filter for the core of an app made of files (FA-R42): what [`SocketFilter`] refuses,
    /// and more (see the head of this file).
    pub struct CoreFilter {
        prog: Vec<sock_filter>,
    }

    impl CoreFilter {
        pub fn new() -> Self {
            let mut prog = vec![
                stmt(BPF_LD_W_ABS, OFF_ARCH),
                jump(BPF_JEQ_K, AUDIT_ARCH, 1, 0),
                stmt(BPF_RET_K, RET_KILL_PROCESS),
                stmt(BPF_LD_W_ABS, OFF_NR),
                // The x32 numbers, so that none of them dodges the list.
                jump(BPF_JSET_K, X32_BIT, 0, 1),
                stmt(BPF_RET_K, RET_ERRNO | libc::EACCES as u32),
            ];
            for (number, answer) in core_calls() {
                prog.extend(block(number, answer));
            }
            prog.push(stmt(BPF_RET_K, RET_ALLOW));
            Self { prog }
        }

        /// As [`SocketFilter::install`].
        pub fn install(&self) -> std::io::Result<()> {
            lock_down(&self.prog)
        }

        #[cfg(test)]
        pub(super) fn program(&self) -> &[sock_filter] {
            &self.prog
        }
    }

    impl Default for CoreFilter {
        fn default() -> Self {
            Self::new()
        }
    }

    /// The filter for the `run` tool's commands: no line to the host of their own.
    ///
    /// A command the agent runs keeps its network (the egress proxy's socket, TCP through the
    /// guest's interface), but it must not open `AF_VSOCK`: the host's control port is for the
    /// runtime alone. `socket(AF_VSOCK, ..)` fails with `EACCES`, and so do the `io_uring` calls, which
    /// can create a socket without `socket(2)`. Everything else is allowed.
    pub struct HostLinkFilter {
        prog: Vec<sock_filter>,
    }

    impl HostLinkFilter {
        pub fn new() -> Self {
            let deny = RET_ERRNO | libc::EACCES as u32;
            let prog = vec![
                /* 0 */ stmt(BPF_LD_W_ABS, OFF_ARCH),
                /* 1 */ jump(BPF_JEQ_K, AUDIT_ARCH, 1, 0),
                /* 2 */ stmt(BPF_RET_K, RET_KILL_PROCESS),
                /* 3 */ stmt(BPF_LD_W_ABS, OFF_NR),
                /* 4 */ jump(BPF_JSET_K, X32_BIT, 7, 0), // -> 12
                /* 5 */ jump(BPF_JEQ_K, libc::SYS_io_uring_setup as u32, 6, 0),
                /* 6 */ jump(BPF_JEQ_K, libc::SYS_io_uring_enter as u32, 5, 0),
                /* 7 */ jump(BPF_JEQ_K, libc::SYS_io_uring_register as u32, 4, 0),
                /* 8 */ jump(BPF_JEQ_K, libc::SYS_socket as u32, 1, 0), // -> 10
                /* 9 */ stmt(BPF_RET_K, RET_ALLOW),
                /* 10 */ stmt(BPF_LD_W_ABS, OFF_ARG0),
                /* 11 */ jump(BPF_JEQ_K, libc::AF_VSOCK as u32, 0, 1), // else -> 13
                /* 12 */ stmt(BPF_RET_K, deny),
                /* 13 */ stmt(BPF_RET_K, RET_ALLOW),
            ];
            Self { prog }
        }

        /// Loads the filter into the calling thread. Only raw syscalls: safe between `fork` and
        /// `exec`. A privileged caller (the guest's runtime, before it drops to the guest uid)
        /// loads it as is, so set-uid programs keep working in the command; any other caller
        /// must set no_new_privs first. Irreversible; a failure means the command must not run.
        pub fn install(&self) -> std::io::Result<()> {
            let fprog = sock_fprog {
                len: self.prog.len() as u16,
                filter: self.prog.as_ptr() as *mut sock_filter,
            };
            let load = || {
                // SAFETY: a plain syscall; `fprog` points at `self.prog`, which outlives it.
                unsafe {
                    libc::prctl(
                        libc::PR_SET_SECCOMP,
                        libc::SECCOMP_MODE_FILTER as libc::c_ulong,
                        &fprog as *const sock_fprog,
                    )
                }
            };
            if load() == 0 {
                return Ok(());
            }
            // Not privileged: the kernel wants no_new_privs before a filter.
            // SAFETY: a plain syscall.
            if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if load() != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Default for HostLinkFilter {
        fn default() -> Self {
            Self::new()
        }
    }

    /// Whether this kernel can load a seccomp filter (checked without loading one).
    pub fn supported() -> bool {
        // SAFETY: PR_GET_SECCOMP only reads the calling thread's mode; it fails with EINVAL
        // when the kernel was built without seccomp.
        unsafe { libc::prctl(libc::PR_GET_SECCOMP) >= 0 }
    }
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_endian = "little"
)))]
mod imp {
    /// No filter on this platform: `install` always fails, so the caller fails closed.
    pub struct SocketFilter;

    impl SocketFilter {
        pub fn new() -> Self {
            Self
        }
        pub fn install(&self) -> std::io::Result<()> {
            Err(std::io::Error::other(
                "seccomp socket filter unsupported on this platform",
            ))
        }
    }

    impl Default for SocketFilter {
        fn default() -> Self {
            Self::new()
        }
    }

    /// No filter on this platform: `install` always fails, so the core is not started.
    pub struct CoreFilter;

    impl CoreFilter {
        pub fn new() -> Self {
            Self
        }
        pub fn install(&self) -> std::io::Result<()> {
            Err(std::io::Error::other(
                "seccomp core filter unsupported on this platform",
            ))
        }
    }

    impl Default for CoreFilter {
        fn default() -> Self {
            Self::new()
        }
    }

    /// No filter on this platform; callers check [`supported`] first.
    pub struct HostLinkFilter;

    impl HostLinkFilter {
        pub fn new() -> Self {
            Self
        }
        pub fn install(&self) -> std::io::Result<()> {
            Err(std::io::Error::other(
                "seccomp host-link filter unsupported on this platform",
            ))
        }
    }

    impl Default for HostLinkFilter {
        fn default() -> Self {
            Self::new()
        }
    }

    pub fn supported() -> bool {
        false
    }
}

pub use imp::{supported, CoreFilter, HostLinkFilter, SocketFilter};

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_endian = "little"
))]
mod tests {
    use super::{CoreFilter, HostLinkFilter, SocketFilter};
    use libc::sock_filter;
    use std::os::unix::process::CommandExt;

    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;

    const ALLOW: u32 = 0x7fff_0000;
    const KILL: u32 = 0x8000_0000;

    fn errno(e: i32) -> u32 {
        0x0005_0000 | e as u32
    }

    /// What the kernel would answer: the few instructions that the filters use, run by hand.
    fn run(prog: &[sock_filter], arch: u32, nr: u32, args: [u64; 2]) -> u32 {
        let (mut at, mut a) = (0, 0u32);
        loop {
            let step = &prog[at];
            at += 1;
            let jumped = |yes: bool| usize::from(if yes { step.jt } else { step.jf });
            match step.code {
                0x20 => {
                    a = match step.k {
                        0 => nr,
                        4 => arch,
                        16 => args[0] as u32,
                        24 => args[1] as u32,
                        other => panic!("loads {other}"),
                    }
                }
                0x15 => at += jumped(a == step.k),
                0x45 => at += jumped(a & step.k != 0),
                0x06 => return step.k,
                other => panic!("instruction {other}"),
            }
        }
    }

    fn core(nr: libc::c_long, args: [u64; 2]) -> u32 {
        run(CoreFilter::new().program(), ARCH, nr as u32, args)
    }

    #[test]
    fn the_core_filter_is_whole() {
        let filter = CoreFilter::new();
        let prog = filter.program();
        // What the kernel takes, and every jump lands on an instruction.
        assert!(prog.len() > 100 && prog.len() <= 4096, "{}", prog.len());
        for (at, step) in prog.iter().enumerate() {
            if matches!(step.code, 0x15 | 0x45) {
                let far = usize::from(step.jt.max(step.jf));
                assert!(at + 1 + far < prog.len(), "{at}");
            }
        }
        assert_eq!(prog.last().map(|s| (s.code, s.k)), Some((0x06, ALLOW)));
    }

    #[test]
    fn the_core_filter_refuses_its_list_and_no_other_call() {
        let eacces = errno(libc::EACCES);
        let eperm = errno(libc::EPERM);
        // With both arguments 0, by the numbers of the two architectures.
        #[cfg(target_arch = "x86_64")]
        let (refused, sockets): (&[u32], &[u32]) = (
            &[
                53, 56, 57, 58, 62, 90, 91, 92, 93, 94, 109, 112, 129, 132, 141, 142, 144, 188,
                189, 190, 197, 198, 199, 200, 203, 234, 235, 248, 249, 250, 251, 260, 261, 268,
                272, 280, 297, 298, 308, 314, 321, 323, 424, 434, 452, 463, 466, 469,
            ],
            &[41, 101, 310, 311, 425, 426, 427, 438],
        );
        #[cfg(target_arch = "aarch64")]
        let (refused, sockets): (&[u32], &[u32]) = (
            &[
                5, 6, 7, 14, 15, 16, 30, 52, 53, 54, 55, 88, 97, 118, 119, 122, 129, 130, 131, 138,
                140, 154, 157, 199, 217, 218, 219, 220, 240, 241, 268, 274, 280, 282, 424, 434,
                452, 463, 466, 469,
            ],
            &[117, 198, 270, 271, 425, 426, 427, 438],
        );
        for nr in 0..1024u32 {
            let want = if refused.contains(&nr) {
                eperm
            } else if sockets.contains(&nr) {
                eacces
            } else if nr == 435 {
                errno(libc::ENOSYS)
            } else {
                ALLOW
            };
            let got = core(nr.into(), [0, 0]);
            assert_eq!(got, want, "call {nr}");
        }
    }

    #[test]
    fn the_core_filter_looks_at_arguments() {
        let eperm = errno(libc::EPERM);
        let thread = (libc::CLONE_VM | libc::CLONE_SIGHAND | libc::CLONE_THREAD) as u64;
        let fork = libc::SIGCHLD as u64;
        let spawn = (libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD) as u64;
        assert_eq!(core(libc::SYS_clone, [thread, 0]), ALLOW);
        assert_eq!(core(libc::SYS_clone, [fork, 0]), eperm);
        assert_eq!(core(libc::SYS_clone, [spawn, 0]), eperm);
        assert_eq!(core(libc::SYS_prlimit64, [0, 7]), ALLOW);
        assert_eq!(core(libc::SYS_prlimit64, [1, 7]), eperm);
        // The kernel reads the low half of a process number.
        assert_eq!(core(libc::SYS_prlimit64, [1 << 32, 7]), ALLOW);
        for (command, want) in [(8, eperm), (15, eperm), (1, ALLOW), (2, ALLOW), (4, ALLOW)] {
            assert_eq!(core(libc::SYS_fcntl, [3, command]), want, "fcntl {command}");
        }
        assert_eq!(core(libc::SYS_fcntl, [3, 1 << 32 | 8]), eperm);
        for (request, want) in [(0x8901, eperm), (0x8902, eperm), (0x5401, ALLOW)] {
            assert_eq!(core(libc::SYS_ioctl, [3, request]), want, "{request:x}");
        }
        for family in [libc::AF_UNIX, libc::AF_INET] {
            assert_eq!(core(libc::SYS_socketpair, [family as u64, 0]), eperm);
        }
    }

    #[test]
    fn the_core_filter_refuses_x32_and_a_foreign_architecture() {
        let filter = CoreFilter::new();
        for nr in [0u32, 1, 57, 62, 512, 547] {
            let got = run(filter.program(), ARCH, 0x4000_0000 | nr, [0, 0]);
            assert_eq!(got, errno(libc::EACCES), "x32 {nr}");
        }
        // The 32-bit entry of x86.
        assert_eq!(run(filter.program(), 0x4000_0003, 0, [0, 0]), KILL);
    }

    #[test]
    fn the_core_filter_refuses_all_that_the_socket_filter_does() {
        let (sockets, core) = (SocketFilter::new(), CoreFilter::new());
        for nr in (0..1024u32).chain(0x4000_0000..0x4000_0400) {
            for first in [0, libc::AF_UNIX as u64, libc::AF_INET as u64] {
                let was = run(sockets.program(), ARCH, nr, [first, 0]);
                if was != ALLOW {
                    let is = run(core.program(), ARCH, nr, [first, 0]);
                    // The core has no socket pair at all, and says so as for its own list.
                    let want = if nr == libc::SYS_socketpair as u32 {
                        errno(libc::EPERM)
                    } else {
                        was
                    };
                    assert_eq!(is, want, "call {nr} with {first}");
                }
            }
        }
    }

    /// A command under the host-link filter cannot open `AF_VSOCK`, and keeps its other sockets.
    #[test]
    fn host_link_filter_refuses_vsock_and_keeps_other_sockets() {
        if !super::supported() {
            return;
        }
        let filter = HostLinkFilter::new();
        let mut cmd = std::process::Command::new("true");
        // SAFETY: the closure makes raw syscalls only.
        unsafe {
            cmd.pre_exec(move || {
                filter.install()?;
                let vsock = libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM, 0);
                let refused = vsock == -1
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::EACCES);
                if !refused {
                    return Err(std::io::Error::from_raw_os_error(libc::ENOTRECOVERABLE));
                }
                for family in [libc::AF_UNIX, libc::AF_INET] {
                    let fd = libc::socket(family, libc::SOCK_STREAM, 0);
                    if fd < 0 {
                        return Err(std::io::Error::from_raw_os_error(libc::EPROTO));
                    }
                    libc::close(fd);
                }
                Ok(())
            });
        }
        let status = cmd.status().expect("the filtered child starts");
        assert!(status.success());
    }
}
