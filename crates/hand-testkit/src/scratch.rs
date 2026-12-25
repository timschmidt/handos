//! A folder for the files a test makes, deleted when the test ends, also when it fails.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A new, empty folder below `target/tmp`. Dropping it deletes it with all it holds, and a failing test drops
/// it too. A test that was killed cannot do that, so the next [`Scratch::new`] deletes what it left.
///
/// Keep the value in a variable for as long as the files are needed: `let dir = Scratch::new("cards");`
#[derive(Debug)]
pub struct Scratch(PathBuf);

/// Folders made by this process so far.
static NEXT: AtomicU32 = AtomicU32::new(0);

impl Scratch {
    /// `name` only helps to recognise the folder while the test runs; it need not be unique.
    #[must_use]
    pub fn new(name: &str) -> Scratch {
        let base = base();
        if NEXT.load(Ordering::Relaxed) == 0 {
            sweep(&base);
        }
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("scratch-{}-{n}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("cannot make {}: {e}", dir.display()));
        Scratch(dir)
    }
}

impl Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `target/tmp`, next to the profile folder that holds the running test (`target/debug/deps/…`).
fn base() -> PathBuf {
    let exe = std::env::current_exe().expect("the path of the running test");
    let target = exe.ancestors().find(|p| p.join("CACHEDIR.TAG").exists()).unwrap_or_else(|| Path::new("target"));
    target.join("tmp")
}

/// Delete the folders of processes that no longer run.
fn sweep(base: &Path) {
    let Ok(all) = std::fs::read_dir(base) else { return };
    for e in all.flatten() {
        let name = e.file_name();
        let pid = name.to_str().and_then(|n| n.strip_prefix("scratch-")).and_then(|n| n.split('-').next());
        // Only Linux tells through /proc who runs; elsewhere leave everything.
        if let Some(pid) = pid
            && Path::new("/proc/self").exists()
            && !Path::new("/proc").join(pid).exists()
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_test_leaves_nothing() {
        let seen = std::sync::Mutex::new(PathBuf::new());
        let failed = std::panic::catch_unwind(|| {
            let dir = Scratch::new("fails");
            std::fs::write(dir.join("card.img"), b"x").unwrap();
            *seen.lock().unwrap() = dir.to_path_buf();
            panic!("on purpose");
        });
        assert!(failed.is_err());
        let path = seen.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(path.file_name().is_some() && !path.exists());
    }

    #[test]
    fn what_a_killed_test_left_goes_next_time() {
        // Process numbers end below this one on Linux.
        let old = base().join("scratch-999999999-0-killed");
        std::fs::create_dir_all(&old).unwrap();
        let own = Scratch::new("own");
        sweep(&base());
        assert!(!old.exists() && own.exists());
    }
}
