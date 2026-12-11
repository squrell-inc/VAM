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

    const OFF_NR: u32 = 0;
    const OFF_ARCH: u32 = 4;
    const OFF_ARG0: u32 = 16;

    const RET_ALLOW: u32 = 0x7fff_0000;
    const RET_KILL_PROCESS: u32 = 0x8000_0000;
    const RET_ERRNO: u32 = 0x0005_0000;
    const X32_BIT: u32 = 0x4000_0000;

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
            let fprog = sock_fprog {
                len: self.prog.len() as u16,
                filter: self.prog.as_ptr() as *mut sock_filter,
            };
            // SAFETY: plain syscalls; `fprog` points at `self.prog`, which outlives the call.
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
    }

    impl Default for SocketFilter {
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

pub use imp::{supported, HostLinkFilter, SocketFilter};

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_endian = "little"
))]
mod tests {
    use super::HostLinkFilter;
    use std::os::unix::process::CommandExt;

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
