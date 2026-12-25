//! PID-1 init for the microVM guest (the default build).
//!
//! Everything here acts on the whole machine: mounts, `ifconfig lo`,
//! `kill(-1)`, `reboot(2)`, `umount`, `clock_settime` and `/dev/urandom` writes.
//! It is the only init the rootfs guest has. The functions below were moved
//! verbatim from `vam-runtime.rs`; only visibility changed. The `process-guest`
//! feature compiles this file out and uses `process.rs` instead.

#[cfg(target_os = "linux")]
use std::io;
#[cfg(target_os = "linux")]
use std::time::Duration;
#[cfg(target_os = "linux")]
use tokio::signal::unix::{signal, SignalKind};
#[cfg(target_os = "linux")]
use tokio::time::sleep;

/// Which init this binary was built with.
#[allow(dead_code)]
pub const MODE: &str = "pid1";

#[cfg(target_os = "linux")]
fn mount_one(
    source: &str,
    target: &str,
    fstype: &str,
    flags: libc::c_ulong,
    data: *const libc::c_void,
) -> Result<(), String> {
    let src_bytes = format!("{}\0", source);
    let tgt_bytes = format!("{}\0", target);
    let type_bytes = format!("{}\0", fstype);
    unsafe {
        if libc::mount(
            src_bytes.as_ptr() as *const libc::c_char,
            tgt_bytes.as_ptr() as *const libc::c_char,
            type_bytes.as_ptr() as *const libc::c_char,
            flags,
            data,
        ) != 0
        {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EBUSY) {
                return Err(format!("Failed to mount {} on {}: {}", fstype, target, err));
            }
        }
    }
    Ok(())
}

/// True when the kernel command line carries `vam_golden_bake=1`, which the
/// orchestrator sets only on the golden snapshot bake VM.
fn cmdline_has_golden_bake(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .any(|part| part == "vam_golden_bake=1")
}

/// True when the kernel command line carries `vam_image_build=1`, which the orchestrator sets
/// only on the image builder VM. Guest init then installs the packages staged on `/dev/vdb`
/// and powers off instead of registering with the host.
fn cmdline_has_image_build(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .any(|part| part == "vam_image_build=1")
}

/// True when the kernel command line carries `vam_image_test=1`: the VM that runs a built
/// image's `TEST` from the script on `/dev/vdb`, then powers off.
fn cmdline_has_image_test(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .any(|part| part == "vam_image_test=1")
}

/// True when the kernel command line carries `vam_test_hold_proxy_port=1`. The
/// host adds it only on a test node (mock scripts loaded); PID 1 then occupies
/// `127.0.0.1:3128` before the egress proxy starts, so the proxy has to cope
/// with a busy loopback port. It only removes a loopback listener.
fn cmdline_has_hold_proxy_port(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .any(|part| part == "vam_test_hold_proxy_port=1")
}

/// The test listener, kept open for the life of PID 1 and never accepted from.
#[cfg(target_os = "linux")]
static PROXY_PORT_HOLDER: std::sync::OnceLock<std::net::TcpListener> = std::sync::OnceLock::new();

/// Occupies `127.0.0.1:3128` when the command line asks for it (test nodes).
#[cfg(target_os = "linux")]
fn hold_proxy_port_if_requested() {
    let wanted = std::fs::read_to_string("/proc/cmdline")
        .map(|c| cmdline_has_hold_proxy_port(&c))
        .unwrap_or(false);
    if !wanted {
        return;
    }
    match std::net::TcpListener::bind("127.0.0.1:3128") {
        Ok(listener) => {
            eprintln!("[guest-agent] vam_test_hold_proxy_port=1: holding 127.0.0.1:3128");
            let _ = PROXY_PORT_HOLDER.set(listener);
        }
        Err(e) => eprintln!("[guest-agent] could not hold 127.0.0.1:3128: {e}"),
    }
}

