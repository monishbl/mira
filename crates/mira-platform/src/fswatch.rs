//! Wake on file changes instead of polling (Linux: inotify, on a thread
//! that sleeps in read() until something happens).

use std::path::Path;
use tokio::sync::mpsc;

/// Yields once per burst of changes to `names` in `dir` (written and
/// closed, renamed over, created, deleted). None where unsupported or when
/// `dir` can't be watched; callers then poll, slowly.
pub fn watch_dir(dir: &Path, names: &[&str]) -> Option<mpsc::Receiver<()>> {
    #[cfg(target_os = "linux")]
    return linux::watch_dir(dir, names);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (dir, names);
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    pub fn watch_dir(dir: &Path, names: &[&str]) -> Option<mpsc::Receiver<()>> {
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: plain syscalls on a descriptor this function owns.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM | libc::IN_CREATE | libc::IN_DELETE;
        // SAFETY: `path` is a valid C string for the duration of the call.
        if unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) } < 0 {
            unsafe { libc::close(fd) };
            return None;
        }
        let names: Vec<Vec<u8>> = names.iter().map(|n| n.as_bytes().to_vec()).collect();
        // One slot: a pending wake already says "look again".
        let (tx, rx) = mpsc::channel(1);
        let spawned = std::thread::Builder::new().name("mira-fswatch".into()).spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                // SAFETY: reads into a buffer of the given length.
                let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if hits(&buf[..n as usize], &names) {
                    let _ = tx.try_send(());
                }
                if tx.is_closed() {
                    break;
                }
            }
            unsafe { libc::close(fd) };
        });
        if spawned.is_err() {
            unsafe { libc::close(fd) };
            return None;
        }
        Some(rx)
    }

    /// Does a buffer of inotify events name one of `names`?
    fn hits(mut buf: &[u8], names: &[Vec<u8>]) -> bool {
        const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
        let mut hit = false;
        while buf.len() >= HEAD {
            // struct inotify_event { int wd; u32 mask, cookie, len; char name[len]; }
            let len = u32::from_ne_bytes(buf[12..16].try_into().unwrap()) as usize;
            let Some(name) = buf.get(HEAD..HEAD + len) else { break };
            let name = name.split(|b| *b == 0).next().unwrap_or_default();
            hit |= names.is_empty() || names.iter().any(|n| n == name);
            buf = &buf[HEAD + len..];
        }
        hit
    }

    #[cfg(test)]
    mod tests {
        #[tokio::test]
        async fn sees_a_write() {
            let d = std::env::temp_dir().join(format!("mira-fswatch-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            let mut rx = super::watch_dir(&d, &["focus.json"]).unwrap();
            std::fs::write(d.join("other.txt"), "x").unwrap();
            std::fs::write(d.join("focus.json"), "{}").unwrap();
            let got = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await;
            assert_eq!(got, Ok(Some(())));
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
