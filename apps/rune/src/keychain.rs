//! Secrets in the system's own vault: the login Keychain on the Mac, through the `security`
//! tool, and Credential Manager on Windows.
//!
//! The Mac's tool reads its commands from a pipe, so a secret never appears on a command line
//! where other processes could see it. Items belong to the tool rather than to one build of the
//! app, which keeps updates from asking for the Keychain password again.

#[cfg(not(windows))]
use std::io::Write;
#[cfg(not(windows))]
use std::process::{Command, Stdio};

/// Whether this system has a vault the app uses. Linux builds keep a private file instead.
pub const AVAILABLE: bool = cfg!(any(target_os = "macos", windows));

/// `security -i` cuts longer lines off, so refuse them instead of storing half a secret.
#[cfg(any(test, not(windows)))]
const MAX_VALUE: usize = 3600;
#[cfg(not(windows))]
const NOT_FOUND: i32 = 44;

#[derive(Debug, PartialEq, Eq)]
pub struct KeychainError;

impl std::fmt::Display for KeychainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The {} is not available.", crate::platform::VAULT)
    }
}

#[cfg(any(test, not(windows)))]
/// Only characters that need no quoting in the tool's command language.
fn plain(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+/=:~".contains(&b))
}

#[cfg(any(test, not(windows)))]
fn add_command(service: &str, account: &str, value: &str) -> Result<String, KeychainError> {
    if !plain(service) || !plain(account) || !plain(value) || value.len() > MAX_VALUE {
        return Err(KeychainError);
    }
    Ok(format!("add-generic-password -U -s {service} -a {account} -w {value}\n"))
}

#[cfg(not(windows))]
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
#[cfg(not(windows))]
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

#[cfg(not(windows))]
pub fn delete(service: &str, account: &str) -> Result<(), KeychainError> {
    let status = Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-s", service, "-a", account])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| KeychainError)?;
    if status.success() || status.code() == Some(NOT_FOUND) { Ok(()) } else { Err(KeychainError) }
}

#[cfg(windows)]
pub fn read(service: &str, account: &str) -> Result<Option<String>, KeychainError> {
    parts::read(&rune::credentials::Credentials::system(), service, account)
}

#[cfg(windows)]
pub fn write(service: &str, account: &str, value: &str) -> Result<(), KeychainError> {
    parts::write(&rune::credentials::Credentials::system(), service, account, value)
}

#[cfg(windows)]
pub fn delete(service: &str, account: &str) -> Result<(), KeychainError> {
    parts::delete(&rune::credentials::Credentials::system(), service, account)
}

/// Credential Manager holds at most 2,560 bytes in one item, so a longer secret is split. The
/// first item names the set the others belong to and is written last: an interrupted save
/// leaves the previous secret whole.
#[cfg(any(windows, test))]
mod parts {
    use super::KeychainError;
    use rune::credentials::Credentials;

    const PART: usize = 2400;

    fn part_account(account: &str, set: &str, index: usize) -> String {
        format!("{account}.{set}.{index}")
    }

    fn item(store: &Credentials, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
        let Some(found) = store.read_account(service, account).map_err(|_| KeychainError)? else {
            return Ok(None);
        };
        String::from_utf8(found.secret().to_vec()).map(Some).map_err(|_| KeychainError)
    }

    /// "count:set:first part"
    fn header(value: &str) -> Option<(usize, &str, &str)> {
        let (count, rest) = value.split_once(':')?;
        let (set, first) = rest.split_once(':')?;
        Some((count.parse().ok()?, set, first))
    }

    pub fn read(store: &Credentials, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
        let Some(value) = item(store, service, account)? else { return Ok(None) };
        let (count, set, first) = header(&value).ok_or(KeychainError)?;
        let mut whole = first.to_string();
        for index in 1..count {
            whole += &item(store, service, &part_account(account, set, index))?.ok_or(KeychainError)?;
        }
        Ok((!whole.is_empty()).then_some(whole))
    }

    fn remove_parts(store: &Credentials, service: &str, account: &str, old: Option<&str>) {
        if let Some((count, set, _)) = old.and_then(header) {
            for index in 1..count {
                let _ = store.delete_account(service, &part_account(account, set, index));
            }
        }
    }

    pub fn write(store: &Credentials, service: &str, account: &str, value: &str) -> Result<(), KeychainError> {
        if value.is_empty() || !value.is_ascii() {
            return Err(KeychainError);
        }
        let old = item(store, service, account)?;
        let set = uuid::Uuid::new_v4().simple().to_string();
        let pieces: Vec<&str> = (0..value.len())
            .step_by(PART)
            .map(|start| &value[start..(start + PART).min(value.len())])
            .collect();
        for (index, piece) in pieces.iter().enumerate().skip(1) {
            store
                .write_account(service, &part_account(account, &set, index), piece.as_bytes())
                .map_err(|_| KeychainError)?;
        }
        let first = format!("{}:{set}:{}", pieces.len(), pieces[0]);
        store.write_account(service, account, first.as_bytes()).map_err(|_| KeychainError)?;
        remove_parts(store, service, account, old.as_deref());
        Ok(())
    }

    pub fn delete(store: &Credentials, service: &str, account: &str) -> Result<(), KeychainError> {
        let old = item(store, service, account).ok().flatten();
        store.delete_account(service, account).map_err(|_| KeychainError)?;
        remove_parts(store, service, account, old.as_deref());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_secrets_are_split_and_put_back_together() {
        let store = rune::credentials::Credentials::memory();
        let (service, account) = ("app.matilde.test", "keys-1");
        assert_eq!(parts::read(&store, service, account), Ok(None));
        for length in [1, 2400, 2401, 9000, 12] {
            let value: String = (0..length).map(|index| char::from(b'a' + (index % 26) as u8)).collect();
            parts::write(&store, service, account, &value).unwrap();
            assert_eq!(parts::read(&store, service, account), Ok(Some(value)));
        }
        assert_eq!(parts::write(&store, service, account, ""), Err(KeychainError));
        parts::write(&store, service, "other", "still here").unwrap();
        parts::delete(&store, service, account).unwrap();
        assert_eq!(parts::read(&store, service, account), Ok(None));
        assert_eq!(parts::read(&store, service, "other"), Ok(Some("still here".into())));
        parts::delete(&store, service, account).unwrap();
    }

    #[test]
    fn commands_refuse_anything_that_could_be_cut_or_reinterpreted() {
        assert!(add_command("app.matilde", "session", "abc+/=").is_ok());
        for value in ["", "two words", "a\nb", "a\"b", "a'b", "a\\b"] {
            assert_eq!(add_command("app.matilde", "session", value), Err(KeychainError));
        }
        assert!(add_command("app.matilde", "session", &"a".repeat(MAX_VALUE)).is_ok());
        assert!(add_command("app.matilde", "session", &"a".repeat(MAX_VALUE + 1)).is_err());
    }

    /// Touches the real vault: `cargo test keychain -- --ignored`.
    #[cfg(any(target_os = "macos", windows))]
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
