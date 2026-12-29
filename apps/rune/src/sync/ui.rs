//! The sync onboarding and status modal: email entry → 6-box one-time code → Matilde key
//! setup or entry → sync status. Network work happens on a worker thread; the modal is a pure
//! view of `SyncManager`.
//!
//! Privacy: nothing here logs note content, paths, emails, codes or keys. Status text only
//! ever shows counts and codes.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use rune::{Color, Cursor, El, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text, text_input};

use crate::icons;
use crate::ink::{SyncInk, exchange_target, ink_targets};
use crate::model::State;
use crate::ui;
use crate::sync::crypto::{
    RecoveryKeyFormat, SyncCryptoError, SyncRecoveryKey, completions, enrollment_create,
    enrollment_recover, enrollment_ring, is_word_prefix,
};
use crate::sync::engine::{SyncEngine, SyncReport};
use crate::sync::https::HttpSyncTransport;
use crate::sync::settings::{default_settings_path, is_signed_in};
use crate::sync::store::WorkspaceSyncStore;
use crate::sync::wire::{SyncError, SyncServerError, SyncTransport};
use crate::theme::{Paper, serif, ui_font};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStage {
    Closed,
    Email,
    Code,
    KeyShow,
    KeyEnter,
    Status,
}

/// Results from the sync worker thread.
enum SyncEvent {
    CodeSent(Result<(), String>),
    Verified(Result<VerifyOutcome, String>),
    PhraseAccepted(Result<(), String>),
    Synced(Result<SyncReport, String>),
}

pub(crate) enum VerifyOutcome {
    KeyReady,
    NeedsPhrase(Option<RecoveryKeyFormat>),
    CreatedKey(Vec<String>),
}

/// Windows share one account session, and two requests must never refresh it at once.
static ACCOUNT: Mutex<()> = Mutex::new(());
static UNSEEN_RESULT: AtomicBool = AtomicBool::new(false);

pub(crate) fn account_turn() -> MutexGuard<'static, ()> {
    ACCOUNT.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct SyncManager {
    pub stage: SyncStage,
    pub email: TextEdit,
    pub code: String,
    pub phrase: TextEdit,
    /// The 12 words shown once after making a new key.
    pub key_words: Vec<String>,
    pub key_format_hint: Option<RecoveryKeyFormat>,
    pub saved_confirmed: bool,
    pub copied: bool,
    pub error: Option<String>,
    pub busy: bool,
    pub signed_in: bool,
    pub last_synced_at: Option<f64>,
    pub last_report: Option<SyncReport>,
    pub suggestions: Vec<String>,
    pub settings_path: PathBuf,
    pub ink: SyncInk,
    rx: Option<Receiver<SyncEvent>>,
    pub next_auto_sync: f64,
    pub edit_due: Option<f64>,
    /// Whether the workspace reload is needed after the next poll.
    reload_pending: bool,
}

impl Default for SyncManager {
    fn default() -> Self {
        let settings_path = default_settings_path();
        let signed_in = is_signed_in(&settings_path);
        Self {
            stage: SyncStage::Closed,
            email: TextEdit::new(""),
            code: String::new(),
            phrase: TextEdit::new(""),
            key_words: Vec::new(),
            key_format_hint: None,
            saved_confirmed: false,
            copied: false,
            error: None,
            busy: false,
            signed_in,
            last_synced_at: None,
            last_report: None,
            suggestions: Vec::new(),
            settings_path,
            ink: SyncInk::default(),
            rx: None,
            next_auto_sync: 0.0,
            edit_due: None,
            reload_pending: false,
        }
    }
}

pub const PRIVACY_COPY: &str = "Encrypted on your devices. No one else can read your notes.";
pub const KEY_CAPTION: &str = "Write these 12 words down somewhere safe. They are the only way to unlock your notes on a new device.";
pub const KEY_CONFIRM_LABEL: &str = "I have saved my Matilde key";

impl SyncManager {
    /// Another window signed in or out.
    pub fn refresh_account(&mut self) {
        if !self.busy {
            self.signed_in = is_signed_in(&self.settings_path);
        }
    }

    pub fn open(&mut self) {
        self.error = None;
        self.busy = false;
        self.rx = None;
        if self.signed_in {
            self.stage = SyncStage::Status;
        } else {
            self.stage = SyncStage::Email;
            self.code.clear();
        }
    }

