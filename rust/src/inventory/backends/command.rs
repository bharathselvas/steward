use std::ffi::OsString;
use std::process::{Output, Stdio};
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;

#[derive(Debug)]
pub(crate) enum CommandError {
    Unavailable(String),
    Failed(String),
}

pub(crate) async fn output(
    program: &str,
    arguments: &[OsString],
    timeout_duration: Duration,
) -> Result<Output, CommandError> {
    let command = Command::new(program)
        .args(arguments)
        .env("LC_ALL", "C")
        // Nothing here can answer a prompt, so never wait at one.
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();

    match timeout(timeout_duration, command).await {
        Err(_) => Err(CommandError::Failed(format!(
            "{program} timed out after {} seconds",
            timeout_duration.as_secs()
        ))),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Err(
            CommandError::Unavailable(format!("{program} is not installed or not on PATH")),
        ),
        Ok(Err(error)) => Err(CommandError::Failed(format!(
            "could not run {program}: {error}"
        ))),
        Ok(Ok(output)) => Ok(output),
    }
}

pub(crate) fn string_arguments(arguments: &[&str]) -> Vec<OsString> {
    arguments.iter().map(OsString::from).collect()
}

pub(crate) fn output_error(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let message = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    if message.is_empty() {
        format!("command exited with status {}", output.status)
    } else {
        message.chars().take(512).collect()
    }
}
