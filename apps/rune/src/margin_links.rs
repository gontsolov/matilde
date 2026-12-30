//! Share for Feedback (margin links, UI-33): an encrypted link to one note that a reader opens
//! in the browser and leaves notes on, which come back as margin comments.
//!
//! Byte-compatible with MatildeKit's `Sharing/` and the browser reader; the format is described
//! in `docs/margin-links.md`. The link's key is only in its URL fragment and, on this Mac, in the
//! workspace database: never in the Markdown, never synced, never sent to the server.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Local, TimeZone};
use rune::{El, ScrollSpec, TextEdit, Tx, WakeKey, col, el, row, text};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::comments::{AnchoredPassage, CommentAnchor, UserComment, relocate};
use crate::model::{Screen, State};
use crate::sync::crypto::{
    CryptoResult, KEY_SIZE, NONCE_SIZE, SyncCryptoError, TAG_SIZE, derive_key, open, random_bytes,
    seal, validate_id,
};
use crate::sync::https::HttpSyncTransport;
use crate::sync::ui::account_turn;
use crate::sync::wire::SyncError;
use crate::theme::{Paper, ui_font};
use crate::ui;
use crate::windows::{self, Change};
use crate::workspace::{Workspace, now_seconds};

pub const TITLE: &str = "Share for Feedback";
pub const MENU_TITLE: &str = "Share for Feedback…";
const SIGNED_OUT: &str = if cfg!(windows) {
    "Turn on Sync and sign in on this PC, then create a link for this note."
} else {
    "Turn on Sync and sign in on this Mac, then create a link for this note."
};
const REVOKE_TITLE: &str = "Revoke this link?";
const REVOKE_COPY: &str = "Anyone with the link won’t be able to read this note anymore. Notes already left on it stay with you.";
const LINK_COPIED: &str = "Link copied to the clipboard";
const GENERIC_ERROR: &str = "Something went wrong. Try again.";

const KEY_STATE: &str = "marginLink.key.";
const READER_BASE: &str = "https://matilde.page/r/";
const ENVELOPE_VERSION: u8 = 1;
const COMMENT_KEY_INFO: &str = "matilde-share-comment-v1";
const BUSY_WAKE: WakeKey = WakeKey::new(11);
const COPIED_WAKE: WakeKey = WakeKey::new(12);
const WATCH_WAKE: WakeKey = WakeKey::new(13);
const COPIED_SECONDS: f64 = 1.8;
/// How often shared notes are checked for what readers left.
const WATCH_INTERVAL: f64 = 120.0;

// MARK: - Link ids, keys and encryption

/// 16 random bytes as 22 unpadded base64url characters.
fn new_share_id() -> String {
    URL_SAFE_NO_PAD.encode(random_bytes(16))
}

/// The key that opens a link. It never appears in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkKey([u8; KEY_SIZE]);

impl std::fmt::Debug for LinkKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkKey(redacted)")
    }
}

impl LinkKey {
    fn generate() -> Self {
        let mut key = [0u8; KEY_SIZE];
        key.copy_from_slice(&random_bytes(KEY_SIZE));
        Self(key)
    }

    fn parse(value: &str) -> Option<Self> {
        URL_SAFE_NO_PAD.decode(value).ok()?.try_into().ok().map(Self)
    }

    fn encoded(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    /// Reader notes use their own key, derived from the link's.
    fn for_comments(&self) -> [u8; KEY_SIZE] {
        derive_key(&self.0, &[], COMMENT_KEY_INFO)
    }
}

fn link_url(share_id: &str, key: &LinkKey) -> String {
    format!("{READER_BASE}{share_id}#k={}", key.encoded())
}

/// Where a link's key is kept, shared with the Mac app on the same workspace.
fn key_state(share_id: &str) -> String {
    format!("{KEY_STATE}{share_id}")
}

fn seal_envelope(json: &[u8], key: &[u8; KEY_SIZE], nonce: &[u8], aad: &str) -> CryptoResult<String> {
    let mut envelope = vec![ENVELOPE_VERSION];
    envelope.extend_from_slice(nonce);
    envelope.extend(seal(json, key, nonce, aad.as_bytes())?);
    Ok(URL_SAFE_NO_PAD.encode(envelope))
}

fn open_envelope(envelope: &str, key: &[u8; KEY_SIZE], aad: &str) -> CryptoResult<Vec<u8>> {
    let bytes = URL_SAFE_NO_PAD.decode(envelope).map_err(|_| SyncCryptoError::Malformed)?;
    if bytes.len() < 1 + NONCE_SIZE + TAG_SIZE {
        return Err(SyncCryptoError::Malformed);
    }
    if bytes[0] != ENVELOPE_VERSION {
        return Err(SyncCryptoError::UnsupportedVersion(bytes[0]));
    }
    let (nonce, sealed) = bytes[1..].split_at(NONCE_SIZE);
    open(sealed, key, nonce, aad.as_bytes())
}

fn snapshot_aad(share_id: &str) -> String {
    format!("matilde-share-v1:snapshot:{share_id}")
}

fn comment_aad(share_id: &str, comment_id: &str) -> String {
    format!("matilde-share-v1:comment:{share_id}:{comment_id}")
}

/// The note as the reader sees it. Fields are in alphabetical order: the JSON is canonical.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    body: String,
    created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    goal: Option<String>,
    title: String,
    version: u32,
}

fn seal_snapshot(snapshot: &Snapshot, share_id: &str, key: &LinkKey, nonce: &[u8]) -> CryptoResult<String> {
    let json = serde_json::to_vec(snapshot).map_err(|_| SyncCryptoError::Malformed)?;
    seal_envelope(&json, &key.0, nonce, &snapshot_aad(share_id))
}

/// One note a reader left, in the same anchor terms as a margin comment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderNote {
    author: String,
    body: String,
    created_at: i64,
    id: String,
    prefix: String,
    quote: String,
    suffix: String,
}

fn open_reader_note(envelope: &str, share_id: &str, comment_id: &str, key: &LinkKey) -> CryptoResult<ReaderNote> {
    validate_id(comment_id, "commentId")?;
    let json = open_envelope(envelope, &key.for_comments(), &comment_aad(share_id, comment_id))?;
    let note: ReaderNote = serde_json::from_slice(&json).map_err(|_| SyncCryptoError::Malformed)?;
    if note.id != comment_id {
        return Err(SyncCryptoError::Malformed);
    }
    Ok(note)
}

