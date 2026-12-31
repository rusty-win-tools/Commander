//! Share the classic browser and verified no-replace transfer implementation without its UI.
#[path = r"..\..\..\src\files.rs"]
pub mod files;
#[path = r"..\..\..\src\guard.rs"]
pub mod guard;

pub mod browser {
    use crate::support as pulse_ui;
    include!(r"..\..\..\src\browser.rs");
}

pub mod support {
    use std::{
        io::{self, Write},
        path::Path,
    };

    pub fn save(path: &Path, bytes: Vec<u8>) -> io::Result<()> {
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    pub fn bytes(value: u64) -> String {
        let mut size = value as f64;
        for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
            if size < 1024.0 {
                return if unit == "B" {
                    format!("{value} B")
                } else {
                    format!("{size:.1} {unit}")
                };
            }
            size /= 1024.0;
        }
        format!("{size:.1} EiB")
    }
}

pub mod work {
    use anyhow::{Result, ensure};
    use serde::Serialize;
    use std::{
        path::Path,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    #[derive(Default, Serialize)]
    pub struct Stats {
        pub label: String,
        pub scanned: usize,
        pub done: usize,
        pub total: usize,
        pub bytes: u64,
        pub current: u64,
        pub size: u64,
    }

    #[derive(Default, Clone)]
    pub struct Progress {
        pub stopped: Arc<AtomicBool>,
        pub stats: Arc<Mutex<Stats>>,
    }

    impl Progress {
        pub fn check(&self) -> Result<()> {
            ensure!(!self.cancelled(), "Cancelled. Completed items are kept.");
            Ok(())
        }

        pub fn cancelled(&self) -> bool {
            self.stopped.load(Ordering::Relaxed)
        }

        pub fn at(&self, label: &str, path: &Path) -> Result<()> {
            self.check()?;
            let mut stats = self.stats.lock().unwrap();
            stats.label = format!("{label} · {}", path.display());
            stats.current = 0;
            stats.size = 0;
            Ok(())
        }
    }
}