    /// Escape closes the modal, except while the Matilde key is on screen: it must be saved.
    pub fn dismiss(&mut self) {
        if self.stage == SyncStage::KeyShow {
            return;
        }
        if self.stage == SyncStage::KeyEnter {
            self.stage = SyncStage::Status;
        }
        self.stage = SyncStage::Closed;
        self.error = None;
    }

    pub fn copy_key(&mut self, tx: &mut Tx) {
        if self.key_words.is_empty() {
            return;
        }
        tx.copy(self.key_words.join(" "));
        self.copied = true;
    }

    pub fn handle_key(&mut self, ev: &KeyEvent) -> bool {
        if self.stage == SyncStage::Closed {
            return false;
        }
        match ev.key {
            Key::Escape => {
                self.dismiss();
                true
            }
            Key::Backspace => {
                if self.stage == SyncStage::Code {
                    self.code.pop();
                    self.error = None;
                    return true;
                }
                false
            }
            Key::Enter => match self.stage {
                SyncStage::Email => {
                    self.submit_email();
                    true
                }
                SyncStage::Code => {
                    if self.code.len() == 6 {
                        self.submit_code();
                    }
                    true
                }
                SyncStage::KeyShow => false,
                SyncStage::KeyEnter => {
                    self.submit_phrase();
                    true
                }
                SyncStage::Status => false,
                SyncStage::Closed => false,
            },
            Key::Text(_) if self.stage == SyncStage::Code => {
                if let Key::Text(ref typed) = ev.key {
                    for character in typed.chars().filter(|c| c.is_ascii_digit()) {
                        if self.code.len() < 6 {
                            self.code.push(character);
                        }
                    }
                    self.error = None;
                    if self.code.len() == 6 {
                        self.submit_code();
                    }
                }
                true
            }
            _ => false,
        }
    }

    pub fn submit_email(&mut self) {
        if self.busy {
            return;
        }
        let email = self.email.text.trim().to_string();
        if !valid_email(&email) {
            self.error = Some("Enter a valid email address.".into());
            return;
        }
        self.error = None;
        self.busy = true;
        let path = self.settings_path.clone();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let email_for_worker = email;
        std::thread::spawn(move || {
            let transport = HttpSyncTransport::new(path);
            let result = transport.email_start(&email_for_worker).map_err(|error| describe_error(&error));
            let _ = tx.send(SyncEvent::CodeSent(result));
        });
    }

