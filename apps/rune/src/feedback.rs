//! In-app feedback: the modal form and the `POST /v1/feedback` client.
//!
//! Mirrors the macOS app's `Feedback.swift` (MatildeKit `Feedback/Feedback.swift` and
//! `server/src/feedback/{validate,routes}.ts`): the same three kinds, 5000-character message
//! limit, optional reply email, and diagnostics (app, version, build, OS version and device
//! model). Privacy: only what the user typed plus those basic diagnostics are ever sent. No
//! note content, title, folder or workspace path leaves the app.

use std::io::Read;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use rune::{El, TextEdit, col, text, text_input};
use serde::{Deserialize, Serialize};

use crate::ink::{LetterInk, SEALING_SECONDS};
use crate::model::State;
use crate::sync::https::BUILD_NUMBER;
use crate::sync::settings::{default_settings_path, load_settings};
use crate::theme::Paper;
use crate::ui;

pub const MESSAGE_LIMIT: usize = 5000;
pub const EMAIL_LIMIT: usize = 254;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

// Copy, shared with the macOS app (FeedbackCopy).
pub const TITLE: &str = "Send feedback";
pub const MESSAGE_PLACEHOLDER: &str = "What’s on your mind?";
pub const EMAIL_LABEL: &str = "Email for a reply";
pub const EMAIL_PLACEHOLDER: &str = "Optional";
pub const EMAIL_INVALID: &str = "That email address doesn’t look right.";
pub const SEND: &str = "Send";
pub const SENDING: &str = "Sending…";
pub const SENT_NOTICE: &str = "Feedback sent — thank you.";
pub const SAVED_NOTICE: &str = "Feedback saved — it will be delivered shortly.";

/// The three kinds the server accepts (`server/src/feedback/validate.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeedbackKind {
    Bug,
    Idea,
    Other,
}

impl Default for FeedbackKind {
    fn default() -> Self {
        FeedbackKind::Other
    }
}

impl FeedbackKind {
    pub const ALL: [FeedbackKind; 3] = [FeedbackKind::Bug, FeedbackKind::Idea, FeedbackKind::Other];

    pub fn title(self) -> &'static str {
        match self {
            FeedbackKind::Bug => "Bug",
            FeedbackKind::Idea => "Idea",
            FeedbackKind::Other => "Something else",
        }
    }

}

/// App version and device, always sent with feedback. `locale` stays optional for wire
/// compatibility but is never populated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackDiagnostics {
    pub app: String,
    pub app_version: String,
    pub build: String,
    pub os_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

/// Keep only the server's allowed characters and cap the length.
fn clean(value: &str, allowed: impl Fn(char) -> bool, max: usize) -> Option<String> {
    let kept: String = value.chars().filter(|character| allowed(*character)).collect();
    let trimmed = kept.trim();
    let capped: String = trimmed.chars().take(max).collect();
    let capped = capped.trim();
    if capped.is_empty() {
        None
    } else {
        Some(capped.to_string())
    }
}

fn version_chars(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '.' | '+' | '-')
}

fn build_chars(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '.'
}

fn os_chars(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || matches!(character, ' ' | '.' | ',' | '(' | ')' | '+' | '-')
}

fn model_chars(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || matches!(character, ' ' | ',' | '.' | '(' | ')' | '_' | '-')
}

pub fn clean_version(value: &str) -> Option<String> {
    clean(value, version_chars, 32)
}

pub fn clean_build(value: &str) -> Option<String> {
    clean(value, build_chars, 32)
}

pub fn clean_os_version(value: &str) -> Option<String> {
    clean(value, os_chars, 64)
}

pub fn clean_device_model(value: &str) -> Option<String> {
    clean(value, model_chars, 64)
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn mac_os_version() -> String {
    if cfg!(windows) {
        return "Windows".to_string();
    }
    match command_output("sw_vers", &["-productVersion"]).and_then(|value| clean_os_version(&format!("macOS {value}"))) {
        Some(value) => value,
        None => "macOS".to_string(),
    }
}

fn hardware_model() -> Option<String> {
    if cfg!(windows) {
        return clean_device_model(std::env::consts::ARCH);
    }
    command_output("sysctl", &["-n", "hw.model"]).and_then(|value| clean_device_model(&value))
}

/// The diagnostics sent with every feedback message. `app` is `macos` because the sync server
/// only accepts `macos` or `ios`; the other fields are the app version, build, OS version and
/// the hardware model identifier (never the user's device name).
pub fn current_diagnostics() -> FeedbackDiagnostics {
    FeedbackDiagnostics {
        app: "macos".to_string(),
        app_version: clean_version(crate::usage::app_version()).unwrap_or_else(|| "0".to_string()),
        build: clean_build(BUILD_NUMBER).unwrap_or_else(|| "0".to_string()),
        os_version: mac_os_version(),
        device_model: hardware_model(),
        locale: None,
    }
}

/// The body of `POST /v1/feedback`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackRequest {
    pub kind: FeedbackKind,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_email: Option<String>,
    pub include_diagnostics: bool,
    pub diagnostics: FeedbackDiagnostics,
}

