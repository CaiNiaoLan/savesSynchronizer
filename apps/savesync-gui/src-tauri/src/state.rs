use savesync_core::config::AppConfig;
use savesync_core::crypto::CryptoKey;
use std::path::PathBuf;
#[cfg(desktop)]
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub struct AppState {
    pub cfg_path: PathBuf,
    pub cfg: Mutex<AppConfig>,
    pub key: Mutex<Option<CryptoKey>>,
    /// Serializes heavy scan/sync/restore operations inside the GUI process.
    pub op_lock: Arc<Mutex<()>>,
    /// True when the tray icon was created successfully, so closing the window
    /// can hide it instead of exiting.
    #[cfg(desktop)]
    pub tray_available: AtomicBool,
}

impl AppState {
    pub fn new(cfg_path: PathBuf, cfg: AppConfig) -> Self {
        Self {
            cfg_path,
            cfg: Mutex::new(cfg),
            key: Mutex::new(None),
            op_lock: Arc::new(Mutex::new(())),
            #[cfg(desktop)]
            tray_available: AtomicBool::new(false),
        }
    }
}
