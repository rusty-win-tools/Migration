use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub struct Monitor {
    stop: AtomicBool,
    pub progress: Mutex<(String, usize, usize)>,
}

impl Monitor {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    pub fn at(&self, name: &str, done: usize, total: usize) {
        *self.progress.lock().unwrap() = (name.to_owned(), done, total);
    }
}

#[derive(serde::Serialize)]
pub struct Record {
    pub package: bool,
    pub name: String,
    pub ok: bool,
    pub detail: String,
}