impl ReaderNote {
    /// The margin comment for this note. When its passage is gone it stays detached, and comes
    /// back if the words do.
    fn margin_comment(&self, draft_id: &str, body: &str) -> Option<UserComment> {
        let author = self.author.trim();
        let created = self.created_at as f64 / 1000.0;
        let mut comment = UserComment {
            id: Uuid::parse_str(&self.id).ok()?,
            draft_id: draft_id.to_string(),
            text: self.body.clone(),
            anchor: CommentAnchor {
                location: 0,
                length: 0,
                quote: self.quote.clone(),
                prefix: self.prefix.clone(),
                suffix: self.suffix.clone(),
            },
            created,
            modified: created,
            author: Some(if author.is_empty() { "A reader".into() } else { author.to_string() }),
            archived: false,
            editor: TextEdit::new(self.body.clone()).with_return_inserts_newline(true),
        };
        let found = relocate(&comment, body).or_else(|| {
            // The reader saw only the words of a link to another note.
            let (words, pieces) = crate::note_links::words_only(body);
            (words != body)
                .then(|| relocate(&comment, &words))
                .flatten()
                .map(|range| crate::note_links::original_range(&pieces, range))
        });
        if let Some(range) = found {
            comment.apply_range(range, body);
        }
        Some(comment)
    }
}

// MARK: - Server work, off the main thread

/// One link as the server lists it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    pub id: String,
    #[serde(default)]
    pub draft_id: String,
    #[serde(default)]
    pub expires_at: Option<i64>,
    pub created_at: i64,
    #[serde(default)]
    pub expired: bool,
}

/// An encrypted reader note as the server hands it over.
#[derive(Clone, Debug, Deserialize)]
pub struct SealedNote {
    pub id: String,
    pub ciphertext: String,
}

#[derive(Clone, Debug)]
enum Request {
    List,
    Create { share_id: String, ciphertext: String, expires_at: Option<i64> },
    Revoke { share_id: String, key: Option<LinkKey> },
    /// What readers left on every shared note this workspace has a key for.
    Watch { keys: HashMap<String, LinkKey>, expired: bool },
}

#[derive(Debug)]
enum Outcome {
    Listed(Result<Vec<Share>, SyncError>),
    Created { share_id: String, result: Result<Share, SyncError> },
    Revoked { share_id: String, result: Result<(), SyncError>, notes: Vec<ReaderNote> },
    /// Notes by draft, and whether every link could be read.
    Watched { result: Result<Vec<(String, Vec<ReaderNote>)>, SyncError>, complete: bool },
}

struct Reply {
    draft_id: String,
    outcome: Outcome,
}

fn reader_notes(transport: &HttpSyncTransport, share_id: &str, key: &LinkKey) -> Result<Vec<ReaderNote>, SyncError> {
    Ok(transport
        .share_comments(share_id)?
        .iter()
        // A row that does not open was not written with this link.
        .filter_map(|row| open_reader_note(&row.ciphertext, share_id, &row.id, key).ok())
        .collect())
}

fn run(settings_path: PathBuf, draft_id: &str, request: Request) -> Outcome {
    let _turn = account_turn();
    let transport = HttpSyncTransport::new(settings_path);
    match request {
        Request::List => Outcome::Listed(transport.shares(draft_id)),
        Request::Create { share_id, ciphertext, expires_at } => {
            let result = transport.create_share(&share_id, draft_id, &ciphertext, expires_at);
            Outcome::Created { share_id, result }
        }
        Request::Revoke { share_id, key } => {
            let result = transport.revoke_share(&share_id);
            // Notes left since the last check would be out of reach once the link is gone.
            let notes = match (&result, key) {
                (Ok(()), Some(key)) => reader_notes(&transport, &share_id, &key).unwrap_or_default(),
                _ => Vec::new(),
            };
            Outcome::Revoked { share_id, result, notes }
        }
        Request::Watch { keys, expired } => {
            let shares = match transport.all_shares() {
                Ok(shares) => shares,
                Err(error) => return Outcome::Watched { result: Err(error), complete: false },
            };
            let mut found: Vec<(String, Vec<ReaderNote>)> = Vec::new();
            let mut complete = true;
            for share in shares.into_iter().filter(|share| expired || !share.expired) {
                let Some(key) = keys.get(&share.id) else { continue };
                match reader_notes(&transport, &share.id, key) {
                    Ok(notes) if notes.is_empty() => {}
                    Ok(notes) => found.push((share.draft_id, notes)),
                    Err(_) => complete = false,
                }
            }
            Outcome::Watched { result: Ok(found), complete }
        }
    }
}

fn needs_sign_in(error: &SyncError) -> bool {
    matches!(error, SyncError::Server(server) if server.ends_session() || server.code == "unauthorized")
}

fn describe(error: &SyncError) -> &'static str {
    match error {
        SyncError::Transport(_) => "You’re offline. Check your connection and try again.",
        SyncError::Server(_) if cfg!(windows) && needs_sign_in(error) => "Sign in on this PC to share links.",
        SyncError::Server(_) if needs_sign_in(error) => "Sign in on this Mac to share links.",
        SyncError::Server(server) => match server.code.as_str() {
            "rate_limited" | "too_many_shares" => {
                "You’ve made a lot of links in a short while. Revoke an old one or try again later."
            }
            "upgrade_required" => "Update Matilde to share links.",
            "not_found" => "That link no longer exists.",
            "record_too_large" | "batch_too_large" => "This note is too long to share.",
            _ if server.is_transient() => "The server is busy right now. Try again in a moment.",
            _ => GENERIC_ERROR,
        },
        _ => GENERIC_ERROR,
    }
}

// MARK: - The dialog's state

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Expiry {
    #[default]
    Week,
    Month,
    Never,
}

impl Expiry {
    const ALL: [Expiry; 3] = [Expiry::Week, Expiry::Month, Expiry::Never];

    fn title(self) -> &'static str {
        match self {
            Expiry::Week => "7 days",
            Expiry::Month => "30 days",
            Expiry::Never => "Never",
        }
    }

    fn milliseconds(self) -> Option<i64> {
        let day = 24 * 3600 * 1000;
        match self {
            Expiry::Week => Some(7 * day),
            Expiry::Month => Some(30 * day),
            Expiry::Never => None,
        }
    }
}

struct Link {
    share: Share,
    /// Missing when the link was made on another device.
    key: Option<LinkKey>,
}

impl Link {
    fn load(share: Share, workspace: &Workspace) -> Self {
        let key = workspace
            .state(&key_state(&share.id))
            .ok()
            .flatten()
            .and_then(|value| LinkKey::parse(&value));
        Self { share, key }
    }

    fn url(&self) -> Option<String> {
        self.key.as_ref().map(|key| link_url(&self.share.id, key))
    }

    fn expired(&self, now: f64) -> bool {
        self.share.expired || self.share.expires_at.is_some_and(|at| at as f64 / 1000.0 <= now)
    }
}