/// What the user has typed in the form, as plain strings so validation is unit-testable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedbackDraft {
    pub kind: FeedbackKind,
    pub message: String,
    pub reply_email: String,
}

impl FeedbackDraft {
    pub fn trimmed_message(&self) -> &str {
        self.message.trim()
    }

    /// Counted as the server counts: Unicode scalars.
    pub fn message_length(&self) -> usize {
        self.trimmed_message().chars().count()
    }

    pub fn is_too_long(&self) -> bool {
        self.message_length() > MESSAGE_LIMIT
    }

    pub fn trimmed_email(&self) -> &str {
        self.reply_email.trim()
    }

    /// Empty is fine: the email is optional.
    pub fn reply_email_is_valid(&self) -> bool {
        let email = self.trimmed_email();
        email.is_empty() || (email.chars().count() <= EMAIL_LIMIT && is_plausible_email(email))
    }

    pub fn can_send(&self) -> bool {
        self.message_length() > 0 && !self.is_too_long() && self.reply_email_is_valid()
    }

    pub fn request(&self, diagnostics: FeedbackDiagnostics) -> Option<FeedbackRequest> {
        if !self.can_send() {
            return None;
        }
        let email = self.trimmed_email();
        Some(FeedbackRequest {
            kind: self.kind,
            message: self.trimmed_message().to_string(),
            reply_email: (!email.is_empty()).then(|| email.to_string()),
            include_diagnostics: true,
            diagnostics,
        })
    }
}

/// One `@`, something before it, a dot-separated domain, no spaces (`EmailInput.isPlausible`).
pub fn is_plausible_email(input: &str) -> bool {
    let email = input.trim().to_lowercase();
    if email.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = email.split('@').collect::<Vec<_>>();
    if parts.len() != 2 || parts[0].is_empty() {
        return false;
    }
    let domain = parts.pop().unwrap_or("");
    let labels = domain.split('.').collect::<Vec<_>>();
    labels.len() >= 2 && labels.iter().all(|label| !label.is_empty())
}

pub fn too_long_copy(length: usize) -> String {
    format!(
        "{} characters over the limit of {}.",
        length.saturating_sub(MESSAGE_LIMIT),
        MESSAGE_LIMIT
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackOutcome {
    /// Delivered.
    Sent,
    /// The server kept it and delivers it later (Linear was unavailable).
    Saved,
}

/// Short, user-facing failure reasons matching `FeedbackCopy.failure` on the Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackError {
    InvalidEmail,
    RateLimited,
    UpgradeRequired,
    Server,
    Network,
}

impl FeedbackError {
    pub fn message(self) -> &'static str {
        match self {
            FeedbackError::InvalidEmail => EMAIL_INVALID,
            FeedbackError::RateLimited => {
                "You’ve sent a lot of feedback in a short while. Try again later."
            }
            FeedbackError::UpgradeRequired => "Please update Matilde to send feedback.",
            FeedbackError::Server => "Something went wrong on the server. Try again.",
            FeedbackError::Network => "Matilde couldn’t reach the server. Check your connection.",
        }
    }
}

fn error_code(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(|code| code.as_str())
        .map(str::to_string)
}

/// Map the server's response to an outcome. `502 feedback_delivery_failed` and
/// `503 feedback_not_configured` mean the message is stored and will be delivered later, which
/// the apps treat as success (`FeedbackClient.send`).
pub fn classify_response(status: u16, body: &str) -> Result<FeedbackOutcome, FeedbackError> {
    if (200..300).contains(&status) {
        return Ok(FeedbackOutcome::Sent);
    }
    match error_code(body).as_deref() {
        Some("feedback_delivery_failed") | Some("feedback_not_configured") => Ok(FeedbackOutcome::Saved),
        Some("invalid_email") => Err(FeedbackError::InvalidEmail),
        Some("rate_limited") => Err(FeedbackError::RateLimited),
        Some("upgrade_required") => Err(FeedbackError::UpgradeRequired),
        _ => Err(FeedbackError::Server),
    }
}

