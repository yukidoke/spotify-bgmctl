use crate::error::BgmError;

pub const LOCK_FILE: &str = "/var/lock/bgmctl.lock";

// ── Unix implementation ──────────────────────────────────────

#[cfg(unix)]
mod imp {
    use super::*;
    use std::fs::OpenOptions;
    use std::os::unix::io::AsRawFd;

    pub struct LockGuard {
        _file: std::fs::File,
    }

    impl Drop for LockGuard {
        fn drop(&mut self) {
            // fd closed on drop releases the flock
        }
    }

    pub fn acquire_at(path: &std::path::Path) -> Result<LockGuard, BgmError> {
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .open(path)
            .map_err(|e| BgmError::Config(format!("failed to open lock file: {e}")))?;

        let ret = unsafe {
            libc::flock(
                file.as_raw_fd(),
                libc::LOCK_EX | libc::LOCK_NB,
            )
        };

        if ret != 0 {
            return Err(BgmError::LockHeld);
        }

        Ok(LockGuard { _file: file })
    }
}

// ── Non-Unix stub (Windows dev environment) ──────────────────

#[cfg(not(unix))]
mod imp {
    use super::*;

    pub struct LockGuard {
        _private: (),
    }

    pub fn acquire_at(_path: &std::path::Path) -> Result<LockGuard, BgmError> {
        Ok(LockGuard { _private: () })
    }
}

pub use imp::LockGuard;

pub fn acquire() -> Result<LockGuard, BgmError> {
    imp::acquire_at(std::path::Path::new(LOCK_FILE))
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::imp::acquire_at;
    use crate::error::BgmError;
    use tempfile::tempdir;

    #[test]
    fn test_acquire_succeeds() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("test.lock");
        let _guard = acquire_at(&path).expect("should acquire lock");
    }

    #[test]
    fn test_double_acquire_fails() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("test.lock");
        let _guard1 = acquire_at(&path).unwrap();
        let result = acquire_at(&path);
        assert!(
            matches!(result, Err(BgmError::LockHeld)),
            "expected LockHeld, got {:?}",
            result
        );
    }

    #[test]
    fn test_lock_released_on_drop() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("test.lock");

        {
            let _guard = acquire_at(&path).unwrap();
            assert!(acquire_at(&path).is_err());
        } // guard dropped

        // Should be acquirable again
        let _guard2 = acquire_at(&path).expect("should re-acquire after drop");
    }
}
