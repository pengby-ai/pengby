//! `haarness`, the name the `pengby` command had. It runs the `pengby` beside
//! it with the same arguments, so scripts, editor settings and schedules that
//! name the former command go on working. The installers put a link in its
//! place; this is for builds that come with both programs.
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let program = match std::env::current_exe() {
        Ok(path) => path.with_file_name(format!("pengby{}", std::env::consts::EXE_SUFFIX)),
        Err(error) => {
            eprintln!("haarness: cannot tell where this program is: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut command = Command::new(&program);
    command.args(std::env::args_os().skip(1));
    let error = run(command);
    match error {
        Ok(code) => code,
        Err(error) => {
            eprintln!("haarness: cannot run {}: {error}", program.display());
            ExitCode::from(127)
        }
    }
}

/// Becomes the program: the same process, terminal and signals.
#[cfg(unix)]
fn run(mut command: Command) -> std::io::Result<ExitCode> {
    use std::os::unix::process::CommandExt as _;
    Err(command.arg0("haarness").exec())
}

/// Waits for the program. Both get a Ctrl+C typed at the console, which is the
/// program's to answer, so this one stays until it has.
#[cfg(not(unix))]
fn run(mut command: Command) -> std::io::Result<ExitCode> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let status = runtime.block_on(async {
        let mut child = command.spawn()?;
        let waiting = tokio::task::spawn_blocking(move || child.wait());
        tokio::pin!(waiting);
        loop {
            tokio::select! {
                status = &mut waiting => return status.map_err(std::io::Error::other)?,
                _ = tokio::signal::ctrl_c() => {}
            }
        }
    })?;
    // Codes past a byte (a crash's) are a failure all the same.
    Ok(status.code().map_or(ExitCode::FAILURE, |code| {
        u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from)
    }))
}