    pub fn submit_code(&mut self) {
        if self.busy || self.code.len() != 6 {
            return;
        }
        self.error = None;
        self.busy = true;
        let path = self.settings_path.clone();
        let email = self.email.text.trim().to_string();
        let code = self.code.clone();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let _turn = account_turn();
            let result = run_verify(path, email, code);
            let _ = tx.send(SyncEvent::Verified(result));
        });
    }

    pub fn submit_phrase(&mut self) {
        if self.busy {
            return;
        }
        let raw = self.phrase.text.trim().to_string();
        let recovery = match SyncRecoveryKey::parse(&raw) {
            Ok(recovery) => recovery,
            Err(error) => {
                self.error = Some(phrase_error(&error).to_string());
                return;
            }
        };
        self.error = None;
        self.busy = true;
        let path = self.settings_path.clone();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let _turn = account_turn();
            let result = run_recover(path, recovery).map_err(|error| describe_error(&error));
            let _ = tx.send(SyncEvent::PhraseAccepted(result));
        });
    }

    /// The 12 words were confirmed saved: move on and sync.
    pub fn confirm_key_saved(&mut self, paths: Option<(PathBuf, PathBuf)>) {
        if !self.saved_confirmed {
            return;
        }
        self.stage = SyncStage::Status;
        self.error = None;
        self.start_sync(paths);
    }

    pub fn start_sync(&mut self, paths: Option<(PathBuf, PathBuf)>) {
        if self.busy {
            return;
        }
        let Some((root, store_base)) = paths else {
            return;
        };
        self.busy = true;
        self.error = None;
        let path = self.settings_path.clone();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let result = {
                let _turn = account_turn();
                run_sync(path, root, store_base).map_err(|error| describe_error(&error))
            };
            if tx.send(SyncEvent::Synced(result)).is_err() {
                UNSEEN_RESULT.store(true, Ordering::Release);
            }
        });
    }

    /// Sign out: revoke the session (best effort) and forget this device's account key.
    pub fn sign_out(&mut self) {
        if self.busy {
            return;
        }
        let path = self.settings_path.clone();
        let _turn = account_turn();
        let transport = HttpSyncTransport::new(path);
        transport.logout();
        self.signed_in = false;
        self.stage = SyncStage::Email;
        self.code.clear();
        self.phrase = TextEdit::new("");
        self.last_synced_at = None;
        self.last_report = None;
        self.error = None;
    }

    /// A save landed locally: sync in five seconds.
    pub fn note_local_edit(&mut self, now: f64) {
        if self.signed_in {
            self.edit_due = Some(now + 5.0);
        }
    }

    pub fn update_phrase_suggestions(&mut self) {
        let text = self.phrase.text.clone();
        let last = text
            .split(|c: char| !c.is_alphabetic())
            .rfind(|word| !word.is_empty())
            .unwrap_or("")
            .to_lowercase();
        self.suggestions = if last.len() >= 2 && is_word_prefix(&last) {
            let exact = last == "x";
            let matches = completions(&last, 5);
            if exact || matches.len() == 1 && matches[0] == last {
                Vec::new()
            } else {
                matches.into_iter().map(str::to_string).collect()
            }
        } else {
            Vec::new()
        };
    }

    /// Replace the last typed word with a suggestion.
    pub fn append_suggestion(&mut self, word: &str) {
        let text = self.phrase.text.clone();
        let mut out = String::new();
        let mut last_start = 0usize;
        for (index, character) in text.char_indices() {
            if character.is_alphabetic() {
                if index == 0 || !text[..index].chars().last().is_some_and(char::is_alphabetic) {
                    last_start = index;
                }
            }
        }
        if let Some(first_alpha) = text.char_indices().rev().find(|(_, c)| c.is_alphabetic()).map(|(i, _)| i) {
            let mut start = first_alpha;
            for (index, character) in text[..first_alpha].char_indices().rev() {
                if character.is_alphabetic() {
                    start = index;
                } else {
                    break;
                }
            }
            last_start = start;
        }
        out.push_str(&text[..last_start]);
        out.push_str(word);
        out.push(' ');
        self.phrase = TextEdit::new(out);
        self.suggestions.clear();
    }

    /// Drain worker results and run periodic/auto sync. Returns true when the workspace
    /// should be reloaded from disk.
    pub fn poll(&mut self, now: f64, paths: &Option<(PathBuf, PathBuf)>, automatic: bool) -> bool {
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        if !events.is_empty() {
            self.rx = None;
        }
        let mut reload = false;
        for event in events {
            self.busy = false;
            match event {
                SyncEvent::CodeSent(Ok(())) => {
                    self.stage = SyncStage::Code;
                    self.code.clear();
                    self.error = None;
                }
                SyncEvent::CodeSent(Err(message)) => {
                    self.error = Some(message);
                }
                SyncEvent::Verified(Ok(VerifyOutcome::KeyReady)) => {
                    self.signed_in = true;
                    self.stage = SyncStage::Status;
                    self.error = None;
                    self.start_sync(paths.clone());
                }
                SyncEvent::Verified(Ok(VerifyOutcome::NeedsPhrase(hint))) => {
                    self.signed_in = true;
                    self.stage = SyncStage::KeyEnter;
                    self.key_format_hint = hint;
                    self.phrase = TextEdit::new("");
                    self.suggestions.clear();
                    self.error = None;
                }
                SyncEvent::Verified(Ok(VerifyOutcome::CreatedKey(words))) => {
                    self.signed_in = true;
                    self.stage = SyncStage::KeyShow;
                    self.key_words = words;
                    self.saved_confirmed = false;
                    self.copied = false;
                    self.error = None;
                }
                SyncEvent::Verified(Err(message)) => {
                    self.error = Some(message);
                    if self.error.as_deref() == Some(CODE_RETRY) {
                        self.code.clear();
                    }
                }
                SyncEvent::PhraseAccepted(Ok(())) => {
                    self.signed_in = true;
                    self.stage = SyncStage::Status;
                    self.error = None;
                    self.start_sync(paths.clone());
                }
                SyncEvent::PhraseAccepted(Err(message)) => {
                    self.error = Some(message);
                }
                SyncEvent::Synced(Ok(report)) => {
                    self.last_synced_at = Some(now);
                    if report.applied > 0 || report.conflicts > 0 {
                        reload = true;
                    }
                    self.last_report = Some(report);
                    self.error = None;
                }
                SyncEvent::Synced(Err(message)) => {
                    self.error = Some(message);
                }
            }
        }
        if self.reload_pending && reload {
            self.reload_pending = false;
        }
        // A window that started a sync may have closed before hearing back.
        if automatic && UNSEEN_RESULT.swap(false, Ordering::AcqRel) {
            reload = true;
        }
        // Edit-triggered sync (5 s debounce) and the 60 s poll, in one window only.
        if automatic && paths.is_some() && self.signed_in && !self.busy && self.stage != SyncStage::KeyShow {
            if let Some(due) = self.edit_due {
                if now >= due {
                    self.edit_due = None;
                    self.start_sync(paths.clone());
                }
            }
            if now >= self.next_auto_sync {
                self.next_auto_sync = now + 60.0;
                self.start_sync(paths.clone());
            }
        }
        reload
    }
}