/// `POST /v1/feedback` on the sync server. Auth is optional: a valid access token only lets the
/// issue say the writer was signed in; the server never looks up who.
pub fn send_request(
    base_url: &str,
    access_token: Option<&str>,
    request: &FeedbackRequest,
) -> Result<FeedbackOutcome, FeedbackError> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .redirects(0)
        .build();
    let url = format!("{}/feedback", base_url.trim_end_matches('/'));
    let body = serde_json::to_string(request).map_err(|_| FeedbackError::Server)?;
    let mut call = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("X-Matilde-Build", BUILD_NUMBER);
    if let Some(token) = access_token {
        call = call.set("Authorization", &format!("Bearer {token}"));
    }
    let response = match call.send_string(&body) {
        Ok(response) => response,
        Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(_)) => return Err(FeedbackError::Network),
    };
    let status = response.status();
    let mut bytes = Vec::new();
    let mut reader = response.into_reader().take(MAX_RESPONSE_BYTES as u64);
    reader.read_to_end(&mut bytes).map_err(|_| FeedbackError::Network)?;
    let text = String::from_utf8_lossy(&bytes);
    classify_response(status, &text)
}

/// Send using the sync server and optional signed-in token stored in `sync.json`.
pub fn send_with_settings_path(
    path: &PathBuf,
    request: &FeedbackRequest,
) -> Result<FeedbackOutcome, FeedbackError> {
    let settings = load_settings(path);
    let token = settings
        .signed_in()
        .then(|| settings.access_token.clone())
        .flatten();
    send_request(&settings.base_url(), token.as_deref(), request)
}

/// Outcome delivered from the background worker.
pub enum FeedbackResult {
    Sent,
    Saved,
    Failed(FeedbackError),
}

pub struct FeedbackState {
    pub open: bool,
    pub kind: FeedbackKind,
    pub message: TextEdit,
    pub reply_email: TextEdit,
    pub busy: bool,
    pub error: Option<String>,
    rx: Option<Receiver<Result<FeedbackOutcome, FeedbackError>>>,
    /// The picture above the form, and when its letter is sealed.
    letter: LetterInk,
    sealed_at: Option<Instant>,
    arrived: Option<FeedbackResult>,
}

impl Default for FeedbackState {
    fn default() -> Self {
        Self {
            open: false,
            kind: FeedbackKind::default(),
            message: TextEdit::new("").with_return_inserts_newline(true),
            reply_email: TextEdit::new(""),
            busy: false,
            error: None,
            rx: None,
            letter: LetterInk::default(),
            sealed_at: None,
            arrived: None,
        }
    }
}

impl FeedbackState {
    pub fn present(&mut self) {
        self.open = true;
        self.error = None;
    }

    pub fn dismiss(&mut self) {
        self.open = false;
        self.error = None;
        self.rx = None;
        // An answer that is already here still counts, so the message is not sent twice.
        self.busy = self.arrived.is_some();
    }

    pub fn draft(&self) -> FeedbackDraft {
        FeedbackDraft {
            kind: self.kind,
            message: self.message.text.clone(),
            reply_email: self.reply_email.text.clone(),
        }
    }

    pub fn set_kind(&mut self, kind: FeedbackKind) {
        self.kind = kind;
    }

    pub fn can_send(&self) -> bool {
        self.draft().can_send() && !self.busy
    }

    /// Start the background submission. Returns false when the draft is not valid or a send
    /// is already in flight.
    pub fn submit(&mut self) -> bool {
        if self.busy {
            return false;
        }
        let draft = self.draft();
        if !draft.can_send() {
            return false;
        }
        self.busy = true;
        self.error = None;
        self.sealed_at = Some(Instant::now() + Duration::from_secs_f64(SEALING_SECONDS));
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let path = default_settings_path();
        thread::spawn(move || {
            let diagnostics = current_diagnostics();
            let result = match draft.request(diagnostics) {
                Some(request) => send_with_settings_path(&path, &request),
                None => Err(FeedbackError::Server),
            };
            let _ = tx.send(result);
        });
        true
    }

