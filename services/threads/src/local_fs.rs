//! # THE DAEMON'S HANDS IN PLACES A LOCAL TURN CAN WRITE: never through a link
//!
//! A local turn may write its working directory, its temporary directory and
//! its own CLI config directory. The daemon (unsandboxed, with the user's full
//! access) also reads, writes and removes files in the config directory: the
//! settings it hands the CLI, the CLI state file it sanitises, the links and
//! special files it clears, the transcripts it scrubs before a spawn.
//!
//! Every such operation goes through this module. A path is walked from `/`
//! one component at a time with `openat(O_DIRECTORY | O_NOFOLLOW)`, and every
//! act is on the opened handle (`openat`, `mkdirat`, `renameat`, `unlinkat`,
//! `fstatat(AT_SYMLINK_NOFOLLOW)`, `fdopendir`). Nothing checks a path and
//! then resolves it again: a component swapped for a link between two calls
//! makes the second call fail; it is never followed (L13i P1: a process that
//! outlived the sweep swapped a directory for a link, and the daemon deleted
//! links in a directory the turn cannot touch and wrote a file into
//! `~/.ssh`). Files are read `O_NOFOLLOW | O_NONBLOCK` (a fifo never blocks)
//! and only if `fstat` says regular and within a bound; written as a NEW 0600
//! file renamed over the name (a rename replaces a link, it never writes
//! through one). Only macOS's own `/var`, `/tmp` and `/etc` are spelled
//! through `/private`.
//!
//! And the daemon calls these only after a sweep came back empty (nothing of
//! the turn can run, `local_sandbox::sweep_report`), or not at all (the
//! thread is quarantined).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The largest single file the daemon copies out of a turn-writable place.
pub const MAX_FILE: u64 = 2 << 30;
/// The largest JSON state file it parses.
pub const MAX_JSON: u64 = 16 << 20;
/// Tree walks: at most this deep and this many entries.
pub const MAX_DEPTH: usize = 12;
pub const MAX_ENTRIES: usize = 200_000;

// ─────────────────────────────────────────────────────────────────────────────
// L13i P1: every path is walked from `/` one component at a time with
// `openat(O_NOFOLLOW)`, and every act is on the opened handle (`openat`,
// `mkdirat`, `renameat`, `unlinkat`, `fstatat(AT_SYMLINK_NOFOLLOW)`,
// `fdopendir`). No path is checked and then re-resolved: a component a
// process swapped for a link between two calls makes the second call FAIL,
// it is never followed.
// ─────────────────────────────────────────────────────────────────────────────

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

fn me() -> u32 {
    // SAFETY: getuid has no failure mode.
    unsafe { libc::getuid() }
}

fn cstr(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| format!("{s:?} holds a NUL"))
}

fn os_err(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// A one-component name (no `/`, not `.`/`..`, not empty).
fn plain_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(format!("{name:?} is not a plain file name"));
    }
    Ok(())
}

/// macOS's own top-level links (`/var`, `/tmp`, `/etc` → `/private/…`) are
/// spelled out; every other component must be a real directory.
fn system_spelling(p: &Path) -> PathBuf {
    // Spelled from single components, so no absolute temporary path is
    // compiled into the binary (a release bundle refuses one).
    for top in ["var", "tmp", "etc"] {
        if let Ok(rest) = p.strip_prefix(Path::new("/").join(top)) {
            return Path::new("/").join("private").join(top).join(rest);
        }
    }
    p.to_path_buf()
}