/// Keys while the sync modal owns focus: digits for the 6-box code, Escape to close.
pub fn handle_sync_key(s: &mut crate::model::State, ev: &KeyEvent, _tx: &mut rune::Tx) -> bool {
    match s.sync.stage {
        SyncStage::Code => s.sync.handle_key(ev),
        SyncStage::Closed => false,
        _ => {
            if ev.key == Key::Escape {
                s.sync.dismiss();
                true
            } else {
                false
            }
        }
    }
}

const CODE_RETRY: &str = "That code didn't work. Check it or request a new one.";

fn valid_email(email: &str) -> bool {
    let mut parts = email.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
        && !email.contains(char::is_whitespace)
}

fn phrase_error(error: &SyncCryptoError) -> &'static str {
    match error {
        SyncCryptoError::InvalidRecoveryCode => "That does not look like a Matilde key. Check the 12 words.",
        SyncCryptoError::RecoveryCodeTypo => "One of the words looks off. Check the spelling and order.",
        _ => "That Matilde key could not be read.",
    }
}

/// A user-facing message for a sync error. Only codes and counts, never content.
fn describe_error(error: &SyncError) -> String {
    match error {
        SyncError::Server(server) => describe_server_error(server),
        SyncError::Transport(_) => "Could not reach sync.matilde.page. Check your connection and try again.".into(),
        SyncError::UnknownKey(_) => "This device is missing part of your account key. Enter your Matilde key again.".into(),
        SyncError::Crypto(SyncCryptoError::RecoveryCodeTypo) => "One of the words looks off. Check the spelling and order.".into(),
        SyncError::Crypto(SyncCryptoError::InvalidRecoveryCode) => "That Matilde key did not unlock this account.".into(),
        SyncError::Crypto(_) => "That Matilde key did not unlock this account.".into(),
        SyncError::Protocol(_) => "The sync server sent something unexpected. Try again in a moment.".into(),
        SyncError::Local(_) => "Sync could not save its changes to this workspace.".into(),
    }
}

fn describe_server_error(server: &SyncServerError) -> String {
    match server.code.as_str() {
        "invalid_code" => CODE_RETRY.into(),
        "invalid_email" => "Enter a valid email address.".into(),
        "rate_limited" => "Too many attempts. Wait a little and try again.".into(),
        "device_limit" => "This account already has the maximum number of devices.".into(),
        "upgrade_required" => "Update Matilde to keep syncing.".into(),
        "mail_failed" => "The email could not be sent. Try again in a moment.".into(),
        "invalid_refresh_token" | "refresh_token_reused" | "session_revoked" | "account_deleted" | "unauthorized" => {
            "Your sync session ended. Sign in again.".into()
        }
        "quota_exceeded" | "quota" => "Sync storage is full.".into(),
        "key_conflict" => "Another device set up sync at the same time. Enter your Matilde key.".into(),
        "key_check_mismatch" => "That Matilde key does not match this account.".into(),
        _ => format!("Sync could not finish ({}).", server.code),
    }
}

