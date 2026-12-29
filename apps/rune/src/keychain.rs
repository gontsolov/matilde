//! Secrets in the login Keychain, through the system's `security` tool.
//!
//! The tool reads its commands from a pipe, so a secret never appears on a command line where
//! other processes could see it. Items belong to the tool rather than to one build of the app,
//! which keeps updates from asking for the Keychain password again.

use std::io::Write;
use std::process::{Command, Stdio};

/// `security -i` cuts longer lines off, so refuse them instead of storing half a secret.
const MAX_VALUE: usize = 3600;
const NOT_FOUND: i32 = 44;

#[derive(Debug, PartialEq, Eq)]
pub struct KeychainError;

impl std::fmt::Display for KeychainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The Keychain is not available.")
    }
}

/// Only characters that need no quoting in the tool's command language.
fn plain(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+/=:~".contains(&b))
}

fn add_command(service: &str, account: &str, value: &str) -> Result<String, KeychainError> {
    if !plain(service) || !plain(account) || !plain(value) || value.len() > MAX_VALUE {
        return Err(KeychainError);
    }
    Ok(format!("add-generic-password -U -s {service} -a {account} -w {value}\n"))
}

pub fn read(service: &str, account: &str) -> Result<Option<String>, KeychainError> {
    let output = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", service, "-a", account, "-w"])
        .stderr(Stdio::null())
        .output()
        .map_err(|_| KeychainError)?;
    if output.status.success() {
        let value = String::from_utf8(output.stdout).map_err(|_| KeychainError)?;
        let value = value.trim().to_string();
        return Ok((!value.is_empty()).then_some(value));
    }
    if output.status.code() == Some(NOT_FOUND) { Ok(None) } else { Err(KeychainError) }
}

/// Save `value`, and read it back: the tool does not always report a failed command.
pub fn write(service: &str, account: &str, value: &str) -> Result<(), KeychainError> {
    let command = add_command(service, account, value)?;
    let mut child = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| KeychainError)?;
    let sent = child.stdin.take().is_some_and(|mut pipe| pipe.write_all(command.as_bytes()).is_ok());
    let done = child.wait().is_ok_and(|status| status.success());
    if sent && done && read(service, account)?.as_deref() == Some(value) {
        Ok(())
    } else {
        Err(KeychainError)
    }
}

pub fn delete(service: &str, account: &str) -> Result<(), KeychainError> {
    let status = Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-s", service, "-a", account])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| KeychainError)?;
    if status.success() || status.code() == Some(NOT_FOUND) { Ok(()) } else { Err(KeychainError) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_refuse_anything_that_could_be_cut_or_reinterpreted() {
        assert!(add_command("app.matilde", "session", "abc+/=").is_ok());
        for value in ["", "two words", "a\nb", "a\"b", "a'b", "a\\b"] {
            assert_eq!(add_command("app.matilde", "session", value), Err(KeychainError));
        }
        assert!(add_command("app.matilde", "session", &"a".repeat(MAX_VALUE)).is_ok());
        assert!(add_command("app.matilde", "session", &"a".repeat(MAX_VALUE + 1)).is_err());
    }

    /// Touches the real login Keychain: `cargo test keychain -- --ignored`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn round_trip_in_the_login_keychain() {
        let (service, account) = ("app.matilde.test", "round-trip");
        write(service, account, "first").unwrap();
        write(service, account, &"b".repeat(MAX_VALUE)).unwrap();
        assert_eq!(read(service, account).unwrap().unwrap().len(), MAX_VALUE);
        delete(service, account).unwrap();
        assert_eq!(read(service, account), Ok(None));
        delete(service, account).unwrap();
    }
}