fn expiry_text(link: &Link, now: f64) -> String {
    if link.expired(now) {
        return "Expired".into();
    }
    let Some(at) = link.share.expires_at else { return "Never expires".into() };
    let hours = ((at as f64 / 1000.0 - now) / 3600.0).round() as i64;
    match hours {
        ..1 => "Expires in less than an hour".into(),
        1 => "Expires in 1 hour".into(),
        2..48 => format!("Expires in {hours} hours"),
        _ => format!("Expires in {} days", (hours as f64 / 24.0).round() as i64),
    }
}

fn created_text(link: &Link) -> String {
    match Local.timestamp_millis_opt(link.share.created_at).single() {
        Some(date) => format!("Created {}", date.format("%-d %b %Y")),
        None => "Created".into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Quiet(String),
    Error(String),
}

pub struct ShareState {
    pub open: bool,
    draft_id: String,
    expiry: Expiry,
    links: Vec<Link>,
    /// The link just made, kept if a list fetched meanwhile does not have it yet.
    created: Option<String>,
    copied: Option<(String, Option<f64>)>,
    confirm_revoke: Option<String>,
    status: Option<Status>,
    loading: bool,
    creating: bool,
    watching: bool,
    next_watch: f64,
    /// Expired links were read once since Matilde opened; nobody can add to them anymore.
    read_expired: bool,
    revoking: Option<String>,
    replies: Option<(Sender<Reply>, Receiver<Reply>)>,
}

impl Default for ShareState {
    fn default() -> Self {
        Self {
            open: false,
            draft_id: String::new(),
            expiry: Expiry::default(),
            links: Vec::new(),
            created: None,
            copied: None,
            confirm_revoke: None,
            status: None,
            loading: false,
            creating: false,
            watching: false,
            next_watch: 0.0,
            read_expired: false,
            revoking: None,
            replies: None,
        }
    }
}

impl ShareState {
    fn waiting(&self) -> bool {
        self.loading || self.creating || self.revoking.is_some()
    }

    /// Escape and the close button: a question first goes back to the links.
    pub fn dismiss(&mut self) {
        if self.confirm_revoke.take().is_none() {
            self.open = false;
        }
    }

    fn send(&mut self, settings_path: PathBuf, request: Request) {
        let sender = self.replies.get_or_insert_with(channel).0.clone();
        let draft_id = self.draft_id.clone();
        thread::spawn(move || {
            let outcome = run(settings_path, &draft_id, request);
            let _ = sender.send(Reply { draft_id, outcome });
        });
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.status = Some(Status::Error(message.into()));
    }

    fn mark_copied(&mut self, share_id: &str) {
        self.copied = Some((share_id.to_string(), None));
    }

    fn just_copied(&self, share_id: &str) -> bool {
        self.copied.as_ref().is_some_and(|(id, _)| id == share_id)
    }
}

/// A shared note in the dialog, for screenshots.
pub fn seed_sample_link(state: &mut State) {
    let now = (now_seconds() * 1000.0) as i64;
    let day = 24 * 3600 * 1000;
    let link = |id: &str, expires_at, created_at| Link {
        share: Share { id: id.into(), draft_id: String::new(), expires_at, created_at, expired: false },
        key: Some(LinkKey::generate()),
    };
    state.sync.signed_in = true;
    state.share.open = true;
    state.share.links = vec![link("first", Some(now + 7 * day), now)];
}

/// The snapshot, sealed with a new key that is on this Mac before anything is sent, so a link
/// that reached the server can always be opened and read from here.
fn prepare(
    workspace: &Workspace,
    title: &str,
    body: &str,
    expiry: Expiry,
    now_ms: i64,
) -> Result<Request, &'static str> {
    let snapshot = Snapshot {
        body: body.to_string(),
        created_at: now_ms,
        // Readers see the writing, not what the writer is going for.
        goal: None,
        title: title.to_string(),
        version: 1,
    };
    let share_id = new_share_id();
    let key = LinkKey::generate();
    let ciphertext = seal_snapshot(&snapshot, &share_id, &key, &random_bytes(NONCE_SIZE))
        .map_err(|_| "The note couldn’t be encrypted.")?;
    workspace.set_state(&key_state(&share_id), &key.encoded()).map_err(|_| GENERIC_ERROR)?;
    Ok(Request::Create {
        share_id,
        ciphertext,
        expires_at: expiry.milliseconds().map(|length| now_ms + length),
    })
}

impl State {
    pub fn can_share(&self) -> bool {
        self.screen == Screen::Editor
            && self.workspace.is_some()
            && self.notes.get(self.active).is_some_and(|note| !note.draft_id.is_empty())
    }

    pub fn open_share(&mut self) {
        self.palette_open = false;
        self.assist_menu_open = false;
        self.more_menu_open = false;
        self.session.menu_open = false;
        if !self.can_share() {
            return;
        }
        let draft_id = self.notes[self.active].draft_id.clone();
        if self.share.draft_id != draft_id {
            self.share = ShareState {
                draft_id,
                replies: self.share.replies.take(),
                watching: self.share.watching,
                next_watch: self.share.next_watch,
                read_expired: self.share.read_expired,
                ..ShareState::default()
            };
        }
        self.share.open = true;
        self.share.confirm_revoke = None;
        self.share.created = None;
        self.share.copied = None;
        self.share.status = None;
        if self.sync.signed_in && !self.share.loading {
            self.share.loading = true;
            self.share.send(self.sync.settings_path.clone(), Request::List);
        }
        self.watch_for_reader_notes();
    }

    fn create_share(&mut self) {
        // One link per note; until the list is in, there may already be one.
        let taken = self.share.links.iter().any(|link| !link.expired(now_seconds()));
        if taken || self.share.creating || self.share.loading || !self.can_share() {
            return;
        }
        self.flush_active();
        let Some(workspace) = self.workspace.as_ref() else { return };
        let Some(note) = self.notes.iter().find(|note| note.draft_id == self.share.draft_id) else { return };
        if note.is_dirty() {
            self.share.fail("Your last changes couldn’t be saved. Try again.");
            return;
        }
        let title = crate::model::note_title_label(&note.title.text);
        let request = prepare(
            workspace,
            &title,
            // The notes it links to are not part of what is shared.
            &crate::note_links::words_only(&note.body.text).0,
            self.share.expiry,
            (now_seconds() * 1000.0) as i64,
        );
        self.share.created = None;
        self.share.copied = None;
        self.share.status = None;
        match request {
            Ok(request) => {
                self.share.creating = true;
                self.share.send(self.sync.settings_path.clone(), request);
            }
            Err(message) => self.share.fail(message),
        }
    }

