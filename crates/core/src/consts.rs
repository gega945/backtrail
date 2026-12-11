pub const APP_NAME: &str = "backtrail";
pub const DAEMON_NAME: &str = "backtraild";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const DB_FILE_NAME: &str = "backtrail.db";
pub const CONFIG_FILE_NAME: &str = "config.toml";
pub const SOCKET_FILE_NAME: &str = "backtrail.sock";
pub const LOCK_FILE_NAME: &str = "backtrail.lock";
pub const LOG_FILE_NAME: &str = "backtraild.log";
pub const AUTOSTART_FILE_NAME: &str = "backtraild.desktop";

pub const HEARTBEAT_SECS: u64 = 60;
