//! How Pengby starts the programs it runs in the background.

use std::process::Command;

/// Windows' `CREATE_NO_WINDOW` creation flag: a console program gets a
/// console nobody sees.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Keeps Windows from opening a console window for `command`. Desktop runs
/// Pengby without a console, so every console program it starts would flash
/// one of its own. For programs that work in the background only: one a
/// person types into needs the terminal it was started in. Elsewhere there is
/// nothing to do.
///
/// It replaces creation flags set before it, and flags set after replace it.
pub fn without_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::without_window;
    use std::process::Command;

    #[test]
    fn a_command_without_a_window_still_runs_with_its_arguments_and_output() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/d", "/c", "echo", "ready"]);
            command
        } else {
            let mut command = Command::new("echo");
            command.arg("ready");
            command
        };
        let output = without_window(&mut command).output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ready");
    }
}