// MARK: - Worker jobs

pub(crate) fn run_verify(path: PathBuf, email: String, code: String) -> Result<VerifyOutcome, String> {
    let transport = HttpSyncTransport::new(path);
    transport.email_verify(&email, &code).map_err(|error| describe_error(&error))?;
    let user_id = transport
        .settings_snapshot()
        .user_id
        .clone()
        .ok_or_else(|| "Sign in did not complete.".to_string())?;
    let mut keys = transport.keys().map_err(|error| describe_error(&error))?;

    // Another device may have created the account key first; recover instead.
    if keys.key_id.is_none() {
        let enrollment = enrollment_create(&user_id).map_err(|error| describe_error(&SyncError::Crypto(error)))?;
        match transport.put_keys(&enrollment.request) {
            Ok(()) => {
                transport.store_ring(&enrollment.ring).map_err(|error| describe_error(&error))?;
                let words = enrollment
                    .recovery_key
                    .as_ref()
                    .map(SyncRecoveryKey::words)
                    .unwrap_or_default();
                return Ok(VerifyOutcome::CreatedKey(words));
            }
            Err(SyncError::Server(server)) if server.status == 409 || server.code == "key_conflict" => {
                keys = transport.keys().map_err(|error| describe_error(&error))?;
            }
            Err(error) => return Err(describe_error(&error)),
        }
    }

    // A key exists: use the copy this device already has when it still verifies.
    if let Some(stored) = transport.stored_ring() {
        if stored.user_id == user_id {
            if let Ok(ring) = enrollment_ring(&user_id, stored.current.clone(), &keys) {
                transport.store_ring(&ring).map_err(|error| describe_error(&error))?;
                return Ok(VerifyOutcome::KeyReady);
            }
        }
    }
    Ok(VerifyOutcome::NeedsPhrase(keys.recovery_key_format()))
}

pub(crate) fn run_recover(path: PathBuf, recovery: SyncRecoveryKey) -> Result<(), SyncError> {
    let transport = HttpSyncTransport::new(path);
    let user_id = transport
        .settings_snapshot()
        .user_id
        .clone()
        .ok_or(SyncError::Protocol("not signed in"))?;
    let keys = transport.keys()?;
    let ring = enrollment_recover(&user_id, &keys, &recovery)?;
    transport.store_ring(&ring)
}

pub(crate) fn run_sync(path: PathBuf, root: PathBuf, store_base: PathBuf) -> Result<SyncReport, SyncError> {
    let transport = HttpSyncTransport::new(path);
    let settings = transport.settings_snapshot();
    let user_id = settings.user_id.clone().ok_or(SyncError::Protocol("not signed in"))?;
    let ring = transport.stored_ring().ok_or(SyncError::Protocol("no account key"))?;
    let mut store = WorkspaceSyncStore::open(&root, &store_base, &settings.device_id, "this device")?;
    let mut engine = SyncEngine::new(&transport, &mut store, ring.clone());
    match engine.sync() {
        Ok(report) => Ok(report),
        Err(SyncError::UnknownKey(_)) => {
            // The account rotated to a newer epoch somewhere else: fetch the keys and rebuild.
            let keys = transport.keys()?;
            let rebuilt = enrollment_ring(&user_id, ring.current.clone(), &keys)?;
            transport.store_ring(&rebuilt)?;
            engine.update_ring(rebuilt);
            engine.sync()
        }
        Err(error) => Err(error),
    }
}

// MARK: - View