#[cfg(target_os = "linux")]
pub fn mount_pseudo_filesystems() -> Result<(), String> {
    use std::fs;
    let _ = fs::create_dir_all("/proc");
    let _ = fs::create_dir_all("/sys");
    let _ = fs::create_dir_all("/dev");
    let _ = fs::create_dir_all("/tmp");
    let _ = fs::create_dir_all("/work");
    // Mount points must already exist in the (read-only) rootfs; these are best-effort.
    let _ = fs::create_dir_all("/home/guest");

    mount_one("proc", "/proc", "proc", 0, std::ptr::null())?;
    mount_one("sysfs", "/sys", "sysfs", 0, std::ptr::null())?;
    mount_one("devtmpfs", "/dev", "devtmpfs", 0, std::ptr::null())?;

    let _ = fs::create_dir_all("/dev/pts");
    let _ = mount_one(
        "devpts",
        "/dev/pts",
        "devpts",
        0,
        c"gid=5,mode=620".as_ptr() as *const libc::c_void,
    );

    mount_one(
        "tmpfs",
        "/tmp",
        "tmpfs",
        0,
        c"mode=1777".as_ptr() as *const libc::c_void,
    )?;
    mount_one("tmpfs", "/work", "tmpfs", 0, std::ptr::null())?;
    // The root drive is read-only; the guest home must be its own tmpfs.
    mount_one(
        "tmpfs",
        "/home/guest",
        "tmpfs",
        0,
        c"mode=755".as_ptr() as *const libc::c_void,
    )?;

    // The golden bake VM never mounts the data drives: its filesystem state would
    // live in the snapshot's page cache and could be written into the session
    // image that is patched in on restore. Restore mounts `/dev/vdb` itself.
    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    // The image builder's `/dev/vdb` is the work disk it changes, not a Drive9 data drive.
    let golden_bake = cmdline_has_golden_bake(&cmdline)
        || cmdline_has_image_build(&cmdline)
        || cmdline_has_image_test(&cmdline);
    let _ = fs::create_dir_all("/mnt/drive9");
    if golden_bake {
        eprintln!("[guest-agent] vam_golden_bake=1: skipping Drive9 data drive mounts");
    } else {
        if std::path::Path::new("/dev/vdb").exists() {
            mount_one("/dev/vdb", "/mnt/drive9", "ext4", 0, std::ptr::null())?;
            let _ = fs::create_dir_all("/mnt/drive9/workspace");
            let _ = fs::create_dir_all("/mnt/drive9/tools");
            let _ = fs::create_dir_all("/mnt/drive9/skills");
            let _ = fs::create_dir_all("/mnt/drive9/checkpoints");
        }

        if std::path::Path::new("/dev/vdc").exists() {
            let _ = fs::create_dir_all("/mnt/drive9/skills");
            mount_one(
                "/dev/vdc",
                "/mnt/drive9/skills",
                "ext4",
                libc::MS_RDONLY,
                std::ptr::null(),
            )?;
        }
    }

    // Create guest unprivileged home and workspace inside mounts
    unsafe {
        // chown -R 1000:100 (guest:guest) for writable locations only
        libc::chown(c"/work".as_ptr(), 1000, 100);
        libc::chown(c"/home/guest".as_ptr(), 1000, 100);
        if !golden_bake && std::path::Path::new("/mnt/drive9").exists() {
            libc::chown(c"/mnt/drive9".as_ptr(), 1000, 100);
        }
    }
    if !golden_bake && std::path::Path::new("/mnt/drive9").exists() {
        // NOTE: /mnt/drive9/skills is intentionally NOT handed over (kept root-owned / read-only)
        hand_over_drive9_data();
    }

    // Flush the mount-time mkdir/chown to the data drive (harmless when nothing
    // was mounted, e.g. in the golden bake VM).
    #[cfg(target_os = "linux")]
    unsafe {
        libc::sync();
    }

    eprintln!("[guest-agent] Pseudo filesystems mounted successfully.");
    if let Err(e) = bring_up_loopback() {
        eprintln!("[guest-agent] Failed to bring up loopback: {}", e);
    }
    Ok(())
}

/// Firecracker guests start with `lo` down. Binding 127.0.0.1:3128 then fails and
/// tool processes get ECONNREFUSED when talking to the in-guest egress proxy.
#[cfg(target_os = "linux")]
fn bring_up_loopback() -> Result<(), String> {
    let attempts: &[(&str, &[&str])] = &[
        (
            "/bin/busybox",
            &["ifconfig", "lo", "127.0.0.1", "netmask", "255.0.0.0", "up"],
        ),
        ("/bin/busybox", &["ip", "link", "set", "lo", "up"]),
        ("/sbin/ifconfig", &["lo", "127.0.0.1", "up"]),
        ("/bin/ifconfig", &["lo", "127.0.0.1", "up"]),
    ];
    let mut last_err = "no ifconfig".to_string();
    for (bin, args) in attempts {
        match std::process::Command::new(bin).args(*args).output() {
            Ok(out) if out.status.success() => {
                eprintln!(
                    "[guest-agent] lo up via {bin} {:?}: {}",
                    args,
                    String::from_utf8_lossy(&out.stdout)
                );
                last_err.clear();
                break;
            }
            Ok(out) => {
                last_err = format!(
                    "{bin} {:?}: status={} stderr={}",
                    args,
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            Err(e) => last_err = format!("{bin}: {e}"),
        }
    }
    if !last_err.is_empty() {
        // ioctl fallback
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
            if fd < 0 {
                return Err(format!(
                    "{last_err}; socket: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let mut ifr: libc::ifreq = std::mem::zeroed();
            let name = b"lo";
            for (i, b) in name.iter().enumerate() {
                ifr.ifr_name[i] = *b as libc::c_char;
            }
            if libc::ioctl(fd, libc::SIOCGIFFLAGS as _, &mut ifr) != 0 {
                let err = std::io::Error::last_os_error().to_string();
                libc::close(fd);
                return Err(format!("{last_err}; SIOCGIFFLAGS: {err}"));
            }
            ifr.ifr_ifru.ifru_flags |=
                libc::IFF_UP as libc::c_short | libc::IFF_RUNNING as libc::c_short;
            if libc::ioctl(fd, libc::SIOCSIFFLAGS as _, &ifr) != 0 {
                let err = std::io::Error::last_os_error().to_string();
                libc::close(fd);
                return Err(format!("{last_err}; SIOCSIFFLAGS: {err}"));
            }
            libc::close(fd);
        }
    }
    eprintln!("[guest-agent] Loopback interface lo is UP.");
    Ok(())
}

/// Dynamic Waitpid child zombie process reaper loop
#[cfg(target_os = "linux")]
#[allow(dead_code)]
fn start_sigchld_reaper() {
    tokio::spawn(async {
        let mut sig = match signal(SignalKind::child()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[guest-agent] Failed to register SIGCHLD signal: {}", e);
                return;
            }
        };

        loop {
            sig.recv().await;
            loop {
                let mut status = 0;
                let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
                if pid > 0 {
                    eprintln!("[guest-agent] Reclaimed zombie child process PID {}", pid);
                } else {
                    break;
                }
            }
        }
    });
    eprintln!("[guest-agent] SIGCHLD-driven zombie process reaper loop started.");
}

/// Graceful signal handling (SIGTERM / SIGINT)
#[cfg(target_os = "linux")]
pub fn register_graceful_signals() {
    tokio::spawn(async {
        let mut sigterm = signal(SignalKind::terminate()).unwrap();
        let mut sigint = signal(SignalKind::interrupt()).unwrap();

        tokio::select! {
            _ = sigterm.recv() => {
                eprintln!("[guest-agent] Intercepted SIGTERM.");
            }
            _ = sigint.recv() => {
                eprintln!("[guest-agent] Intercepted SIGINT.");
            }
        }

        // Broadcast SIGTERM to remaining child processes
        eprintln!("[guest-agent] Sending SIGTERM to all child processes...");
        unsafe {
            libc::kill(-1, libc::SIGTERM);
        }
        sleep(Duration::from_millis(500)).await;

        flush_drive9();
        halt("Graceful signal-initiated shutdown complete".to_string());
    });
    eprintln!("[guest-agent] Graceful signal listeners registered.");
}

#[cfg(target_os = "linux")]
pub fn get_local_cid() -> u32 {
    // Prefer the CID the host passed on the kernel command line. Inside some
    // Firecracker guests, IOCTL_VM_SOCKETS_GET_LOCAL_CID always reports 3.
    if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline") {
        for part in cmdline.split_whitespace() {
            if let Some(value) = part.strip_prefix("cid=") {
                if let Ok(cid) = value.parse::<u32>() {
                    eprintln!("[guest-agent] Retrieved local CID from cmdline: {}", cid);
                    return cid;
                }
            }
        }
    }

    use std::os::unix::io::AsRawFd;
    if let Ok(file) = std::fs::File::open("/dev/vsock") {
        let mut cid: u32 = 0;
        let res = unsafe { libc::ioctl(file.as_raw_fd(), 0x0000070b, &mut cid) };
        if res >= 0 && cid >= 3 {
            eprintln!(
                "[guest-agent] Retrieved local CID from /dev/vsock ioctl: {}",
                cid
            );
            return cid;
        }
    }

    eprintln!("[guest-agent] Failed to retrieve CID; falling back to default 3");
    3
}

pub fn get_instance_id() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline") {
            for part in cmdline.split_whitespace() {
                if let Some(rest) = part.strip_prefix("instance_id=") {
                    return rest.to_string();
                }
            }
        }
    }
    "integration-test-vm".to_string()
}

