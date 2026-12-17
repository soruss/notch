use std::path::PathBuf;

/// `~/.notch-island`, home of the socket, the log and the hook helper.
pub fn support_dir() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".notch-island")
}

/// Where the app listens for events from the hook helper.
pub fn socket() -> PathBuf {
    support_dir().join("island.sock")
}

pub fn log() -> PathBuf {
    support_dir().join("island.log")
}