/// The sync dialog. Callers place it above the editor.
pub fn sync_overlay(s: &SyncManager, still: bool, p: Paper, dark: bool) -> El {
    let (title, subtitle) = match s.stage {
        SyncStage::Email => ("Sync your writing", PRIVACY_COPY.to_string()),
        SyncStage::Code if s.busy => ("Check your email", "Checking the code…".to_string()),
        SyncStage::Code => (
            "Check your email",
            format!("Enter the 6-digit code sent to {}.", s.email.text.trim()),
        ),
        SyncStage::KeyShow => ("Your Matilde key", KEY_CAPTION.to_string()),
        SyncStage::KeyEnter => (
            "Enter your Matilde key",
            match s.key_format_hint {
                Some(RecoveryKeyFormat::Legacy) => "This account uses an older MTLD- key. Enter it, or enter your 12-word key.",
                _ => "Enter the 12 words you saved when you turned on sync. Old MTLD- codes work too.",
            }
            .to_string(),
        ),
        SyncStage::Status | SyncStage::Closed => ("Sync is on", PRIVACY_COPY.to_string()),
    };
    let ink = ink_targets(s.stage, s.email.text.trim().chars().count(), s.code.len());
    let stalled = s.error.is_some() || s.last_report.as_ref().is_some_and(|report| report.quota_exceeded);
    let dialog = ui::Dialog::new("sync", title)
        .picture(s.ink.view(ink, exchange_target(s.stage, s.busy, stalled, still), p, dark))
        .subtitle(subtitle)
        .closable(s.stage != SyncStage::KeyShow)
        .error(s.error.as_deref())
        .on_key(handle_sync_key);
    let dialog = match s.stage {
        SyncStage::Email => sync_email(dialog, s, p),
        SyncStage::Code => sync_code(dialog, s, p),
        SyncStage::KeyShow => sync_key_show(dialog, s, p),
        SyncStage::KeyEnter => sync_key_enter(dialog, s, p),
        SyncStage::Status => sync_status(dialog, s, p),
        SyncStage::Closed => dialog,
    };
    dialog.build(p, dark, |s: &mut State| s.sync.dismiss())
}

fn sync_email(dialog: ui::Dialog, s: &SyncManager, p: Paper) -> ui::Dialog {
    let input = ui::style_input(text_input(&s.email, ui::body_font()), p)
        .key("sync-email")
        .label("Email address")
        .placeholder("you@example.com", p.muted.alpha(0.7))
        .single_line()
        .autofocus()
        .on_edit(|s: &mut State| &mut s.sync.email)
        .on_input_key(|s: &mut State, ev, _tx: &mut Tx| {
            if ev.key == Key::Enter {
                s.sync.submit_email();
                return true;
            }
            false
        });
    let label = if s.busy { "Sending code…" } else { "Continue" };
    dialog
        .section(
            col()
                .key("sync-step-email")
                .w_full()
                .gap(ui::SPACE_SM)
                .child(ui::field("Email", None, input, s.email.focused, p))
                .child(ui::caption("You’ll get a 6-digit code to sign in.", p)),
        )
        .footer(
            None,
            vec![
                ui::ghost_button("Cancel", p, |s, _tx| s.sync.dismiss()),
                ui::primary_button(label, !s.busy, p, |s, _tx| s.sync.submit_email()),
            ],
        )
}

fn sync_code(dialog: ui::Dialog, s: &SyncManager, p: Paper) -> ui::Dialog {
    let mut boxes = row().key("sync-step-code").w_full().gap(ui::SPACE_SM);
    for index in 0..6 {
        let digit = s.code.chars().nth(index).map(|c| c.to_string()).unwrap_or_default();
        let active = index == s.code.len().min(5) && !s.busy;
        boxes = boxes.child(
            el()
                .key(format!("sync-code-{index}"))
                .grow(1.0)
                .h(54.0)
                .center()
                .radius(ui::RADIUS_LG)
                .fill(p.sidebar)
                .border(
                    if active { 1.5 } else { 1.0 },
                    if active { p.accent.alpha(0.65) } else { p.ink.alpha(0.14) },
                )
                .child(text(digit).font(serif(24.0, 600.0, 28.0)).color(p.ink)),
        );
    }
    dialog.section(boxes).footer(
        Some(ui::ghost_button("Use a different email", p, |s, _tx| {
            s.sync.stage = SyncStage::Email;
            s.sync.code.clear();
            s.sync.error = None;
        })),
        vec![ui::ghost_button("Send a new code", p, |s, _tx| s.sync.submit_email())],
    )
}