fn openat_dir(dirfd: RawFd, name: &str) -> Result<OwnedFd, String> {
    let c = cstr(name)?;
    // SAFETY: plain syscall on a valid fd and a NUL-terminated name.
    let fd = unsafe { libc::openat(dirfd, c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: valid fd, name and out pointer.
        let link = unsafe { libc::fstatat(dirfd, c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } == 0
            && st.st_mode & libc::S_IFMT == libc::S_IFLNK;
        return Err(if link { format!("{name} is a symbolic link, not the directory the daemon made") } else { format!("{name}: {e}") });
    }
    // SAFETY: fd was just returned by openat and is owned here.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// A directory opened without a link at any component.
pub struct Dir {
    fd: OwnedFd,
    path: PathBuf,
}

impl Dir {
    /// Walk an ABSOLUTE path from `/`, never following a link.
    pub fn open(p: &Path) -> Result<Dir, String> {
        let p = system_spelling(p);
        if !p.is_absolute() {
            return Err(format!("{} is not absolute", p.display()));
        }
        let root = cstr("/")?;
        // SAFETY: plain open of "/".
        let fd = unsafe { libc::open(root.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(os_err("/"));
        }
        // SAFETY: owned from here.
        let mut cur = unsafe { OwnedFd::from_raw_fd(fd) };
        for comp in p.components() {
            match comp {
                std::path::Component::RootDir => continue,
                std::path::Component::Normal(n) => {
                    let n = n.to_str().ok_or_else(|| format!("{} is not UTF-8", p.display()))?;
                    cur = openat_dir(cur.as_raw_fd(), n).map_err(|e| format!("{}: {e}", p.display()))?;
                }
                _ => return Err(format!("{} has a `.` or `..` component", p.display())),
            }
        }
        Ok(Dir { fd: cur, path: p })
    }

    fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// `fstat` of this directory.
    pub fn stat(&self) -> Result<libc::stat, String> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: valid fd, valid out pointer.
        if unsafe { libc::fstat(self.raw(), &mut st) } != 0 {
            return Err(os_err(&self.path.display().to_string()));
        }
        Ok(st)
    }

    /// `fstatat(name, AT_SYMLINK_NOFOLLOW)`.
    pub fn lstat(&self, name: &str) -> Option<libc::stat> {
        let c = cstr(name).ok()?;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: valid fd, name and out pointer.
        (unsafe { libc::fstatat(self.raw(), c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } == 0).then_some(st)
    }

    /// A child directory (no link), made 0700 first when `create`.
    pub fn sub(&self, name: &str, create: bool) -> Result<Dir, String> {
        plain_name(name)?;
        if create {
            let c = cstr(name)?;
            // SAFETY: valid fd and name; EEXIST is fine (checked by the open).
            unsafe { libc::mkdirat(self.raw(), c.as_ptr(), 0o700) };
        }
        let fd = openat_dir(self.raw(), name).map_err(|e| format!("{}/{e}", self.path.display()))?;
        let d = Dir { fd, path: self.path.join(name) };
        if d.stat()?.st_uid != me() {
            return Err(format!("{} is not owned by this user", d.path.display()));
        }
        Ok(d)
    }

    /// A regular file child, opened without following a link, non-blocking
    /// (a FIFO never hangs), at most `max` bytes.
    pub fn open_file(&self, name: &str, max: u64) -> Result<(std::fs::File, u64), String> {
        plain_name(name)?;
        let c = cstr(name)?;
        // SAFETY: valid fd and name.
        let fd = unsafe { libc::openat(self.raw(), c.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(os_err(&self.path.join(name).display().to_string()));
        }
        // SAFETY: owned from here.
        let f = unsafe { std::fs::File::from_raw_fd(fd) };
        let m = f.metadata().map_err(|e| e.to_string())?;
        if !m.is_file() {
            return Err(format!("{} is not a regular file", self.path.join(name).display()));
        }
        if m.len() > max {
            return Err(format!("{} is {} bytes, over the {max}-byte bound", self.path.join(name).display(), m.len()));
        }
        Ok((f, m.len()))
    }

    /// Write `name` from `src` as a NEW 0600 file renamed into place.
    pub fn replace_from(&self, name: &str, src: &mut dyn Read, max: u64) -> Result<u64, String> {
        plain_name(name)?;
        let tmpname = format!(".{name}.daemon-{}", crate::local_sandbox::nonce());
        let tc = cstr(&tmpname)?;
        let nc = cstr(name)?;
        // SAFETY: valid fd and name.
        let fd = unsafe {
            libc::openat(self.raw(), tc.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_uint)
        };
        if fd < 0 {
            return Err(os_err(&format!("creating {}", self.path.join(&tmpname).display())));
        }
        // SAFETY: owned from here.
        let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
        let mut n = 0u64;
        let mut buf = vec![0u8; 1 << 16];
        let r = (|| -> Result<(), String> {
            loop {
                let k = src.read(&mut buf).map_err(|e| e.to_string())?;
                if k == 0 {
                    return Ok(());
                }
                n += k as u64;
                if n > max {
                    return Err(format!("more than {max} bytes"));
                }
                f.write_all(&buf[..k]).map_err(|e| e.to_string())?;
            }
        })();
        let r = r.and_then(|()| f.sync_all().map_err(|e| e.to_string()));
        drop(f);
        // SAFETY: valid fds and names; renameat never follows the destination.
        let ok = r.is_ok() && unsafe { libc::renameat(self.raw(), tc.as_ptr(), self.raw(), nc.as_ptr()) } == 0;
        if !ok {
            let e = r.err().unwrap_or_else(|| os_err("rename"));
            unsafe { libc::unlinkat(self.raw(), tc.as_ptr(), 0) };
            return Err(format!("writing {}: {e}", self.path.join(name).display()));
        }
        Ok(n)
    }

    /// A NEW 0600 file `name` in this directory, for writing (never through a
    /// link, never an existing name).
    pub fn create_new(&self, name: &str) -> Result<std::fs::File, String> {
        plain_name(name)?;
        let c = cstr(name)?;
        // SAFETY: valid fd and name.
        let fd = unsafe {
            libc::openat(self.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_uint)
        };
        if fd < 0 {
            return Err(os_err(&format!("creating {}", self.path.join(name).display())));
        }
        // SAFETY: owned from here.
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }

    /// `fsync` of this directory (a rename in it becomes durable).
    pub fn sync(&self) {
        // SAFETY: valid fd.
        unsafe { libc::fsync(self.raw()) };
    }

    /// This directory's path as walked.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Unlink `name` if it is not a directory (a link is removed itself).
    pub fn remove(&self, name: &str) {
        if plain_name(name).is_err() {
            return;
        }
        if let Some(st) = self.lstat(name) {
            if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
                if let Ok(c) = cstr(name) {
                    // SAFETY: valid fd and name; unlinkat never follows.
                    unsafe { libc::unlinkat(self.raw(), c.as_ptr(), 0) };
                }
            }
        }
    }

    /// Rename `name` to `to` inside this directory (never follows either).
    pub fn rename(&self, name: &str, to: &str) -> Result<(), String> {
        plain_name(name)?;
        plain_name(to)?;
        let (a, b) = (cstr(name)?, cstr(to)?);
        // SAFETY: valid fds and names.
        if unsafe { libc::renameat(self.raw(), a.as_ptr(), self.raw(), b.as_ptr()) } != 0 {
            return Err(os_err(&format!("renaming {name}")));
        }
        Ok(())
    }

    /// Entries: (name, kind) from the opened handle, never through a path.
    pub fn entries(&self) -> Vec<(String, Kind)> {
        // SAFETY: dup a valid fd; fdopendir takes ownership of the dup.
        let dupfd = unsafe { libc::dup(self.raw()) };
        if dupfd < 0 {
            return Vec::new();
        }
        let dp = unsafe { libc::fdopendir(dupfd) };
        if dp.is_null() {
            unsafe { libc::close(dupfd) };
            return Vec::new();
        }
        unsafe { libc::rewinddir(dp) };
        let mut out = Vec::new();
        loop {
            // SAFETY: dp is a valid DIR*.
            let e = unsafe { libc::readdir(dp) };
            if e.is_null() || out.len() >= MAX_ENTRIES {
                break;
            }
            // SAFETY: d_name is NUL-terminated.
            let name = unsafe { std::ffi::CStr::from_ptr((*e).d_name.as_ptr()) }.to_string_lossy().to_string();
            if name == "." || name == ".." {
                continue;
            }
            let kind = match self.lstat(&name) {
                Some(st) => match st.st_mode & libc::S_IFMT {
                    libc::S_IFDIR => Kind::Dir,
                    libc::S_IFREG => Kind::File(st.st_size as u64),
                    libc::S_IFLNK => Kind::Link,
                    _ => Kind::Other,
                },
                None => Kind::Other,
            };
            out.push((name, kind));
        }
        // SAFETY: closes the dup.
        unsafe { libc::closedir(dp) };
        out
    }
}

/// What a directory entry is, by `lstat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File(u64),
    Link,
    Other,
}

/// A verified directory's facts.
#[derive(Debug, Clone, Copy)]
pub struct DirInfo {
    pub dev: u64,
    pub ino: u64,
}

/// `p` is a real directory (no link at any component) owned by this user.
pub fn real_dir(p: &Path) -> Result<DirInfo, String> {
    let d = Dir::open(p)?;
    let st = d.stat()?;
    if st.st_uid != me() {
        return Err(format!("{} is not owned by this user", p.display()));
    }
    Ok(DirInfo { dev: st.st_dev as u64, ino: st.st_ino as u64 })
}

fn split(p: &Path) -> Result<(Dir, String), String> {
    let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("{} has no file name", p.display()))?.to_string();
    let parent = p.parent().ok_or_else(|| format!("{} has no parent", p.display()))?;
    Ok((Dir::open(parent)?, name))
}

/// `parent/name` as a real directory: made (0700) when absent; refused when
/// it exists as anything but a real directory. Returns the path.
pub fn ensure_real_subdir(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let d = Dir::open(parent)?;
    d.sub(name, true)?;
    Ok(parent.join(name))
}

/// Open `p` for reading only if it is a regular file of at most `max`
/// bytes, with no link at any component.
pub fn open_regular(p: &Path, max: u64) -> Result<(std::fs::File, u64), String> {
    let (d, name) = split(p)?;
    d.open_file(&name, max)
}

/// The length of `p` if it is a regular file (no link anywhere), else 0.
pub fn regular_len(p: &Path) -> u64 {
    match split(p) {
        Ok((d, name)) => match d.lstat(&name) {
            Some(st) if st.st_mode & libc::S_IFMT == libc::S_IFREG => st.st_size as u64,
            _ => 0,
        },
        Err(_) => 0,
    }
}

/// Write `dir/name` from `src` as a NEW 0600 file renamed into place.
pub fn replace_file_from(dir: &Path, name: &str, src: &mut dyn Read, max: u64) -> Result<u64, String> {
    Dir::open(dir)?.replace_from(name, src, max)
}

/// [`replace_file_from`] with bytes.
pub fn replace_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    replace_file_from(dir, name, &mut &bytes[..], bytes.len() as u64).map(|_| ())
}

/// Copy the regular file `src` to `dir/name`, no link anywhere on either side.
pub fn copy_regular(src: &Path, dir: &Path, name: &str, max: u64) -> Result<u64, String> {
    let (mut f, _) = open_regular(src, max)?;
    replace_file_from(dir, name, &mut f, max)
}

/// Read a regular file of at most `max` bytes, no link anywhere.
pub fn read_regular(p: &Path, max: u64) -> Result<Vec<u8>, String> {
    let (mut f, len) = open_regular(p, max)?;
    let mut v = Vec::with_capacity(len as usize);
    f.read_to_end(&mut v).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(v)
}

/// Truncate the regular file `p` (no link anywhere) to `len` bytes.
pub fn truncate_regular(p: &Path, len: u64) -> Result<(), String> {
    let (d, name) = split(p)?;
    plain_name(&name)?;
    let c = cstr(&name)?;
    // SAFETY: valid fd and name.
    let fd = unsafe { libc::openat(d.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(os_err(&p.display().to_string()));
    }
    // SAFETY: owned from here.
    let f = unsafe { std::fs::File::from_raw_fd(fd) };
    if !f.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err(format!("{} is not a regular file", p.display()));
    }
    f.set_len(len).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())
}