/// Sync and unmount Drive9 so virtio WriteBack blocks reach the host image.
#[cfg(target_os = "linux")]
fn umount_path(path: &str) {
    let path_c = format!("{}\0", path);
    unsafe {
        if libc::umount(path_c.as_ptr() as *const libc::c_char) != 0 {
            let err = std::io::Error::last_os_error();
            let code = err.raw_os_error();
            // EINVAL/ENOENT: path not mounted (tests, partial boot).
            if code != Some(libc::EINVAL) && code != Some(libc::ENOENT) {
                eprintln!("[guest-agent] umount {} failed: {}", path, err);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn umount_path(_path: &str) {}

/// Detaches a mount and everything under it (a recursive `/dev` bind has submounts that make a
/// plain umount fail as busy). The data was synced first.
#[cfg(target_os = "linux")]
fn umount_lazy(path: &str) {
    let path_c = format!("{}\0", path);
    unsafe {
        if libc::umount2(path_c.as_ptr() as *const libc::c_char, libc::MNT_DETACH) != 0 {
            let err = std::io::Error::last_os_error();
            let code = err.raw_os_error();
            if code != Some(libc::EINVAL) && code != Some(libc::ENOENT) {
                eprintln!("[guest-agent] umount {} failed: {}", path, err);
            }
        }
    }
}

/// `_IO(0x12, 97)` from `<linux/fs.h>`.
#[cfg(target_os = "linux")]
const BLKFLSBUF: u32 = 0x1261;

/// Issues a block-device ioctl (no argument) on `dev`.
#[cfg(target_os = "linux")]
fn blk_ioctl(dev: &str, request: u32) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dev)?;
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), request as _, 0) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The agent user the Drive9 data drive is handed to (guest `uid:gid`, see `/etc/passwd`).
#[cfg(target_os = "linux")]
const AGENT_UID: u32 = 1000;
#[cfg(target_os = "linux")]
const AGENT_GID: u32 = 100;

/// Hands the writable Drive9 trees to the agent user: every entry under
/// `/mnt/drive9/{workspace,tools,checkpoints}` that is not already 1000:100, except a top-level
/// workspace `.vam` and everything under it. `/mnt/drive9/skills` is never touched. Used by the
/// boot mount and by `remount_drive9_after_snapshot`.
#[cfg(target_os = "linux")]
fn hand_over_drive9_data() {
    hand_over_drive9_under(std::path::Path::new("/mnt/drive9"), AGENT_UID, AGENT_GID);
}

#[cfg(target_os = "linux")]
fn hand_over_drive9_under(drive: &std::path::Path, uid: u32, gid: u32) {
    let mut report = |path: &std::path::Path, err: &io::Error| {
        eprintln!("[guest-agent] hand-over: {}: {}", path.display(), err);
    };
    for (dir, skip_vam) in [
        ("workspace", true),
        ("tools", false),
        ("checkpoints", false),
    ] {
        hand_over_tree(
            &drive.join(dir),
            skip_vam,
            uid,
            gid,
            &mut |path| lchown_path(path, uid, gid),
            &mut report,
        );
    }
}

#[cfg(target_os = "linux")]
fn lchown_path(path: &std::path::Path, uid: u32, gid: u32) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    if unsafe { libc::lchown(c.as_ptr(), uid, gid) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Walks `root` (itself included) with `symlink_metadata`, never following a link and never
/// descending into a symlinked directory. `chown` runs only on entries not already `uid:gid`.
/// With `skip_vam`, a top-level `<root>/.vam` and its whole tree are left alone. A failing
/// `chown`, `symlink_metadata` or `read_dir` is passed to `report` and the walk continues.
#[cfg(target_os = "linux")]
fn hand_over_tree(
    root: &std::path::Path,
    skip_vam: bool,
    uid: u32,
    gid: u32,
    chown: &mut dyn FnMut(&std::path::Path) -> io::Result<()>,
    report: &mut dyn FnMut(&std::path::Path, &io::Error),
) {
    use std::os::unix::fs::MetadataExt;
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                report(&path, &e);
                continue;
            }
        };
        if meta.uid() != uid || meta.gid() != gid {
            if let Err(e) = chown(&path) {
                report(&path, &e);
            }
        }
        if !meta.file_type().is_dir() {
            continue;
        }
        let entries = match std::fs::read_dir(&path) {
            Ok(rd) => rd,
            Err(e) => {
                report(&path, &e);
                continue;
            }
        };
        for entry in entries {
            match entry {
                Ok(entry) => {
                    if skip_vam && path == root && entry.file_name() == ".vam" {
                        continue;
                    }
                    stack.push(entry.path());
                }
                Err(e) => report(&path, &e),
            }
        }
    }
}

