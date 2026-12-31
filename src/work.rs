use anyhow::{Result, ensure};
use pulse_ui::egui;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Default, Clone)]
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
        ensure!(!self.cancelled(), "Cancelled. Completed items are kept");
        Ok(())
    }

    pub fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    pub fn at(&self, label: &str, path: &Path) -> Result<()> {
        self.check()?;
        let mut data = self.stats.lock().unwrap();
        data.label = format!("{label}  ·  {}", path.display());
        data.current = 0;
        data.size = 0;
        Ok(())
    }
}

pub struct Task<T> {
    pub progress: Progress,
    result: mpsc::Receiver<Result<T>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl<T: Send + 'static> Task<T> {
    pub fn start(
        ctx: &egui::Context,
        label: &str,
        work: impl FnOnce(&Progress) -> Result<T> + Send + 'static,
    ) -> Self {
        let (send, result) = mpsc::sync_channel(1);
        let progress = Progress::default();
        progress.stats.lock().unwrap().label = label.into();
        let worker = progress.clone();
        let ctx = ctx.clone();
        let handle = thread::spawn(move || {
            let answer = work(&worker);
            let _ = send.send(answer);
            ctx.request_repaint();
        });
        Self {
            progress,
            result,
            handle: Some(handle),
        }
    }

    pub fn take(&self) -> Option<Result<T>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("Worker stopped unexpectedly")))
            }
        }
    }

    pub fn cancel(&self) {
        self.progress.stopped.store(true, Ordering::Relaxed);
    }

    pub fn stop_and_wait(&mut self) {
        self.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.progress.stopped.store(true, Ordering::Relaxed);
    }
}