    fn revoke_share(&mut self) {
        let Some(share_id) = self.share.confirm_revoke.take() else { return };
        if self.share.revoking.is_some() {
            return;
        }
        let key = self
            .share
            .links
            .iter()
            .find(|link| link.share.id == share_id)
            .and_then(|link| link.key.clone());
        self.share.status = None;
        self.share.revoking = Some(share_id.clone());
        self.share.send(self.sync.settings_path.clone(), Request::Revoke { share_id, key });
    }

    /// Ask in the background what readers left on any shared note. Nothing is sent when no link
    /// was ever made here.
    fn watch_for_reader_notes(&mut self) {
        if self.share.watching || !self.sync.signed_in {
            return;
        }
        let Some(workspace) = self.workspace.as_ref() else { return };
        let keys: HashMap<String, LinkKey> = workspace
            .states_starting_with(KEY_STATE)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(id, key)| Some((id, LinkKey::parse(&key)?)))
            .collect();
        if keys.is_empty() {
            return;
        }
        self.share.watching = true;
        let expired = !self.share.read_expired;
        self.share.send(self.sync.settings_path.clone(), Request::Watch { keys, expired });
    }

    fn copy_share(&mut self, share_id: &str, tx: &mut Tx) {
        let url = self.share.links.iter().find(|link| link.share.id == share_id).and_then(Link::url);
        if let Some(url) = url {
            tx.copy(url);
            self.share.mark_copied(share_id);
        }
    }

    /// Take in finished requests. Returns true when something visible changed.
    pub fn poll_share(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut redraw = false;
        while let Some(reply) = self.share.replies.as_ref().and_then(|(_, replies)| replies.try_recv().ok()) {
            redraw = true;
            if let Some(url) = self.take_share_reply(reply) {
                tx.copy(url);
            }
        }
        // One window checks for all of them.
        if self.workspace.is_some() && self.sync.signed_in && windows::is_lead(&self.window) {
            if now >= self.share.next_watch {
                self.share.next_watch = now + WATCH_INTERVAL;
                self.watch_for_reader_notes();
            }
            tx.wake_at_key(WATCH_WAKE, self.share.next_watch);
        }
        if self.share.waiting() {
            tx.wake_at_key(BUSY_WAKE, now + 0.12);
        } else if self.share.watching {
            tx.wake_at_key(BUSY_WAKE, now + 0.5);
        }
        if let Some((_, until)) = self.share.copied.as_mut() {
            let until = *until.get_or_insert(now + COPIED_SECONDS);
            if now >= until {
                self.share.copied = None;
                redraw = true;
            } else {
                tx.wake_at_key(COPIED_WAKE, until);
            }
        }
        redraw
    }

    /// Returns a new link's address, to go on the clipboard. The dialog may have been closed, or
    /// opened on another note, while the request ran.
    fn take_share_reply(&mut self, reply: Reply) -> Option<String> {
        let Reply { draft_id, outcome } = reply;
        let current = self.share.draft_id == draft_id;
        let shown = current && self.share.open;
        let error = match &outcome {
            Outcome::Listed(Err(error))
            | Outcome::Created { result: Err(error), .. }
            | Outcome::Revoked { result: Err(error), .. } => Some(describe(error)),
            // A check nobody asked for fails quietly; the next one tries again.
            _ => None,
        };
        if let Outcome::Listed(Err(error))
        | Outcome::Created { result: Err(error), .. }
        | Outcome::Revoked { result: Err(error), .. }
        | Outcome::Watched { result: Err(error), .. } = &outcome
            && needs_sign_in(error)
        {
            self.sync.refresh_account();
            self.post_change(Change::SyncAccount);
        }
        let mut copy = None;
        let mut status = None;
        match outcome {
            Outcome::Listed(result) => {
                if current {
                    self.share.loading = false;
                    if let (Ok(shares), Some(workspace)) = (result, self.workspace.as_ref()) {
                        // A link made while the list was on its way may be missing from it.
                        let mut links: Vec<Link> =
                            shares.into_iter().map(|share| Link::load(share, workspace)).collect();
                        if let Some(created) = &self.share.created
                            && !links.iter().any(|link| &link.share.id == created)
                            && let Some(at) = self.share.links.iter().position(|link| &link.share.id == created)
                        {
                            links.insert(0, self.share.links.remove(at));
                        }
                        self.share.links = links;
                    }
                }
                if !shown {
                    return None;
                }
            }
            Outcome::Created { share_id, result } => {
                if current {
                    self.share.creating = false;
                }
                if let (Ok(share), Some(workspace)) = (result, self.workspace.as_ref()) {
                    let link = Link::load(share, workspace);
                    copy = link.url();
                    // In the open dialog the button itself says so.
                    status = copy.as_ref().filter(|_| !shown).map(|_| LINK_COPIED.to_string());
                    if current {
                        self.share.links.retain(|known| known.share.id != share_id);
                        self.share.links.insert(0, link);
                        self.share.created = Some(share_id.clone());
                        self.share.mark_copied(&share_id);
                    }
                }
            }
            Outcome::Revoked { share_id, result, notes } => {
                if current {
                    self.share.revoking = None;
                }
                if result.is_ok() {
                    let added = self.import_reader_notes(&draft_id, &notes);
                    if current {
                        self.share.links.retain(|link| link.share.id != share_id);
                        if self.share.created.as_deref() == Some(share_id.as_str()) {
                            self.share.created = None;
                        }
                    }
                    status = Some(match added {
                        0 => "Link revoked".to_string(),
                        _ => format!("Link revoked, {}", new_notes(added)),
                    });
                }
            }
            Outcome::Watched { result, complete } => {
                self.share.watching = false;
                if let Ok(found) = result {
                    self.share.read_expired |= complete;
                    if let Some(message) = self.bring_in(found) {
                        let shown = self.share.open;
                        self.report_share(shown, Status::Quiet(message));
                    }
                }
                return None;
            }
        }
        if let Some(error) = error {
            self.report_share(shown, Status::Error(error.into()));
        } else if let Some(status) = status {
            self.report_share(shown, Status::Quiet(status));
        }
        copy
    }

    /// Puts what readers left in the margins, and says where when there is something new.
    fn bring_in(&mut self, found: Vec<(String, Vec<ReaderNote>)>) -> Option<String> {
        let mut added = 0;
        let mut drafts: Vec<String> = Vec::new();
        for (draft_id, notes) in found {
            let count = self.import_reader_notes(&draft_id, &notes);
            added += count;
            if count > 0 && !drafts.contains(&draft_id) {
                drafts.push(draft_id);
            }
        }
        let [draft_id] = drafts.as_slice() else {
            return (added > 0).then(|| format!("{added} new notes from your readers"));
        };
        let index = self.notes.iter().position(|note| &note.draft_id == draft_id)?;
        if self.screen == Screen::Editor && index == self.active {
            return Some(new_notes(added));
        }
        let title = crate::model::note_title_label(&self.notes[index].title.text);
        let notes = if added == 1 { "1 new note" } else { &format!("{added} new notes") };
        Some(format!("{notes} on “{title}”"))
    }

    fn report_share(&mut self, shown: bool, status: Status) {
        match status {
            status if shown => self.share.status = Some(status),
            Status::Quiet(message) => self.set_notice(message),
            Status::Error(message) => self.set_error_notice(message),
        }
    }

    /// Adds the notes this draft doesn't have yet to its margin, and says how many.
    fn import_reader_notes(&mut self, draft_id: &str, notes: &[ReaderNote]) -> usize {
        let Some(workspace) = self.workspace.as_ref() else { return 0 };
        let Some(note) = self.notes.iter_mut().find(|note| note.draft_id == draft_id) else { return 0 };
        let body = note.body.text.clone();
        // The database too: another window may have archived or brought in some of them.
        let (Ok(active), Ok(archived)) =
            (workspace.user_comments(draft_id, &body), workspace.archived_user_comments(draft_id, &body))
        else {
            return 0;
        };
        let mut known: Vec<Uuid> = note
            .private_comments
            .iter()
            .chain(&note.archived_comments)
            .chain(&active)
            .chain(&archived)
            .map(|comment| comment.id)
            .collect();
        let mut added = Vec::new();
        for comment in notes.iter().filter_map(|note| note.margin_comment(draft_id, &body)) {
            if !known.contains(&comment.id) {
                known.push(comment.id);
                added.push(comment);
            }
        }
        if added.is_empty() {
            return 0;
        }
        if let Err(error) = workspace.save_user_comments(&added, &body) {
            eprintln!("Matilde: could not save reader notes: {error}");
            return 0;
        }
        let count = added.len();
        note.private_comments.extend(added);
        self.post_change(Change::Note(draft_id.to_string()));
        count
    }
}