fn sync_key_show(dialog: ui::Dialog, s: &SyncManager, p: Paper) -> ui::Dialog {
    let mut grid = col().w_full().gap(8.0);
    for chunk in s.key_words.chunks(3) {
        let mut row_el = row().w_full().gap(8.0);
        for (offset, word) in chunk.iter().enumerate() {
            let number = s.key_words.chunks(3).position(|other| other.as_ptr() == chunk.as_ptr()).unwrap_or(0) * 3
                + offset
                + 1;
            row_el = row_el.child(
                row()
                    .grow(1.0)
                    .w(0.0)
                    .center_y()
                    .gap(8.0)
                    .px(10.0)
                    .py(8.0)
                    .radius(ui::RADIUS_MD)
                    .fill(p.sidebar)
                    .border(1.0, p.hairline)
                    .child(
                        text(format!("{number}."))
                            .font(ui_font(11.0, 500.0))
                            .color(p.muted.alpha(0.8))
                            .w(20.0),
                    )
                    .child(text(word.clone()).font(serif(16.5, 500.0, 20.0)).color(p.ink)),
            );
        }
        grid = grid.child(row_el);
    }

    let confirm_color = if s.saved_confirmed { p.accent } else { p.muted };
    let checkbox = row()
        .key("sync-key-confirm")
        .w_full()
        .center_y()
        .gap(10.0)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut crate::model::State, _tx: &mut rune::Tx| {
            s.sync.saved_confirmed = !s.sync.saved_confirmed;
        })
        .child(
            el()
                .size(18.0, 18.0)
                .center()
                .radius(5.0)
                .fill(if s.saved_confirmed { p.button_bg } else { Color::TRANSPARENT })
                .border(1.5, if s.saved_confirmed { p.button_bg } else { p.muted.alpha(0.6) })
                .child(if s.saved_confirmed {
                    icon(&icons::CHECK, 13.0).color(p.button_ink)
                } else {
                    el()
                }),
        )
        .child(
            text(KEY_CONFIRM_LABEL)
                .font(ui_font(13.5, 500.0))
                .color(confirm_color),
        );

    let copy_label = if s.copied { "Copied" } else { "Copy key" };
    dialog
        .section(grid)
        .section(checkbox)
        .footer(
            Some(ui::ghost_button(copy_label, p, |s, tx| s.sync.copy_key(tx))),
            vec![ui::primary_button(
                if s.busy { "Starting sync…" } else { "Continue" },
                s.saved_confirmed && !s.busy,
                p,
                |s, _tx| {
                    let paths = workspace_paths(s);
                    s.sync.confirm_key_saved(paths);
                },
            )],
        )
}

fn sync_key_enter(dialog: ui::Dialog, s: &SyncManager, p: Paper) -> ui::Dialog {
    let input = ui::style_input(text_input(&s.phrase, serif(15.0, 400.0, 24.0)), p)
        .key("sync-phrase")
        .label("Matilde key")
        .placeholder("word1 word2 … word12", p.muted.alpha(0.7))
        .return_inserts_newline(true)
        .autofocus()
        .min_h(76.0)
        .on_edit(|s: &mut State| {
            s.sync.update_phrase_suggestions();
            &mut s.sync.phrase
        })
        .on_input_key(|s: &mut State, ev, _tx: &mut Tx| {
            if ev.key == Key::Enter && ev.mods.cmd {
                s.sync.submit_phrase();
                return true;
            }
            false
        });
    let mut content = col()
        .key("sync-step-key-enter")
        .w_full()
        .gap(ui::SPACE_MD)
        .child(ui::field("Matilde key", None, input, s.phrase.focused, p));
    if !s.suggestions.is_empty() {
        let mut chips = row().w_full().gap(6.0);
        for word in &s.suggestions {
            let suggestion = word.clone();
            chips = chips.child(ui::choice_chip(word, false, p, move |s, _tx| {
                s.sync.append_suggestion(&suggestion);
            }));
        }
        content = content.child(chips);
    }
    dialog.section(content).footer(
        None,
        vec![
            ui::ghost_button("Cancel", p, |s, _tx| s.sync.dismiss()),
            ui::primary_button(
                if s.busy { "Unlocking…" } else { "Unlock sync" },
                !s.busy,
                p,
                |s, _tx| s.sync.submit_phrase(),
            ),
        ],
    )
}

