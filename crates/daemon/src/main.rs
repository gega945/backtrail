use std::process::ExitCode;

use backtrail_core::features::SessionKind;
use backtrail_core::paths::Paths;
use backtrail_daemon::service;
use tracing_subscriber::fmt::writer::MakeWriterExt;

fn main() -> ExitCode {
    let Some(paths) = Paths::from_env() else {
        eprintln!("backtraild: HOME is not set");
        return ExitCode::FAILURE;
    };
    if let Err(e) = backtrail_core::fsutil::create_private_dir(&paths.state_dir) {
        eprintln!("backtraild: cannot create state dir: {e}");
        return ExitCode::FAILURE;
    }
    let appender =
        tracing_appender::rolling::never(&paths.state_dir, backtrail_core::consts::LOG_FILE_NAME);
    let (file_writer, _guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt()
        .with_writer(file_writer.and(std::io::stderr.with_max_level(tracing::Level::WARN)))
        .with_ansi(false)
        .init();

    let exe = std::env::current_exe().unwrap_or_else(|_| "backtraild".into());
    match service::run(paths, exe, SessionKind::detect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("fatal: {e}");
            eprintln!("backtraild: {e}");
            ExitCode::FAILURE
        }
    }
}