fn new_notes(count: usize) -> String {
    match count {
        1 => "1 new note in the margin".into(),
        _ => format!("{count} new notes in the margin"),
    }
}

// MARK: - Dialog

pub fn modal(s: &State, p: Paper, dark: bool) -> El {
    let share = &s.share;
    let close = |s: &mut State| s.share.dismiss();
    if !s.sync.signed_in {
        return ui::Dialog::new("share", TITLE)
            .subtitle(SIGNED_OUT)
            .footer(
                None,
                vec![
                    ui::ghost_button("Not now", p, |s, _tx| s.share.dismiss()),
                    ui::primary_button("Open Sync…", true, p, |s, _tx| {
                        s.share.open = false;
                        s.sync.open();
                    }),
                ],
            )
            .build(p, dark, close);
    }
    if share.confirm_revoke.is_some() {
        return ui::Dialog::new("share", REVOKE_TITLE)
            .subtitle(REVOKE_COPY)
            .footer(
                None,
                vec![
                    ui::ghost_button("Cancel", p, |s, _tx| s.share.dismiss()),
                    ui::primary_button("Revoke Link", true, p, |s, _tx| s.revoke_share()),
                ],
            )
            .build(p, dark, close);
    }

    let now = now_seconds();
    // One link per note. Notes shared before that rule may still have a few, each to be revoked.
    let active: Vec<&Link> = share.links.iter().filter(|link| !link.expired(now)).collect();
    let dialog = ui::Dialog::new("share", TITLE);
    let dialog = if active.is_empty() {
        let titles = Expiry::ALL.map(Expiry::title);
        let selected = Expiry::ALL.iter().position(|expiry| *expiry == share.expiry).unwrap_or(0);
        let create = row()
            .w_full()
            .center_y()
            .gap(ui::SPACE_MD)
            .child(el().grow(1.0).min_w(0.0).child(ui::segmented_control(&titles, selected, p, |s, index| {
                s.share.expiry = Expiry::ALL[index];
            })))
            .child(ui::primary_button(
                if share.creating { "Creating…" } else { "Create Link" },
                !share.creating && !share.loading,
                p,
                |s, _tx| s.create_share(),
            ));
        dialog.section(col().w_full().gap(6.0).child(ui::field_label("Link expires after", p)).child(create))
    } else {
        let mut links = col().key("share-links").w_full();
        for (index, link) in active.into_iter().enumerate() {
            if index > 0 {
                links = links.child(el().w_full().h(1.0).my(ui::SPACE_MD).fill(p.hairline));
            }
            links = links.child(link_row(share, link, now, p));
        }
        dialog.section(links.scroll(ScrollSpec::default()).max_h(230.0))
    };

    let (error, quiet) = match &share.status {
        Some(Status::Error(message)) => (Some(message.as_str()), None),
        Some(Status::Quiet(message)) => (None, Some(message.as_str())),
        None => (None, None),
    };
    let mut dialog = dialog.error(error);
    // Said once and quietly: a friend would read the placeholders too.
    let open = s.notes.get(s.active).and_then(|note| crate::gaps::reminder(&note.body.text));
    if let Some(message) = quiet.or(open.as_deref()) {
        let status = text(message.to_string()).font(ui::modal_subtitle_font()).color(p.muted);
        dialog = dialog.footer(Some(status), vec![]);
    }
    dialog.build(p, dark, close)
}