/// After a golden restore `/dev/vdb` is the session image, patched in under a
/// guest that never mounted the bake disk (see `vam_golden_bake=1` in
/// `mount_pseudo_filesystems`). The umounts are no-ops in that case; they only
/// matter if a cold-booted session gets here. `BLKFLSBUF` then drops any cached
/// blocks of the previous backing file before the new mount.
#[cfg(target_os = "linux")]
pub fn remount_drive9_after_snapshot() {
    eprintln!("[guest-agent] Re-mounting Drive9 after snapshot restore...");
    umount_path("/mnt/drive9/skills");
    umount_path("/mnt/drive9");
    if std::path::Path::new("/dev/vdb").exists() {
        if let Err(e) = blk_ioctl("/dev/vdb", BLKFLSBUF) {
            eprintln!("[guest-agent] BLKFLSBUF /dev/vdb failed: {}", e);
        }
    }
    if std::path::Path::new("/dev/vdb").exists() {
        let _ = mount_one("/dev/vdb", "/mnt/drive9", "ext4", 0, std::ptr::null());
        let _ = std::fs::create_dir_all("/mnt/drive9/workspace");
        let _ = std::fs::create_dir_all("/mnt/drive9/tools");
        let _ = std::fs::create_dir_all("/mnt/drive9/skills");
        let _ = std::fs::create_dir_all("/mnt/drive9/checkpoints");
        unsafe {
            libc::chown(c"/mnt/drive9".as_ptr(), 1000, 100);
        }
        hand_over_drive9_data();
    }
}

#[cfg(not(target_os = "linux"))]
pub fn remount_drive9_after_snapshot() {}

/// `RNDADDENTROPY`: mix bytes into the kernel's pool and credit them (`_IOW('R', 0x03, int[2])`).
#[cfg(target_os = "linux")]
const RNDADDENTROPY: libc::c_ulong = 0x4008_5203;
/// `RNDRESEEDCRNG`: reseed the kernel's generator from the pool now (`_IO('R', 0x07)`).
#[cfg(target_os = "linux")]
const RNDRESEEDCRNG: libc::c_ulong = 0x5207;

/// The `rand_pool_info` header and its bytes, as `RNDADDENTROPY` reads them: the bits to credit,
/// the byte count, then the bytes (padded to whole words).
#[cfg(any(target_os = "linux", test))]
fn rand_pool_info(entropy: &[u8]) -> Vec<u32> {
    let mut words = vec![0u32; 2 + entropy.len().div_ceil(4)];
    words[0] = (entropy.len() * 8) as u32;
    words[1] = entropy.len() as u32;
    for (i, chunk) in entropy.chunks(4).enumerate() {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        words[2 + i] = u32::from_ne_bytes(word);
    }
    words
}