fn sync_status(dialog: ui::Dialog, s: &SyncManager, p: Paper) -> ui::Dialog {
    let headline = if s.busy {
        "Syncing your notes…".to_string()
    } else if let Some(report) = &s.last_report {
        if report.quota_exceeded {
            "Sync storage is full.".to_string()
        } else if report.pushed == 0 && report.applied == 0 {
            "Everything is up to date.".to_string()
        } else {
            format!("Synced: {} sent, {} received.", report.pushed, report.applied)
        }
    } else if s.last_synced_at.is_some() {
        "Synced.".to_string()
    } else {
        "Ready to sync.".to_string()
    };
    let mut lines = col().grow(1.0).min_w(0.0).gap(ui::SPACE_XS).child(
        text(headline).font(ui_font(13.0, 500.0)).color(p.ink),
    );
    if let Some(report) = s.last_report.as_ref().filter(|report| report.conflicts > 0) {
        lines = lines.child(ui::caption(
            &format!(
                "{} conflicting edit{} kept as a new draft.",
                report.conflicts,
                if report.conflicts == 1 { "" } else { "s" }
            ),
            p,
        ));
    }
    dialog
        .section(
            row()
                .key("sync-step-status")
                .w_full()
                .center_y()
                .gap(ui::SPACE_MD)
                .padding(ui::SPACE_MD)
                .radius(ui::RADIUS_LG)
                .fill(p.sidebar)
                .border(1.0, p.hairline)
                .child(icon(&icons::CLOUD_LOCK, 18.0).color(p.accent))
                .child(lines),
        )
        .footer(
            Some(ui::ghost_button("Sign out", p, |s, _tx| {
                s.sync.sign_out();
                s.post_change(crate::windows::Change::SyncAccount);
            })),
            vec![ui::primary_button(
                if s.busy { "Syncing…" } else { "Sync now" },
                !s.busy,
                p,
                |s, _tx| {
                    let paths = workspace_paths(s);
                    s.sync.start_sync(paths);
                },
            )],
        )
}

fn workspace_paths(s: &crate::model::State) -> Option<(PathBuf, PathBuf)> {
    let workspace = s.workspace.as_ref()?;
    let store_base = workspace.store().directory.parent()?.to_path_buf();
    Some((workspace.root().to_path_buf(), store_base))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otp_boxes_take_digits_and_backspace() {
        let mut manager = SyncManager::default();
        manager.stage = SyncStage::Code;
        let event = |key: Key| KeyEvent { key, mods: rune::Mods::default() };
        assert!(manager.handle_key(&event(Key::Text("12a3".into()))));
        assert_eq!(manager.code, "123");
        manager.busy = true; // avoid auto-submit network work in the unit test
        for _ in 0..20 {
            manager.handle_key(&event(Key::Text("9".into())));
        }
        assert_eq!(manager.code.len(), 6);
        manager.handle_key(&event(Key::Backspace));
        assert_eq!(manager.code.len(), 5);
        manager.handle_key(&event(Key::Escape));
        assert_eq!(manager.stage, SyncStage::Closed);
    }

    #[test]
    fn key_show_cannot_be_dismissed_until_saved() {
        let mut manager = SyncManager::default();
        manager.stage = SyncStage::KeyShow;
        manager.key_words = vec!["hawk".into(); 12];
        manager.dismiss();
        assert_eq!(manager.stage, SyncStage::KeyShow);
        let event = KeyEvent { key: Key::Escape, mods: rune::Mods::default() };
        assert!(manager.handle_key(&event));
        assert_eq!(manager.stage, SyncStage::KeyShow);
    }

    #[test]
    fn phrase_suggestions_complete_the_last_word() {
        let mut manager = SyncManager::default();
        manager.phrase = TextEdit::new("hawk jell");
        manager.update_phrase_suggestions();
        assert_eq!(manager.suggestions, vec!["jelly".to_string()]);
        manager.append_suggestion("jelly");
        assert_eq!(manager.phrase.text, "hawk jelly ");
        assert!(manager.suggestions.is_empty());
    }

    #[test]
    fn email_and_error_copy_are_friendly_and_private() {
        assert!(valid_email("anna@example.com"));
        assert!(!valid_email("anna"));
        assert!(!valid_email("anna@example"));
        assert!(!valid_email("an na@example.com"));
        let message = describe_server_error(&SyncServerError {
            status: 401,
            code: "session_revoked".into(),
            retry_after: None,
        });
        assert!(message.contains("Sign in again"));
        assert!(!PRIVACY_COPY.to_lowercase().contains("we "));
    }
}