    /// Drain the worker result. Called from the per-frame poll. Success waits for the letter to
    /// be sealed; a problem is shown at once.
    pub fn poll(&mut self) -> Option<FeedbackResult> {
        if let Some(rx) = self.rx.as_ref() {
            let result = match rx.try_recv() {
                Ok(Ok(FeedbackOutcome::Sent)) => FeedbackResult::Sent,
                Ok(Ok(FeedbackOutcome::Saved)) => FeedbackResult::Saved,
                Ok(Err(error)) => FeedbackResult::Failed(error),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => FeedbackResult::Failed(FeedbackError::Network),
            };
            self.rx = None;
            self.arrived = Some(result);
        }
        let failed = matches!(self.arrived, Some(FeedbackResult::Failed(_)));
        let sealed = !self.open || self.sealed_at.is_none_or(|at| Instant::now() >= at);
        if !failed && !sealed {
            return None;
        }
        let result = self.arrived.take()?;
        self.busy = false;
        Some(result)
    }

    /// Clear the form after a successful send and close the modal.
    pub fn finish_sent(&mut self) {
        self.open = false;
        self.kind = FeedbackKind::default();
        self.message = TextEdit::new("").with_return_inserts_newline(true);
        self.reply_email = TextEdit::new("");
        self.busy = false;
        self.error = None;
        self.rx = None;
    }

    pub fn fail(&mut self, error: FeedbackError) {
        self.error = Some(error.message().to_string());
    }
}

