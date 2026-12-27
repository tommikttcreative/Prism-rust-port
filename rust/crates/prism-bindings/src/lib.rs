use std::sync::{Arc, Mutex};

#[derive(uniffi::Object)]
pub struct RefusalRun {
    inner: Mutex<prism_core::RefusalRun>,
}

#[uniffi::export]
impl RefusalRun {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(prism_core::RefusalRun::new()),
        })
    }

    pub fn in_a_row(&self) -> u32 {
        self.inner.lock().expect("refusal run lock").in_a_row()
    }

    pub fn holds_autoplay(&self) -> bool {
        self.inner
            .lock()
            .expect("refusal run lock")
            .holds_autoplay()
    }

    pub fn refused(&self) -> bool {
        self.inner.lock().expect("refusal run lock").refused()
    }

    pub fn over(&self) -> bool {
        self.inner.lock().expect("refusal run lock").over()
    }
}

uniffi::setup_scaffolding!();