/// Remove `dir/name` if it is not a directory.
pub fn remove_name(dir: &Path, name: &str) {
    if let Ok(d) = Dir::open(dir) {
        d.remove(name);
    }
}

/// The entries of `p` (name, is a real directory), from its opened handle.
pub fn list(p: &Path) -> Result<Vec<(String, bool)>, String> {
    let d = Dir::open(p)?;
    Ok(d.entries().into_iter().map(|(n, k)| (n, k == Kind::Dir)).collect())
}

/// Copy the tree `src` into `dst` without following anything: every level
/// is opened from its parent's handle; real directories are recursed,
/// regular files copied when the source is the longer, everything else
/// skipped. Bounded.
pub fn copy_tree(src: &Path, dst: &Path) -> usize {
    let (Ok(s), Ok(d)) = (Dir::open(src), Dir::open(dst)) else { return 0 };
    let mut budget = (MAX_ENTRIES, MAX_FILE);
    copy_tree_at(&s, &d, 0, &mut budget)
}

/// [`copy_tree`] between two opened directories.
pub fn copy_tree_dirs(src: &Dir, dst: &Dir) -> usize {
    let mut budget = (MAX_ENTRIES, MAX_FILE);
    copy_tree_at(src, dst, 0, &mut budget)
}

fn copy_tree_at(src: &Dir, dst: &Dir, depth: usize, budget: &mut (usize, u64)) -> usize {
    if depth > MAX_DEPTH {
        return 0;
    }
    let mut n = 0;
    for (name, kind) in src.entries() {
        if budget.0 == 0 {
            break;
        }
        budget.0 -= 1;
        match kind {
            Kind::Dir => {
                if let (Ok(s2), Ok(d2)) = (src.sub(&name, false), dst.sub(&name, true)) {
                    n += copy_tree_at(&s2, &d2, depth + 1, budget);
                }
            }
            Kind::File(len) => {
                let have = match dst.lstat(&name) {
                    Some(st) if st.st_mode & libc::S_IFMT == libc::S_IFREG => st.st_size as u64,
                    _ => 0,
                };
                if len <= budget.1 && len > have {
                    if let Ok((mut f, _)) = src.open_file(&name, budget.1) {
                        if dst.replace_from(&name, &mut f, budget.1).is_ok() {
                            budget.1 -= len;
                            n += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    n
}

/// Remove every symbolic link under `dir`, never following one. Bounded.
pub fn unlink_symlinks(dir: &Path) -> usize {
    let Ok(d) = Dir::open(dir) else { return 0 };
    let mut left = MAX_ENTRIES;
    unlink_at(&d, 0, &mut left)
}

fn unlink_at(d: &Dir, depth: usize, left: &mut usize) -> usize {
    if depth > MAX_DEPTH {
        return 0;
    }
    let mut n = 0;
    for (name, kind) in d.entries() {
        if *left == 0 {
            break;
        }
        *left -= 1;
        match kind {
            Kind::Link => {
                d.remove(&name);
                n += 1;
            }
            Kind::Dir => {
                if let Ok(s) = d.sub(&name, false) {
                    n += unlink_at(&s, depth + 1, left);
                }
            }
            _ => {}
        }
    }
    n
}

/// `(dev, ino)` of a verified real directory.
pub fn identity(m: &DirInfo) -> String {
    format!("{} {}", m.dev, m.ino)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// **L13i P1: NO LINK AT ANY COMPONENT.** A directory swapped for a
    /// link ABOVE the last component (what a surviving process did during the
    /// carry) is never followed: not to list, read, create or write.
    #[test]
    fn a_link_at_any_component_is_never_followed() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join("Library/LaunchAgents")).unwrap();
        std::fs::write(home.join(".ssh/id_ed25519"), "SECRET").unwrap();
        let cfg = root.join("cfg");
        std::fs::create_dir_all(cfg.join("projects")).unwrap();
        // projects/side -> HOME: a component in the middle of every path below.
        symlink(&home, cfg.join("projects/side")).unwrap();
        let mid = cfg.join("projects/side");
        assert!(real_dir(&mid.join(".ssh")).is_err(), "a real dir reached through a link is not real");
        assert!(open_regular(&mid.join(".ssh/id_ed25519"), MAX_FILE).is_err(), "no read through a link");
        assert!(read_regular(&mid.join(".ssh/id_ed25519"), MAX_FILE).is_err());
        assert_eq!(regular_len(&mid.join(".ssh/id_ed25519")), 0);
        assert!(ensure_real_subdir(&mid.join("Library"), "LaunchAgents").is_err(), "no mkdir/open through a link");
        assert!(replace_file(&mid.join("Library/LaunchAgents"), "evil.plist", b"x").is_err(), "no write through a link");
        assert!(!home.join("Library/LaunchAgents/evil.plist").exists());
        let out = root.join("out");
        std::fs::create_dir_all(&out).unwrap();
        assert_eq!(copy_tree(&mid.join(".ssh"), &out), 0, "no tree copied through a link");
        assert!(copy_regular(&mid.join(".ssh/id_ed25519"), &out, "k", MAX_FILE).is_err());
        assert!(!out.join("k").exists() && !out.join("id_ed25519").exists());
        assert!(list(&mid).is_err(), "no listing through a link");
        assert_eq!(unlink_symlinks(&mid), 0);
        assert!(home.join(".ssh/id_ed25519").is_file());
    }

    #[test]
    fn nothing_here_follows_a_link() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let outside = root.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("victim"), "VICTIM").unwrap();
        let work = root.join("work");
        std::fs::create_dir(&work).unwrap();
        // A link as a directory: refused, never created through.
        symlink(&outside, work.join("linkdir")).unwrap();
        assert!(real_dir(&work.join("linkdir")).is_err());
        assert!(ensure_real_subdir(&work, "linkdir").is_err());
        // A link as a file: not read, not written through.
        symlink(outside.join("victim"), work.join("f")).unwrap();
        assert!(open_regular(&work.join("f"), MAX_FILE).is_err());
        replace_file(&work, "f", b"NEW").unwrap();
        assert_eq!(std::fs::read_to_string(outside.join("victim")).unwrap(), "VICTIM");
        assert_eq!(std::fs::read_to_string(work.join("f")).unwrap(), "NEW");
        assert!(!std::fs::symlink_metadata(work.join("f")).unwrap().file_type().is_symlink());
        // A dangling link to a file that would be created: not created.
        symlink(outside.join("planted.plist"), work.join("g")).unwrap();
        replace_file(&work, "g", b"x").unwrap();
        assert!(!outside.join("planted.plist").exists());
        // A FIFO is not read (and does not block).
        let fifo = work.join("fifo");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        unsafe { libc::mkfifo(c.as_ptr(), 0o600) };
        assert!(open_regular(&fifo, MAX_FILE).is_err());
        // Trees: links skipped; unlink removes links only.
        let src = root.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/a"), "a").unwrap();
        symlink(outside.join("victim"), src.join("sub/b")).unwrap();
        symlink(&outside, src.join("sub/c")).unwrap();
        let dst = root.join("dst");
        std::fs::create_dir(&dst).unwrap();
        assert_eq!(copy_tree(&src, &dst), 1);
        assert!(dst.join("sub/a").is_file() && !dst.join("sub/b").exists() && !dst.join("sub/c").exists());
        assert_eq!(unlink_symlinks(&src), 2);
        assert!(outside.join("victim").is_file());
        // Sizes are bounded.
        std::fs::write(work.join("big"), vec![0u8; 100]).unwrap();
        assert!(open_regular(&work.join("big"), 10).is_err());
    }
}