fn link_row(share: &ShareState, link: &Link, now: f64, p: Paper) -> El {
    let id = link.share.id.clone();
    let detail = if link.key.is_some() { created_text(link) } else { "Made on another device".into() };
    let mut line = row()
        .key(format!("share-link-{id}"))
        .w_full()
        .center_y()
        .gap(ui::SPACE_XS)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(expiry_text(link, now)).font(ui_font(13.0, 500.0)).color(p.ink))
                .child(ui::caption(&detail, p)),
        );
    let label = if share.revoking.as_deref() == Some(id.as_str()) { "Revoking…" } else { "Revoke" };
    let revoke = id.clone();
    line = line.child(ui::ghost_button(label, p, move |s, _tx| {
        if s.share.revoking.is_none() {
            s.share.confirm_revoke = Some(revoke.clone());
        }
    }));
    if link.key.is_some() {
        let label = if share.just_copied(&id) { "Copied" } else { "Copy Link" };
        line = line.child(ui::primary_button(label, true, p, move |s, tx| s.copy_share(&id, tx)));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::settings::{load_settings, save_settings};
    use std::fs;
    use std::io::{BufRead, BufReader, Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::Path;
    use tempfile::{TempDir, tempdir};

    // The vectors in MarginLinkTests.swift and the web reader's reader.test.ts.
    const KEY: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA";
    const SHARE: &str = "EBESExQVFhcYGRobHB0eHw";
    const COMMENT_KEY: &str = "5af2f801cf14c6819c5a414ca5ebb9ce36153978c917c8f7369cf56b0ce3216a";
    const SNAPSHOT_JSON: &str = r#"{"body":"A line — with ünicode / and **bold**.","createdAt":1766966400000,"goal":"A quiet test","title":"Test Note","version":1}"#;
    const SNAPSHOT_ENVELOPE: &str = "AaChoqOkpaanqKmqq8LzXwmZzHg-XU-CB5jrRaS1VyQ5LwEU7AeYaZM7LbdRVPG26I681BQHXKL2ylJkDTeUXOav6Zu0PIHnsbYUPVmbdJXdmB14weqgdsQu-JywrPM0cVq3cge8m6NOx7Mw0nD8Ln81iCzFwat0VCcDj7LBnDYDtPLw87KEOsWDKFz3wLw7Wkr-ollvW4TNRahE-yCs3w";
    const COMMENT_ID: &str = "3f1d2c4a-5b6e-4a7c-8d9e-0f1a2b3c4d5e";
    const COMMENT_ENVELOPE: &str = "AaChoqOkpaanqKmqqxNMnKJxE0D07ZTmnHGf8IavWfcqMy4_zjOZuQj9rHfurjjk8-JCnmeK5Vh8_CSLOthE_dfQhjvBYNw1LQQtm4qnntoikghst-blv9i-sZdQJ_s6GdkY3NA8HEuu4cmGTP698NEo45qrfJVZkNqfVbvtopaVKki_En1dtqt99Q-_q8Y_rLqaFbQQXUKMGLj7HMeD4tGdh3QIwG1DT4DyCV8BFp6HFhqKuZ6_kw";

    fn nonce() -> Vec<u8> {
        (0xa0..0xac).collect()
    }

    fn reader_note(id: &str, quote: &str, prefix: &str, suffix: &str) -> ReaderNote {
        ReaderNote {
            author: "  Anna ".into(),
            body: "Lovely.".into(),
            created_at: 1_766_966_500_000,
            id: id.into(),
            prefix: prefix.into(),
            quote: quote.into(),
            suffix: suffix.into(),
        }
    }

    pub(super) fn seal_note(note: &ReaderNote, share_id: &str, key: &LinkKey) -> String {
        let json = serde_json::to_vec(note).unwrap();
        seal_envelope(&json, &key.for_comments(), &random_bytes(NONCE_SIZE), &comment_aad(share_id, &note.id)).unwrap()
    }

    #[test]
    fn matches_the_vectors_shared_with_the_mac_app_and_the_reader() {
        let key = LinkKey::parse(KEY).unwrap();
        assert_eq!(key.encoded(), KEY);
        assert!(LinkKey::parse("short").is_none());
        assert!(!format!("{key:?}").contains(KEY));
        assert_eq!(link_url(SHARE, &key), format!("https://matilde.page/r/{SHARE}#k={KEY}"));
        assert_eq!(new_share_id().len(), 22);

        let snapshot = Snapshot {
            body: "A line — with ünicode / and **bold**.".into(),
            created_at: 1_766_966_400_000,
            goal: Some("A quiet test".into()),
            title: "Test Note".into(),
            version: 1,
        };
        assert_eq!(serde_json::to_string(&snapshot).unwrap(), SNAPSHOT_JSON);
        assert_eq!(seal_snapshot(&snapshot, SHARE, &key, &nonce()).unwrap(), SNAPSHOT_ENVELOPE);
        let bare = Snapshot { goal: None, ..snapshot };
        assert!(!serde_json::to_string(&bare).unwrap().contains("goal"));

        let hex: String = key.for_comments().iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, COMMENT_KEY);
        let note = open_reader_note(COMMENT_ENVELOPE, SHARE, COMMENT_ID, &key).unwrap();
        assert_eq!((note.author.as_str(), note.body.as_str(), note.quote.as_str()), ("Anna", "Lovely.", "bold"));
    }

    #[test]
    fn notes_for_another_link_or_altered_ones_do_not_open() {
        let key = LinkKey::parse(KEY).unwrap();
        assert!(open_reader_note(COMMENT_ENVELOPE, &new_share_id(), COMMENT_ID, &key).is_err());
        assert!(open_reader_note(COMMENT_ENVELOPE, SHARE, &Uuid::new_v4().to_string(), &key).is_err());
        assert!(open_reader_note(COMMENT_ENVELOPE, SHARE, COMMENT_ID, &LinkKey::generate()).is_err());
        let altered = COMMENT_ENVELOPE.replace("Lqa", "Lqb");
        assert_ne!(altered, COMMENT_ENVELOPE);
        assert!(open_reader_note(&altered, SHARE, COMMENT_ID, &key).is_err());
        assert!(open_reader_note("AQ", SHARE, COMMENT_ID, &key).is_err());
    }

    /// Answers one request per connection and passes on "METHOD path" with the body.
    fn server(answers: Vec<(u16, String)>) -> (String, Receiver<(String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, requests) = channel();
        thread::spawn(move || {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if header.trim().is_empty() {
                        break;
                    }
                }
                let mut sent = vec![0; length];
                reader.read_exact(&mut sent).unwrap();
                let _ = sender.send((
                    line.trim().trim_end_matches(" HTTP/1.1").to_string(),
                    String::from_utf8(sent).unwrap(),
                ));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://{address}"), requests)
    }

    fn sign_in(path: &Path, server: &str) {
        let path = path.to_path_buf();
        let mut settings = load_settings(&path);
        settings.server_url = server.into();
        settings.user_id = Some("6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5".into());
        settings.access_token = Some("access".into());
        settings.refresh_token = Some("refresh".into());
        settings.access_expires_at = Some(now_seconds() as i64 + 3600);
        save_settings(&path, &settings).unwrap();
    }

    fn state(server: &str, body: &str) -> (TempDir, State) {
        let folder = tempdir().unwrap();
        let root = folder.path().join("notes");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("Letter.md"), body).unwrap();
        fs::write(root.join("Other.md"), "other").unwrap();
        let workspace = Workspace::open(&root, &folder.path().join("store")).unwrap();
        let mut state = State::loaded(workspace).unwrap();
        state.window = format!("share-{}", Uuid::new_v4());
        let settings = folder.path().join("sync.json");
        if !server.is_empty() {
            sign_in(&settings, server);
        }
        state.sync.settings_path = settings;
        state.sync.refresh_account();
        open_titled(&mut state, "Letter");
        (folder, state)
    }

    fn open_titled(state: &mut State, title: &str) {
        let index = state.notes.iter().position(|note| note.title.text == title).unwrap();
        state.open_note(index);
        assert_eq!(state.screen, Screen::Editor);
    }

    /// Wait for the next finished request and take it in; returns what went on the clipboard.
    fn settle(state: &mut State) -> Option<String> {
        let reply = state
            .share
            .replies
            .as_ref()
            .unwrap()
            .1
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        state.take_share_reply(reply)
    }

    fn quiet(message: &str) -> Option<Status> {
        Some(Status::Quiet(message.into()))
    }

    fn share_json(id: &str, draft_id: &str) -> String {
        format!(r#"{{"id":"{id}","draftId":"{draft_id}","expiresAt":null,"createdAt":1766966400000,"revokedAt":null,"expired":false}}"#)
    }

    #[test]
    fn a_link_is_created_watched_and_revoked() {
        let body = "Grüße 🌿 aus Berlin. A long sentence follows it here. After words continue.";
        let key = LinkKey::parse(KEY).unwrap();
        let first = reader_note(&Uuid::new_v4().to_string(), "A long sentence", "aus Berlin. ", " follows it here.");
        let gone = reader_note(&Uuid::new_v4().to_string(), "never written", "x", "y");
        let late = reader_note(&Uuid::new_v4().to_string(), "After words", "here. ", " continue.");
        let rows = |notes: &[&ReaderNote]| {
            let rows: Vec<String> = notes
                .iter()
                .map(|note| format!(r#"{{"id":"{}","ciphertext":"{}","createdAt":1}}"#, note.id, seal_note(note, SHARE, &key)))
                .collect();
            format!(r#"{{"comments":[{}]}}"#, rows.join(","))
        };
        let broken = format!(r#"{{"comments":[{{"id":"{COMMENT_ID}","ciphertext":"AAAA","createdAt":1}}]}}"#);
        let (_folder, mut state) = state("", body);
        let draft_id = state.notes[state.active].draft_id.clone();
        let list = format!(
            r#"{{"shares":[{},{}]}}"#,
            share_json("BBBBBBBBBBBBBBBBBBBBBB", &draft_id),
            share_json(SHARE, &draft_id)
        );
        let (address, requests) = server(vec![
            (200, format!(r#"{{"shares":[{}]}}"#, share_json(SHARE, &draft_id))),
            (201, share_json("AAAAAAAAAAAAAAAAAAAAAA", &draft_id)),
            (200, list.clone()),
            (200, rows(&[&first, &gone])),
            (200, list.clone()),
            (200, rows(&[&first, &gone])),
            (200, list),
            (200, broken),
            (200, r#"{"ok":true}"#.into()),
            (200, rows(&[&first, &late])),
        ]);
        sign_in(&state.sync.settings_path, &address);
        state.sync.refresh_account();
        state.workspace.as_ref().unwrap().set_state(&key_state(SHARE), KEY).unwrap();

        state.share.watching = true;
        state.open_share();
        state.share.watching = false;
        assert!(state.share.open && state.share.loading);
        assert_eq!(settle(&mut state), None);
        assert_eq!(requests.recv().unwrap().0, format!("GET /shares?draftId={draft_id}"));
        assert_eq!(state.share.links[0].url().unwrap(), format!("https://matilde.page/r/{SHARE}#k={KEY}"));

        // The note has its one link already.
        state.create_share();
        assert!(!state.share.creating);
        let shared = std::mem::take(&mut state.share.links);

        state.create_share();
        let url = settle(&mut state);
        let (line, sent) = requests.recv().unwrap();
        assert_eq!(line, "POST /shares");
        let sent: serde_json::Value = serde_json::from_str(&sent).unwrap();
        let made = sent["id"].as_str().unwrap();
        assert!(sent["expiresAt"].as_i64().unwrap() > now_seconds() as i64 * 1000 + 6 * 86_400_000);
        assert!(!sent.to_string().contains("Berlin"));
        // The key was saved for the id that was sent, and opens exactly this note.
        let saved = state.workspace.as_ref().unwrap().state(&key_state(made)).unwrap().unwrap();
        let json = open_envelope(
            sent["ciphertext"].as_str().unwrap(),
            &LinkKey::parse(&saved).unwrap().0,
            &snapshot_aad(made),
        )
        .unwrap();
        let snapshot: Snapshot = serde_json::from_slice(&json).unwrap();
        assert_eq!((snapshot.title.as_str(), snapshot.body.as_str(), snapshot.goal), ("Letter", body, None));
        // The scripted server answered with another id, which has no key here.
        assert_eq!(url, None);
        state.share.links = shared;

        // Every link is asked for in one go; the one without a key here is left alone.
        state.watch_for_reader_notes();
        settle(&mut state);
        assert_eq!(requests.recv().unwrap().0, "GET /shares");
        assert_eq!(requests.recv().unwrap().0, format!("GET /shares/{SHARE}/comments"));
        assert!(state.share.read_expired && !state.share.watching);
        assert_eq!(state.share.status, quiet("2 new notes in the margin"));
        let comments = &state.notes[state.active].private_comments;
        assert_eq!(comments.len(), 2);
        let anchored = comments.iter().find(|comment| comment.attached()).unwrap();
        assert_eq!(&body[anchored.anchor.range()], "A long sentence");
        assert_eq!(anchored.author.as_deref(), Some("Anna"));
        assert_eq!(anchored.created, 1_766_966_500.0);
        let detached = comments.iter().find(|comment| !comment.attached()).unwrap();
        assert_eq!(detached.anchor.quote, "never written");

        // Archived or detached, a note is brought in once.
        let anchored = anchored.id;
        state.workspace.as_ref().unwrap().archive_user_comment(&anchored).unwrap();
        state.notes[0].private_comments.clear();
        state.share.status = None;
        let kept = state.notes[state.active].private_comments.len();
        for _ in 0..2 {
            state.watch_for_reader_notes();
            settle(&mut state);
            assert_eq!(state.share.status, None);
            assert_eq!(state.notes[state.active].private_comments.len(), kept);
        }

        // Revoking asks first, and brings in what was left since the last check.
        state.share.confirm_revoke = Some(SHARE.into());
        state.share.dismiss();
        assert!(state.share.open && state.share.confirm_revoke.is_none());
        state.share.confirm_revoke = Some(SHARE.into());
        state.revoke_share();
        settle(&mut state);
        assert_eq!(state.share.status, quiet("Link revoked, 1 new note in the margin"));
        assert!(state.share.links.is_empty());
        assert!(requests.iter().any(|(line, _)| line == format!("DELETE /shares/{SHARE}")));
    }

    #[test]
    fn answers_reach_the_note_they_were_for() {
        let key = LinkKey::parse(KEY).unwrap();
        let note = reader_note(&Uuid::new_v4().to_string(), "letter", "The ", " itself");
        let (_folder, mut state) = state("http://127.0.0.1:9", "The letter itself");
        let letter = state.notes[state.active].draft_id.clone();
        state.open_share();
        state.share.dismiss();
        open_titled(&mut state, "Other");
        let watched = |notes| Reply {
            draft_id: String::new(),
            outcome: Outcome::Watched { result: Ok(vec![(letter.clone(), notes)]), complete: true },
        };
        assert_eq!(state.take_share_reply(watched(vec![note])), None);
        let find = |state: &State, id: &str| state.notes.iter().position(|note| note.draft_id == id).unwrap();
        assert_eq!(state.notes[find(&state, &letter)].private_comments.len(), 1);
        assert!(state.notes[state.active].private_comments.is_empty());
        assert_eq!(state.notice.as_ref().unwrap().message, "1 new note on “Letter”");

        // A link that is ready after its dialog closed still lands on the clipboard.
        state.workspace.as_ref().unwrap().set_state(&key_state(SHARE), KEY).unwrap();
        let share: Share = serde_json::from_str(&share_json(SHARE, &letter)).unwrap();
        let reply = Reply { draft_id: letter, outcome: Outcome::Created { share_id: SHARE.into(), result: Ok(share) } };
        assert_eq!(state.take_share_reply(reply), Some(link_url(SHARE, &key)));
        assert_eq!(state.notice.as_ref().unwrap().message, LINK_COPIED);
    }

    #[test]
    fn problems_are_explained() {
        let (address, _requests) = server(vec![
            (200, r#"{"shares":[]}"#.into()),
            (429, r#"{"error":{"code":"too_many_shares"}}"#.into()),
            (401, r#"{"error":{"code":"session_revoked"}}"#.into()),
        ]);
        let (_folder, mut state) = state(&address, "text");
        state.open_share();
        settle(&mut state);
        state.create_share();
        settle(&mut state);
        assert!(matches!(&state.share.status, Some(Status::Error(message)) if message.contains("a lot of links")));
        assert!(state.share.links.is_empty() && state.share.created.is_none());
        state.create_share();
        assert_eq!(settle(&mut state), None);
        assert!(!state.sync.signed_in, "the dialog asks to sign in again");
        assert_eq!(describe(&SyncError::Transport("x".into())), "You’re offline. Check your connection and try again.");
    }

    #[test]
    fn sharing_needs_an_open_note_and_an_account() {
        let (_folder, mut state) = state("", "text");
        assert!(!state.sync.signed_in);
        state.open_share();
        assert!(state.share.open && !state.share.loading && state.share.replies.is_none());
        state.share.dismiss();
        state.go_home();
        state.open_share();
        assert!(!state.share.open);
    }

    #[test]
    fn nothing_is_asked_without_a_link_and_failures_stay_quiet() {
        let (_folder, mut state) = state("http://127.0.0.1:9", "text");
        state.watch_for_reader_notes();
        assert!(!state.share.watching && state.share.replies.is_none());
        state.workspace.as_ref().unwrap().set_state(&key_state(SHARE), KEY).unwrap();
        state.watch_for_reader_notes();
        assert!(state.share.watching);
        settle(&mut state);
        assert!(!state.share.watching && !state.share.read_expired);
        assert!(state.share.status.is_none() && state.notice.is_none());
    }

    #[test]
    fn expiry_reads_naturally() {
        let link = |expires_at: Option<i64>| Link {
            share: Share { id: SHARE.into(), draft_id: String::new(), expires_at, created_at: 0, expired: false },
            key: None,
        };
        let hour = 3_600_000;
        let text = |expires_at| expiry_text(&link(expires_at), 0.0);
        assert_eq!(text(None), "Never expires");
        assert_eq!(text(Some(7 * 24 * hour - 5_000)), "Expires in 7 days");
        assert_eq!(text(Some(24 * hour)), "Expires in 24 hours");
        assert_eq!(text(Some(hour)), "Expires in 1 hour");
        assert_eq!(text(Some(60_000)), "Expires in less than an hour");
        assert_eq!(text(Some(0)), "Expired");
    }

    /// A reader's side of a link, for the live test: open it and leave a note.
    pub(crate) fn read_and_reply(server: &str, url: &str, quote: &str) -> String {
        let (id, key) = url.strip_prefix(READER_BASE).unwrap().split_once("#k=").unwrap();
        let key = LinkKey::parse(key).unwrap();
        let opened: serde_json::Value = serde_json::from_str(
            &ureq::get(&format!("{server}/public/shares/{id}")).call().unwrap().into_string().unwrap(),
        )
        .unwrap();
        let json = open_envelope(opened["ciphertext"].as_str().unwrap(), &key.0, &snapshot_aad(id)).unwrap();
        let snapshot: Snapshot = serde_json::from_slice(&json).unwrap();
        let start = snapshot.body.find(quote).unwrap();
        let (quote, prefix, suffix) = crate::comments::context_of(start..start + quote.len(), &snapshot.body);
        let note = reader_note(&Uuid::new_v4().to_string(), &quote, &prefix, &suffix);
        let body = serde_json::json!({ "id": note.id, "ciphertext": seal_note(&note, id, &key) });
        ureq::post(&format!("{server}/public/shares/{id}/comments"))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string())
            .unwrap();
        snapshot.body
    }

    #[test]
    #[ignore = "needs a local sync server"]
    fn live_a_reader_answers_through_a_link() {
        let server = crate::sync::live_tests::SERVER;
        let (folder, mut state) = state("", "Grüße 🌿. The letter itself, and more.");
        state.sync.settings_path = crate::sync::live_tests::signed_in_settings(folder.path());
        state.sync.refresh_account();
        state.open_share();
        settle(&mut state);
        assert_eq!(state.share.status, None);
        state.create_share();
        let url = settle(&mut state).expect("a link");
        assert_eq!(state.share.status, quiet(LINK_COPIED));
        assert!(read_and_reply(server, &url, "The letter").starts_with("Grüße"));
        state.watch_for_reader_notes();
        settle(&mut state);
        assert_eq!(state.share.status, quiet("1 new note in the margin"));
        let note = &state.notes[state.active];
        assert_eq!(&note.body.text[note.private_comments[0].anchor.range()], "The letter");

        read_and_reply(server, &url, "and more");
        state.share.confirm_revoke = Some(state.share.links[0].share.id.clone());
        state.revoke_share();
        settle(&mut state);
        assert_eq!(state.share.status, quiet("Link revoked, 1 new note in the margin"));
        let id = url.strip_prefix(READER_BASE).unwrap().split('#').next().unwrap();
        assert!(ureq::get(&format!("{server}/public/shares/{id}")).call().is_err(), "the link is gone");
        state.share.watching = true;
        state.open_share();
        settle(&mut state);
        assert!(state.share.links.is_empty());
    }
}