/// Gives a restored guest its own random state. Every VM restored from one snapshot starts with
/// the same kernel generator, and a plain write to `/dev/urandom` is mixed in without a reseed,
/// so two restores could hand out the same "random" bytes until the kernel reseeds by itself.
/// The host's bytes are credited with `RNDADDENTROPY` and the generator is reseeded at once with
/// `RNDRESEEDCRNG`. An error here fails the resume, and the host boots the session cold.
#[cfg(target_os = "linux")]
pub fn write_entropy_to_urandom(entropy: &[u8]) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/urandom")
        .map_err(|e| format!("open /dev/urandom: {}", e))?;
    let info = rand_pool_info(entropy);
    // SAFETY: `info` is a live buffer laid out as `struct rand_pool_info` with `buf_size` bytes
    // after its two-int header; the fd is open for the whole call.
    if unsafe { libc::ioctl(f.as_raw_fd(), RNDADDENTROPY as _, info.as_ptr()) } != 0 {
        return Err(format!(
            "RNDADDENTROPY: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: the request takes no argument.
    if unsafe { libc::ioctl(f.as_raw_fd(), RNDRESEEDCRNG as _) } != 0 {
        return Err(format!(
            "RNDRESEEDCRNG: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn write_entropy_to_urandom(_entropy: &[u8]) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn set_guest_clock_unix_nanos(nanos: i64) -> Result<(), String> {
    let secs = nanos / 1_000_000_000;
    let nsec = nanos % 1_000_000_000;
    let mut ts = libc::timespec {
        tv_sec: secs,
        tv_nsec: nsec,
    };
    unsafe {
        if libc::clock_settime(libc::CLOCK_REALTIME, &ts) != 0 {
            return Err(format!(
                "clock_settime failed: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    let _ = &mut ts;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn set_guest_clock_unix_nanos(_nanos: i64) -> Result<(), String> {
    Ok(())
}

/// Flush guest page cache and unmount `/mnt/drive9` before poweroff.
pub fn flush_drive9() {
    eprintln!("[guest-agent] Flushing Drive9 (sync + umount)...");
    #[cfg(target_os = "linux")]
    unsafe {
        libc::sync();
    }
    umount_path("/mnt/drive9/skills");
    umount_path("/mnt/drive9");
}

/// Structural NEVER-RETURN halt. Enforces RI-1 by construction.
pub fn halt(reason: String) -> ! {
    eprintln!("[guest-agent] SYSTEM HALTING. Reason: {}", reason);
    flush_drive9();
    #[cfg(target_os = "linux")]
    unsafe {
        libc::reboot(libc::LINUX_REBOOT_CMD_POWER_OFF);
    }
    std::process::exit(0);
}

/// Ends an image build or test VM. Firecracker has no ACPI power button: a guest that powers
/// off only halts and the VMM process lives on, so the host never sees it finish. A reboot
/// request (`reboot=k` is on the kernel command line) makes the VMM exit, which is what the
/// host waits for.
pub fn exit_vm(reason: String) -> ! {
    eprintln!("[guest-agent] VM exiting. Reason: {}", reason);
    #[cfg(target_os = "linux")]
    unsafe {
        libc::sync();
        libc::reboot(libc::LINUX_REBOOT_CMD_RESTART);
    }
    std::process::exit(0);
}

/// True in the image builder VM only (`vam_image_build=1` on the kernel command line).
pub fn image_build() -> bool {
    std::fs::read_to_string("/proc/cmdline")
        .map(|c| cmdline_has_image_build(&c))
        .unwrap_or(false)
}

/// True in the image test VM only (`vam_image_test=1` on the kernel command line).
pub fn image_test() -> bool {
    std::fs::read_to_string("/proc/cmdline")
        .map(|c| cmdline_has_image_test(&c))
        .unwrap_or(false)
}

/// Runs `/mnt/drive9/test.sh` (the recipe's `TEST`, written by the host onto a fresh disk) as a
/// shell in this VM, whose root is the built image itself and which has no network device.
/// Leaves `exit-code`, `test.log` and `installed.txt` on the disk and powers off.
#[cfg(target_os = "linux")]
pub fn run_image_test() -> ! {
    use std::fs;
    use std::process::{Command, Stdio};

    let code = (|| -> Result<i32, String> {
        let _ = fs::create_dir_all("/mnt/drive9");
        mount_one("/dev/vdb", "/mnt/drive9", "ext4", 0, std::ptr::null())?;
        // What the built image has installed, for the host to compare with the lock.
        let installed = Command::new("/usr/bin/dpkg-query")
            .args(["-W", "-f=${Package} ${Version}\\n"])
            .output()
            .map_err(|e| format!("listing packages: {e}"))?;
        fs::write("/mnt/drive9/installed.txt", &installed.stdout).map_err(|e| e.to_string())?;
        let log = fs::File::create("/mnt/drive9/test.log").map_err(|e| e.to_string())?;
        let log_err = log.try_clone().map_err(|e| e.to_string())?;
        let status = Command::new("/bin/sh")
            .arg("/mnt/drive9/test.sh")
            .env_clear()
            .env(
                "PATH",
                "/opt/vam/node_modules/.bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            )
            .env("PYTHONPATH", "/opt/vam/site-packages")
            .env("NODE_PATH", "/opt/vam/node_modules")
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(log_err)
            .status()
            .map_err(|e| format!("starting the test: {e}"))?;
        Ok(status.code().unwrap_or(-1))
    })();
    let code = code.unwrap_or_else(|e| {
        eprintln!("[guest-agent] image test setup failed: {e}");
        -2
    });
    let _ = fs::write("/mnt/drive9/exit-code", code.to_string());
    umount_path("/mnt/drive9");
    exit_vm(format!("image test finished with exit code {code}"));
}

#[cfg(not(target_os = "linux"))]
pub fn run_image_test() -> ! {
    halt("image test is Linux only".to_string());
}

/// Where the staged `.deb` files, the log and the result live, inside the work disk.
#[cfg(target_os = "linux")]
const BUILD_DIR: &str = "var/cache/vam-build";

/// The install, run inside a chroot of the work disk. Fixed text: nothing from the recipe or
/// the lock reaches a shell. The `.deb` files were hash-checked by the host before they were
/// written to the disk, and there is no network device in this VM.
#[cfg(target_os = "linux")]
const BUILD_SCRIPT: &str = r#"set -eu
export DEBIAN_FRONTEND=noninteractive
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
cd /var/cache/vam-build
set -- *.deb
if [ -e "$1" ]; then
  dpkg --unpack "$@"
  dpkg --configure --pending
fi
dpkg-query -W -f='${Package} ${Version}\n' > /var/cache/vam-build/installed.txt
"#;

/// Installs the staged packages into the work disk and powers off. The host reads
/// `exit-code`, `installed.txt` and `build.log` from the disk afterwards.
#[cfg(target_os = "linux")]
pub fn run_image_build() -> ! {
    use std::fs;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let code = (|| -> Result<i32, String> {
        let _ = fs::create_dir_all("/mnt/drive9");
        mount_one("/dev/vdb", "/mnt/drive9", "ext4", 0, std::ptr::null())?;
        for (src, sub, fstype, flags) in [
            ("proc", "proc", "proc", 0),
            ("/dev", "dev", "", libc::MS_BIND | libc::MS_REC),
        ] {
            let target = format!("/mnt/drive9/{sub}");
            let _ = fs::create_dir_all(&target);
            mount_one(src, &target, fstype, flags, std::ptr::null())?;
        }
        let dir = format!("/mnt/drive9/{BUILD_DIR}");
        let log = fs::File::create(format!("{dir}/build.log")).map_err(|e| e.to_string())?;
        let log_err = log.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", BUILD_SCRIPT])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(log_err);
        unsafe {
            cmd.pre_exec(|| {
                if libc::chroot(c"/mnt/drive9".as_ptr()) != 0 || libc::chdir(c"/".as_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let status = cmd
            .status()
            .map_err(|e| format!("starting the install: {e}"))?;
        Ok(status.code().unwrap_or(-1))
    })();
    let code = match code {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[guest-agent] image build setup failed: {e}");
            -2
        }
    };
    // The packages are installed; the `.deb` files are not part of the image.
    if let Ok(entries) = fs::read_dir(format!("/mnt/drive9/{BUILD_DIR}")) {
        for e in entries.flatten() {
            if e.path().extension().is_some_and(|x| x == "deb") {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    let _ = fs::write(
        format!("/mnt/drive9/{BUILD_DIR}/exit-code"),
        code.to_string(),
    );
    unsafe { libc::sync() };
    umount_lazy("/mnt/drive9/dev");
    umount_lazy("/mnt/drive9/proc");
    umount_lazy("/mnt/drive9");
    exit_vm(format!("image build finished with exit code {code}"));
}

#[cfg(not(target_os = "linux"))]
pub fn run_image_build() -> ! {
    halt("image build is Linux only".to_string());
}

/// Mounts, signal handling: what the guest does first, as PID 1.
pub fn startup() {
    #[cfg(target_os = "linux")]
    {
        if let Err(e) = mount_pseudo_filesystems() {
            halt(format!("Filesystem mounting failed: {}", e));
        }
        // start_sigchld_reaper(); // Disabled to prevent stealing child exit codes from Tokio
        register_graceful_signals();
        vam_runtime::app_handler::set_read_only_view(see_read_only);
    }
}

/// Gives the calling process a mount namespace of its own in which `folder` is read-only, for the
/// logic of an app under test (`try_app`). The machine's own mounts stay as they are. It runs
/// between fork and exec: only system calls on prepared strings. Best effort, Landlock follows.
#[cfg(target_os = "linux")]
fn see_read_only(folder: &std::ffi::CStr) {
    let none = std::ptr::null();
    // SAFETY: valid C strings and null pointers where mount(2) takes them. A failure changes
    // nothing outside this process.
    unsafe {
        let private = libc::MS_REC | libc::MS_PRIVATE;
        if libc::unshare(libc::CLONE_NEWNS) != 0
            || libc::mount(none, c"/".as_ptr(), none, private, none.cast()) != 0
            || libc::mount(
                folder.as_ptr(),
                folder.as_ptr(),
                none,
                libc::MS_BIND,
                none.cast(),
            ) != 0
        {
            return;
        }
        let read_only = libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY;
        libc::mount(none, folder.as_ptr(), none, read_only, none.cast());
    }
}

/// True in the golden bake VM only (`vam_golden_bake=1` on the kernel command line).
pub fn golden_bake() -> bool {
    std::fs::read_to_string("/proc/cmdline")
        .map(|c| cmdline_has_golden_bake(&c))
        .unwrap_or(false)
}

pub fn instance_id() -> String {
    get_instance_id()
}

pub fn local_cid() -> u32 {
    #[cfg(target_os = "linux")]
    {
        get_local_cid()
    }
    #[cfg(not(target_os = "linux"))]
    {
        3
    }
}

/// The in-guest egress proxy always runs in the microVM.
pub fn egress_enabled() -> bool {
    true
}

/// Brings `lo` up, then serves the proxy on `127.0.0.1:3128` over `stream`.
pub async fn start_egress_proxy<S>(stream: S) -> Result<(), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    #[cfg(target_os = "linux")]
    if let Err(e) = bring_up_loopback() {
        eprintln!("[guest-agent] loopback up before proxy failed: {}", e);
    }
    #[cfg(target_os = "linux")]
    hold_proxy_port_if_requested();
    vam_runtime::start_guest_proxy("127.0.0.1:3128", stream)
        .await
        .map(|bound| {
            eprintln!(
                "[guest-agent] egress proxy tcp={:?} unix={:?}",
                bound.tcp, bound.unix
            );
        })
}

#[cfg(test)]
mod tests {
    /// The buffer `RNDADDENTROPY` reads: bits credited, byte count, then the bytes.
    #[test]
    fn rand_pool_info_layout() {
        let info = super::rand_pool_info(&[0xAA; 256]);
        assert_eq!(info.len(), 2 + 64);
        assert_eq!((info[0], info[1]), (2048, 256));
        assert!(info[2..].iter().all(|w| *w == 0xAAAA_AAAA));
        // A length that is not a whole number of words is padded, never cut.
        let odd = super::rand_pool_info(&[1, 2, 3, 4, 5]);
        assert_eq!((odd[0], odd[1], odd.len()), (40, 5, 4));
        assert_eq!(odd[3].to_ne_bytes(), [5, 0, 0, 0]);
    }

    use super::*;

    /// UA-R50: Landlock leaves a file's mode and times open to its owner; this view does not.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_is_read_only_for_one_process_alone() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::process::CommandExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("count.txt");
        std::fs::write(&file, "4").unwrap();
        let state = || {
            let m = std::fs::metadata(&file).unwrap();
            (m.mode(), m.mtime(), std::fs::read_to_string(&file).unwrap())
        };
        let before = state();
        let folder = std::ffi::CString::new(dir.path().as_os_str().as_bytes()).unwrap();
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            "chmod 777 $0; touch -d 2001-01-01 $0; echo 5 > $0; cat $0",
        ]);
        cmd.arg(&file);
        // SAFETY: the closure only makes system calls.
        unsafe {
            cmd.pre_exec(move || {
                see_read_only(&folder);
                Ok(())
            });
        }
        let out = cmd.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(said.matches("Read-only file system").count(), 3, "{said}");
        assert_eq!(out.stdout, b"4");
        assert_eq!(state(), before);
        // This process still writes.
        std::fs::write(&file, "6").unwrap();
    }

    #[cfg(target_os = "linux")]
    mod hand_over {
        use super::super::*;
        use std::os::unix::fs::{symlink, MetadataExt};
        use std::path::Path;

        fn is_root() -> bool {
            unsafe { libc::geteuid() == 0 }
        }

        fn owner(p: &Path) -> (u32, u32) {
            let m = std::fs::symlink_metadata(p).unwrap();
            (m.uid(), m.gid())
        }

        fn real_chown(p: &Path) -> io::Result<()> {
            lchown_path(p, 1000, 100)
        }

        fn run(root: &Path, skip_vam: bool) -> Vec<String> {
            let mut errs = Vec::new();
            hand_over_tree(root, skip_vam, 1000, 100, &mut real_chown, &mut |p, e| {
                errs.push(format!("{}: {e}", p.display()))
            });
            errs
        }

        #[test]
        fn links_stay_links_and_outside_target_keeps_owner() {
            if !is_root() {
                eprintln!("skip: needs root");
                return;
            }
            let tmp = tempfile::tempdir().unwrap();
            let outside = tmp.path().join("outside");
            std::fs::create_dir(&outside).unwrap();
            let secret = outside.join("secret.txt");
            std::fs::write(&secret, b"x").unwrap();
            let before = owner(&secret);
            assert_ne!(before, (1000, 100));
            let ws = tmp.path().join("workspace");
            std::fs::create_dir(&ws).unwrap();
            symlink(&secret, ws.join("link-file")).unwrap();
            symlink("/nonexistent/dangling", ws.join("dangling")).unwrap();
            symlink(&outside, ws.join("link-dir")).unwrap();
            let errs = run(&ws, true);
            assert!(errs.is_empty(), "{errs:?}");
            assert_eq!(owner(&secret), before);
            assert_eq!(owner(&outside), before);
            assert_eq!(owner(&ws.join("link-file")), (1000, 100));
            assert_eq!(owner(&ws.join("dangling")), (1000, 100));
            assert_eq!(owner(&ws.join("link-dir")), (1000, 100));
        }

        #[test]
        fn top_level_vam_is_skipped_but_nested_vam_is_handed_over() {
            if !is_root() {
                eprintln!("skip: needs root");
                return;
            }
            let tmp = tempfile::tempdir().unwrap();
            let ws = tmp.path().join("workspace");
            std::fs::create_dir_all(ws.join(".vam/threads")).unwrap();
            std::fs::write(ws.join(".vam/workspace.json"), b"{}").unwrap();
            std::fs::create_dir_all(ws.join("sub/.vam")).unwrap();
            std::fs::write(ws.join("sub/.vam/note.txt"), b"n").unwrap();
            std::fs::write(ws.join("a.txt"), b"a").unwrap();
            let vam_before = owner(&ws.join(".vam"));
            let errs = run(&ws, true);
            assert!(errs.is_empty(), "{errs:?}");
            assert_eq!(owner(&ws.join(".vam")), vam_before);
            assert_eq!(owner(&ws.join(".vam/threads")), vam_before);
            assert_eq!(owner(&ws.join(".vam/workspace.json")), vam_before);
            assert_eq!(owner(&ws), (1000, 100));
            assert_eq!(owner(&ws.join("a.txt")), (1000, 100));
            assert_eq!(owner(&ws.join("sub/.vam")), (1000, 100));
            assert_eq!(owner(&ws.join("sub/.vam/note.txt")), (1000, 100));
        }

        #[test]
        fn drive_hand_over_covers_tools_and_checkpoints_and_leaves_skills() {
            if !is_root() {
                eprintln!("skip: needs root");
                return;
            }
            let tmp = tempfile::tempdir().unwrap();
            let d = tmp.path();
            for dir in ["workspace/.vam", "tools/t1", "checkpoints/c1", "skills/s1"] {
                std::fs::create_dir_all(d.join(dir)).unwrap();
            }
            std::fs::write(d.join("tools/t1/run.sh"), b"#!/bin/sh").unwrap();
            std::fs::write(d.join("checkpoints/c1/state"), b"s").unwrap();
            std::fs::write(d.join("skills/s1/SKILLS.md"), b"s").unwrap();
            std::fs::write(d.join("workspace/.vam/workspace.json"), b"{}").unwrap();
            let skills_before = owner(&d.join("skills/s1/SKILLS.md"));
            let skills_dir_before = owner(&d.join("skills"));
            let vam_before = owner(&d.join("workspace/.vam"));
            hand_over_drive9_under(d, 1000, 100);
            for p in [
                "tools",
                "tools/t1",
                "tools/t1/run.sh",
                "checkpoints",
                "checkpoints/c1",
                "checkpoints/c1/state",
                "workspace",
            ] {
                assert_eq!(owner(&d.join(p)), (1000, 100), "{p}");
            }
            assert_eq!(owner(&d.join("skills")), skills_dir_before);
            assert_eq!(owner(&d.join("skills/s1/SKILLS.md")), skills_before);
            assert_eq!(owner(&d.join("skills/s1")), skills_before);
            assert_eq!(owner(&d.join("workspace/.vam")), vam_before);
            assert_eq!(owner(&d.join("workspace/.vam/workspace.json")), vam_before);
        }

        #[test]
        fn already_owned_entries_are_not_touched_again() {
            let tmp = tempfile::tempdir().unwrap();
            let ws = tmp.path().join("workspace");
            std::fs::create_dir_all(ws.join("d")).unwrap();
            std::fs::write(ws.join("d/f.txt"), b"f").unwrap();
            let me = owner(&ws);
            let mut touched = Vec::new();
            hand_over_tree(
                &ws,
                true,
                me.0,
                me.1,
                &mut |p| {
                    touched.push(p.to_path_buf());
                    Ok(())
                },
                &mut |_, _| {},
            );
            assert!(touched.is_empty(), "{touched:?}");
            // And with a different target, every entry is visited exactly once.
            let mut touched = Vec::new();
            hand_over_tree(
                &ws,
                true,
                me.0 + 1,
                me.1,
                &mut |p| {
                    touched.push(p.to_path_buf());
                    Ok(())
                },
                &mut |_, _| {},
            );
            assert_eq!(touched.len(), 3, "{touched:?}");
        }

        #[test]
        fn a_failing_entry_is_reported_and_the_walk_continues() {
            let tmp = tempfile::tempdir().unwrap();
            let ws = tmp.path().join("workspace");
            std::fs::create_dir_all(ws.join("a")).unwrap();
            std::fs::write(ws.join("a/bad.txt"), b"b").unwrap();
            std::fs::write(ws.join("a/good.txt"), b"g").unwrap();
            let me = owner(&ws);
            let mut seen = Vec::new();
            let mut errs = Vec::new();
            hand_over_tree(
                &ws,
                true,
                me.0 + 1,
                me.1,
                &mut |p| {
                    seen.push(p.to_path_buf());
                    if p.ends_with("bad.txt") {
                        Err(io::Error::from_raw_os_error(libc::EPERM))
                    } else {
                        Ok(())
                    }
                },
                &mut |p, e| errs.push(format!("{}: {e}", p.display())),
            );
            assert_eq!(errs.len(), 1, "{errs:?}");
            assert!(errs[0].contains("bad.txt"), "{errs:?}");
            assert!(seen.iter().any(|p| p.ends_with("good.txt")));
            assert_eq!(seen.len(), 4, "{seen:?}");
            // A root that cannot be read is reported too, never a panic.
            let mut errs = Vec::new();
            hand_over_tree(
                &tmp.path().join("missing"),
                true,
                1000,
                100,
                &mut |_| Ok(()),
                &mut |p, e| errs.push(format!("{}: {e}", p.display())),
            );
            assert_eq!(errs.len(), 1);
            assert!(errs[0].contains("missing"));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn block_ioctl_number_matches_linux_fs_h() {
        assert_eq!(BLKFLSBUF, (0x12 << 8) | 97);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn block_ioctl_on_non_block_file_errors_without_panic() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-disk");
        std::fs::write(&file, b"x").unwrap();
        assert!(blk_ioctl(file.to_str().unwrap(), BLKFLSBUF).is_err());
        assert!(blk_ioctl("/nonexistent/vdb", BLKFLSBUF).is_err());
    }

    #[test]
    fn image_test_cmdline_flag_is_matched_exactly() {
        assert!(cmdline_has_image_test("instance_id=vm vam_image_test=1\n"));
        assert!(!cmdline_has_image_test(
            "vam_image_test=0 xvam_image_test=1"
        ));
        assert!(!cmdline_has_image_test("vam_image_build=1"));
    }

    #[test]
    fn image_build_cmdline_flag_is_matched_exactly() {
        assert!(cmdline_has_image_build(
            "console=ttyS0 instance_id=vm vam_image_build=1 clocksource=kvm-clock\n"
        ));
        assert!(!cmdline_has_image_build("instance_id=vm cid=3"));
        assert!(!cmdline_has_image_build("vam_image_build=0"));
        assert!(!cmdline_has_image_build(
            "xvam_image_build=1 vam_image_build=10"
        ));
        assert!(!cmdline_has_image_build("vam_golden_bake=1"));
    }

    #[test]
    fn golden_bake_cmdline_flag_is_matched_exactly() {
        assert!(cmdline_has_golden_bake(
            "console=ttyS0 instance_id=vm cid=3 vam_golden_bake=1 clocksource=kvm-clock\n"
        ));
        assert!(!cmdline_has_golden_bake("instance_id=vm cid=3"));
        assert!(!cmdline_has_golden_bake("vam_golden_bake=0"));
        assert!(!cmdline_has_golden_bake(
            "xvam_golden_bake=1 vam_golden_bake=10"
        ));
        assert!(!cmdline_has_golden_bake(""));
    }

    #[test]
    fn hold_proxy_port_cmdline_flag_is_matched_exactly() {
        assert!(cmdline_has_hold_proxy_port(
            "instance_id=vm cid=3 vam_test_hold_proxy_port=1"
        ));
        assert!(!cmdline_has_hold_proxy_port("instance_id=vm cid=3"));
        assert!(!cmdline_has_hold_proxy_port("vam_test_hold_proxy_port=0"));
        assert!(!cmdline_has_hold_proxy_port(
            "xvam_test_hold_proxy_port=1 vam_test_hold_proxy_port=10"
        ));
        assert!(!cmdline_has_hold_proxy_port(""));
    }

    #[test]
    fn flush_drive9_tolerates_unmounted_paths() {
        // No /mnt/drive9 mount in unit tests; should not panic (EINVAL/ENOENT ignored).
        flush_drive9();
    }
}