/// The feedback modal: frosted paper card with the kind segmented control, message text area,
/// optional reply email and Cancel / Send actions. Closes on Escape or a click outside.
pub fn feedback_modal(s: &State, p: Paper, dark: bool) -> El {
    let feedback = &s.feedback;
    let draft = feedback.draft();

    let titles: Vec<&str> = FeedbackKind::ALL.iter().map(|kind| kind.title()).collect();
    let selected = FeedbackKind::ALL
        .iter()
        .position(|kind| *kind == feedback.kind)
        .unwrap_or(2);
    let segmented = ui::segmented_control(&titles, selected, p, |s: &mut State, index| {
        if let Some(kind) = FeedbackKind::ALL.get(index) {
            s.feedback.set_kind(*kind);
        }
    });

    let message_focused = feedback.message.focused;
    let message_field = text_input(&feedback.message, ui::body_font())
        .key("feedback-message")
        .label("Feedback message")
        .placeholder(MESSAGE_PLACEHOLDER, p.muted.alpha(0.75))
        .return_inserts_newline(true)
        .autofocus()
        .w_full()
        .min_w(0.0)
        .min_h(84.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(|s: &mut State| &mut s.feedback.message);

    let email_focused = feedback.reply_email.focused;
    let email_field = text_input(&feedback.reply_email, ui::body_font())
        .key("feedback-email")
        .label(EMAIL_LABEL)
        .placeholder(EMAIL_PLACEHOLDER, p.muted.alpha(0.7))
        .single_line()
        .w_full()
        .min_w(0.0)
        .color(p.ink)
        .caret(p.accent, p.accent.alpha(0.20))
        .on_focus_change(|s: &mut State, focused, _tx| {
            if focused {
                s.sidebar_focused = false;
            }
        })
        .on_edit(|s: &mut State| &mut s.feedback.reply_email);

    let mut body = col()
        .w_full()
        .gap(6.0)
        .child(ui::field("Message", None, message_field, message_focused, p));
    if draft.is_too_long() {
        body = body.child(
            text(too_long_copy(draft.message_length()))
                .font(ui::subtle_hint_font())
                .color(p.accent)
                .w_full()
                .wrap(),
        );
    }

    let mut email_section = col()
        .w_full()
        .gap(6.0)
        .child(ui::field(EMAIL_LABEL, None, email_field, email_focused, p));
    if !draft.reply_email_is_valid() {
        email_section = email_section.child(
            text(EMAIL_INVALID)
                .font(ui::subtle_hint_font())
                .color(p.accent)
                .w_full()
                .wrap(),
        );
    }

    let can_send = feedback.can_send();
    let send_label = if feedback.busy { SENDING } else { SEND };
    ui::Dialog::new("feedback", TITLE)
        .picture(feedback.letter.view(
            feedback.message.text.trim().chars().count(),
            feedback.busy,
            p,
            dark,
        ))
        .section(segmented)
        .section(body)
        .section(email_section)
        .error(feedback.error.as_deref())
        .footer(
            None,
            vec![
                ui::ghost_button("Cancel", p, |s: &mut State, _tx| s.feedback.dismiss()),
                ui::primary_button(send_label, can_send, p, |s: &mut State, _tx| {
                    s.feedback.submit();
                }),
            ],
        )
        .build(p, dark, |s: &mut State| s.feedback.dismiss())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write as _};
    use std::net::TcpListener;

    fn diagnostics() -> FeedbackDiagnostics {
        FeedbackDiagnostics {
            app: "macos".into(),
            app_version: "0.3.6".into(),
            build: "42".into(),
            os_version: "macOS 26.0".into(),
            device_model: Some("Mac15,6".into()),
            locale: None,
        }
    }

    fn scripted_server(
        responses: Vec<(u16, String)>,
    ) -> (String, std::sync::mpsc::Receiver<(String, String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for (status, body) in responses {
                let Ok((stream, _)) = listener.accept() else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                let _ = reader.read_line(&mut request_line);
                let mut headers = String::new();
                let mut content_length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let lower = line.to_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        content_length = value.trim().parse().unwrap_or(0);
                    }
                    if line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line);
                }
                let mut body_bytes = vec![0u8; content_length];
                let _ = reader.read_exact(&mut body_bytes);
                let _ = tx.send((
                    request_line,
                    headers,
                    String::from_utf8_lossy(&body_bytes).to_string(),
                ));
                let mut stream = stream;
                let reason = if status < 300 { "OK" } else { "Error" };
                let payload = body.as_bytes();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(payload);
                let _ = stream.flush();
            }
        });
        (format!("http://{address}"), rx)
    }

    fn sample_draft() -> FeedbackDraft {
        FeedbackDraft {
            kind: FeedbackKind::Bug,
            message: "  Slash menu misses a row  ".into(),
            reply_email: " writer@example.com ".into(),
        }
    }

    #[test]
    fn draft_validation_matches_the_server_limits() {
        let empty = FeedbackDraft {
            kind: FeedbackKind::Other,
            message: "   \n ".into(),
            reply_email: String::new(),
        };
        assert!(!empty.can_send());
        assert_eq!(empty.message_length(), 0);

        let mut at_limit = FeedbackDraft {
            kind: FeedbackKind::Idea,
            message: "a".repeat(MESSAGE_LIMIT),
            reply_email: String::new(),
        };
        assert_eq!(at_limit.message_length(), MESSAGE_LIMIT);
        assert!(!at_limit.is_too_long());
        assert!(at_limit.can_send());
        at_limit.message.push('b');
        assert!(at_limit.is_too_long());
        assert!(!at_limit.can_send());
        assert_eq!(too_long_copy(at_limit.message_length()), "1 characters over the limit of 5000.");

        let draft = sample_draft();
        assert_eq!(draft.trimmed_message(), "Slash menu misses a row");
        assert_eq!(draft.trimmed_email(), "writer@example.com");
        assert!(draft.reply_email_is_valid());
        assert!(draft.can_send());

        let no_email = FeedbackDraft {
            kind: FeedbackKind::Other,
            message: "Hello".into(),
            reply_email: "  ".into(),
        };
        assert!(no_email.reply_email_is_valid());
        assert!(no_email.can_send());

        let bad_email = FeedbackDraft {
            kind: FeedbackKind::Other,
            message: "Hello".into(),
            reply_email: "not-an-email".into(),
        };
        assert!(!bad_email.reply_email_is_valid());
        assert!(!bad_email.can_send());

        let long_email = FeedbackDraft {
            kind: FeedbackKind::Other,
            message: "Hello".into(),
            reply_email: format!("{}@example.com", "a".repeat(EMAIL_LIMIT)),
        };
        assert!(!long_email.reply_email_is_valid());
    }

    #[test]
    fn request_serializes_only_the_documented_payload() {
        let request = sample_draft().request(diagnostics()).expect("request");
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "kind": "bug",
                "message": "Slash menu misses a row",
                "replyEmail": "writer@example.com",
                "includeDiagnostics": true,
                "diagnostics": {
                    "app": "macos",
                    "appVersion": "0.3.6",
                    "build": "42",
                    "osVersion": "macOS 26.0",
                    "deviceModel": "Mac15,6"
                }
            })
        );
        let keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
        assert!(!keys.contains(&"title"));
        assert!(!keys.contains(&"note"));
        assert!(!keys.contains(&"workspace"));

        let no_email = FeedbackDraft {
            kind: FeedbackKind::Idea,
            message: "A thought".into(),
            reply_email: String::new(),
        };
        let value = serde_json::to_value(no_email.request(diagnostics()).unwrap()).unwrap();
        assert!(value.get("replyEmail").is_none());
        assert_eq!(value["kind"], "idea");
        assert!(serde_json::to_value(FeedbackKind::Other).unwrap() == "other");
    }

    #[test]
    fn response_classification_matches_the_server_codes() {
        assert_eq!(classify_response(201, r#"{"ok":true,"id":"f1","status":"sent"}"#), Ok(FeedbackOutcome::Sent));
        assert_eq!(classify_response(200, "{}"), Ok(FeedbackOutcome::Sent));
        let queued = r#"{"error":{"code":"feedback_delivery_failed","message":"queued"},"queued":true}"#;
        assert_eq!(classify_response(502, queued), Ok(FeedbackOutcome::Saved));
        let not_configured = r#"{"error":{"code":"feedback_not_configured","message":"queued"},"queued":true}"#;
        assert_eq!(classify_response(503, not_configured), Ok(FeedbackOutcome::Saved));
        assert_eq!(
            classify_response(429, r#"{"error":{"code":"rate_limited","message":"slow down"}}"#),
            Err(FeedbackError::RateLimited)
        );
        assert_eq!(
            classify_response(400, r#"{"error":{"code":"invalid_email","message":"bad"}}"#),
            Err(FeedbackError::InvalidEmail)
        );
        assert_eq!(
            classify_response(403, r#"{"error":{"code":"upgrade_required","message":"newer"}}"#),
            Err(FeedbackError::UpgradeRequired)
        );
        assert_eq!(classify_response(500, "oops"), Err(FeedbackError::Server));
        assert_eq!(classify_response(400, r#"{"error":{"code":"invalid_request"}}"#), Err(FeedbackError::Server));
    }

    #[test]
    fn diagnostics_cleaning_keeps_server_safe_characters() {
        assert_eq!(clean_version("0.3.6+build"), Some("0.3.6+build".into()));
        assert_eq!(clean_version(" 1.0 beta!"), Some("1.0beta".into()));
        assert_eq!(clean_build("42"), Some("42".into()));
        assert_eq!(clean_os_version("macOS 26.0 (25A)"), Some("macOS 26.0 (25A)".into()));
        assert_eq!(clean_device_model("Mac15,6"), Some("Mac15,6".into()));
        assert_eq!(clean_device_model("   "), None);
        assert_eq!(clean_version("1.0").unwrap().chars().count(), 3);
        assert_eq!(clean_version(&"9".repeat(50)).unwrap().chars().count(), 32);

        let current = current_diagnostics();
        assert_eq!(current.app, "macos");
        assert_eq!(current.app_version, crate::usage::app_version());
        assert_eq!(current.build, BUILD_NUMBER);
        assert!(current.os_version.starts_with(if cfg!(windows) { "Windows" } else { "macOS" }));
        assert!(current.locale.is_none());
    }

    #[test]
    fn http_post_sends_feedback_and_reads_queued_responses() {
        let request = sample_draft().request(diagnostics()).unwrap();
        let (base, requests) = scripted_server(vec![
            (201, r#"{"ok":true,"id":"f1","status":"sent"}"#.to_string()),
            (
                503,
                r#"{"error":{"code":"feedback_not_configured"},"queued":true,"id":"f2"}"#.to_string(),
            ),
            (429, r#"{"error":{"code":"rate_limited"}}"#.to_string()),
        ]);

        assert_eq!(send_request(&base, None, &request), Ok(FeedbackOutcome::Sent));
        let (line, headers, body) = requests.recv().unwrap();
        assert!(line.starts_with("POST /feedback"));
        assert!(headers.to_lowercase().contains("content-type: application/json"));
        assert!(!headers.contains("Authorization:"));
        let received: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(received["kind"], "bug");
        assert_eq!(received["message"], "Slash menu misses a row");
        assert_eq!(received["diagnostics"]["app"], "macos");
        assert!(received.get("note").is_none());

        assert_eq!(send_request(&base, Some("token123"), &request), Ok(FeedbackOutcome::Saved));
        let (_, headers, _) = requests.recv().unwrap();
        assert!(headers.contains("Authorization: Bearer token123"));

        assert_eq!(send_request(&base, None, &request), Err(FeedbackError::RateLimited));
        let _ = requests.recv().unwrap();
    }

    #[test]
    fn unreachable_server_reports_network_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let request = sample_draft().request(diagnostics()).unwrap();
        assert_eq!(
            send_request(&format!("http://{address}/v1"), None, &request),
            Err(FeedbackError::Network)
        );
    }
}
