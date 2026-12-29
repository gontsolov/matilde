//! Two devices syncing through a real server, not a fake. Needs a local one:
//!
//!   cd server && pnpm exec wrangler dev | tee /tmp/rune-sync-dev.log
//!   MATILDE_LIVE_LOG=/tmp/rune-sync-dev.log cargo test live_ -- --ignored
//!
//! Sign-in codes are read from the server's log. Everything else is thrown away.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tempfile::{TempDir, tempdir};
use uuid::Uuid;

use crate::assist::{ReviewComment, ReviewInput, ReviewMessage, ReviewSuggestion, WritingReview};
use crate::comments::{CommentAnchor, UserComment, context_of};
use crate::sync::crypto::SyncRecoveryKey;
use crate::sync::engine::{SyncEngine, SyncReport};
use crate::sync::https::HttpSyncTransport;
use crate::sync::store::WorkspaceSyncStore;
use crate::sync::ui::{VerifyOutcome, run_recover, run_sync, run_verify};
use crate::workspace::{Draft, Workspace};

pub(crate) const SERVER: &str = "http://localhost:8787/v1";

struct Device {
    folder: TempDir,
}

impl Device {
    fn new() -> Self {
        let device = Self { folder: tempdir().unwrap() };
        fs::create_dir_all(device.root()).unwrap();
        fs::write(device.settings(), format!("{{\"serverUrl\":\"{SERVER}\"}}")).unwrap();
        device
    }

    fn root(&self) -> PathBuf {
        self.folder.path().join("notes")
    }
    fn store(&self) -> PathBuf {
        self.folder.path().join("store")
    }
    fn trash(&self) -> PathBuf {
        self.folder.path().join("trash")
    }
    fn settings(&self) -> PathBuf {
        self.folder.path().join("sync.json")
    }

    fn workspace(&self) -> Workspace {
        Workspace::open(&self.root(), &self.store()).unwrap()
    }

    fn sign_in(&self, email: &str) -> VerifyOutcome {
        let log = PathBuf::from(std::env::var("MATILDE_LIVE_LOG").expect("MATILDE_LIVE_LOG"));
        let sent_before = codes(&log, email).len();
        HttpSyncTransport::new(self.settings()).email_start(email).unwrap();
        for _ in 0..50 {
            let codes = codes(&log, email);
            if codes.len() > sent_before {
                return run_verify(self.settings(), email.to_string(), codes.last().unwrap().clone()).unwrap();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("no sign-in code in the server log");
    }

    /// The app's own sync, except that deleted notes go to a throwaway Trash.
    fn sync(&self) -> SyncReport {
        let transport = HttpSyncTransport::new(self.settings());
        let device = transport.settings_snapshot().device_id;
        let mut store = WorkspaceSyncStore::open(&self.root(), &self.store(), &device, "this device").unwrap();
        store.trash_override = Some(self.trash());
        SyncEngine::new(&transport, &mut store, transport.stored_ring().unwrap()).sync().unwrap()
    }

    fn note(&self, path: &str) -> Draft {
        self.workspace().draft_with_path(path).unwrap().unwrap_or_else(|| panic!("no note at {path}"))
    }

    fn text(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }
}

/// Settings of a new account, for the live tests of features that use the sync session.
pub(crate) fn signed_in_settings(folder: &Path) -> PathBuf {
    let device = Device::new();
    device.sign_in(&format!("live-{}@example.com", Uuid::new_v4().simple()));
    let path = folder.join("sync.json");
    fs::copy(device.settings(), &path).unwrap();
    path
}

fn codes(log: &Path, email: &str) -> Vec<String> {
    let text = fs::read_to_string(log).unwrap_or_default();
    text.split("[dev mail] to=")
        .skip(1)
        .filter(|mail| mail.starts_with(&format!("{email} ")))
        .filter_map(|mail| {
            mail.split(|character: char| !character.is_ascii_digit())
                .find(|digits| digits.len() == 6)
                .map(str::to_string)
        })
        .collect()
}

fn anchor(text: &str, quote: &str) -> CommentAnchor {
    let start = text.find(quote).unwrap();
    let (quote, prefix, suffix) = context_of(start..start + quote.len(), text);
    CommentAnchor { location: start, length: quote.len(), quote, prefix, suffix }
}

#[test]
#[ignore = "needs a local sync server"]
fn live_two_devices_share_everything() {
    let email = format!("live-{}@example.com", Uuid::new_v4().simple());
    let (a, b) = (Device::new(), Device::new());

    // The first device makes the key.
    let VerifyOutcome::CreatedKey(words) = a.sign_in(&email) else { panic!("expected a new key") };
    assert_eq!(words.len(), 12);
    let body = "Größe — an “early” 🎉 morning in Berlin.";
    let workspace = a.workspace();
    workspace.create_folder("Essays", "").unwrap();
    let note = workspace.create("Berlin", "Essays", "Love letter", body).unwrap();
    workspace.create("Shopping", "", "", "Milk").unwrap();
    let mut comment = UserComment::new(&note.id, anchor(body, "morning"));
    comment.text = "Which one?".into();
    workspace.save_user_comments(&[comment.clone()], body).unwrap();
    let mut thread = ReviewComment::new(
        ReviewSuggestion { quote: "Berlin".into(), prefix: "in ".into(), suffix: ".".into(), explanation: "Say more".into(), replacement: None },
        body.find("Berlin").unwrap(),
        6,
    );
    thread.unread = Some(true);
    thread.messages = Some(vec![ReviewMessage::new("user", "Why?"), ReviewMessage::new("assistant", "It carries the piece.")]);
    let input = ReviewInput { title: "Berlin".into(), goal: "Love letter".into(), body: body.into() };
    let review = WritingReview {
        id: Uuid::new_v4(),
        draft_id: note.id.clone(),
        created: 1_795_000_000.25,
        model: "test".into(),
        revision: WritingReview::revision(&input),
        stale: false,
        comments: vec![thread],
        source: Some(input),
    };
    workspace.save_review(&review, body).unwrap();
    workspace.save_stash(&note.family, "a cut line", "").unwrap();
    fs::create_dir_all(a.root().join("Essays/.assets")).unwrap();
    let image: Vec<u8> = (0..200_000u32).map(|index| (index % 251) as u8).collect();
    fs::write(a.root().join("Essays/.assets/photo.png"), &image).unwrap();
    drop(workspace);
    run_sync(a.settings(), a.root(), a.store()).unwrap();

    // The second needs the 12 words; wrong ones don't open anything.
    assert!(matches!(b.sign_in(&email), VerifyOutcome::NeedsPhrase(_)));
    assert!(run_recover(b.settings(), SyncRecoveryKey::generate()).is_err());
    run_recover(b.settings(), SyncRecoveryKey::parse(&words.join(" ")).unwrap()).unwrap();
    run_sync(b.settings(), b.root(), b.store()).unwrap();

    let there = b.note("Essays/Berlin.md");
    assert_eq!((there.id.as_str(), there.goal.as_str()), (note.id.as_str(), "Love letter"));
    assert_eq!(b.text("Essays/Berlin.md"), body);
    assert_eq!(b.text("Shopping.md"), "Milk");
    let workspace = b.workspace();
    let comments = workspace.user_comments(&note.id, body).unwrap();
    assert_eq!((comments.len(), comments[0].id, comments[0].text.as_str()), (1, comment.id, "Which one?"));
    assert_eq!(&body[comments[0].anchor.range()], "morning");
    let reviews = workspace.review_history(&note.id, body).unwrap();
    let synced = &reviews[0].comments[0];
    assert!(synced.matches(body) && synced.is_unread());
    let said: Vec<&str> = synced.messages.iter().flatten().map(|message| message.text.as_str()).collect();
    assert_eq!(said, ["Why?", "It carries the piece."]);
    assert_eq!(workspace.read_stash(&note.family).unwrap(), "a cut line");
    assert_eq!(fs::read(b.root().join("Essays/.assets/photo.png")).unwrap(), image);
    // Nothing that just arrived is sent back.
    assert_eq!(b.sync().pushed, 0);
    assert_eq!(a.sync().pushed, 0);

    // Edits go back: text, goal, a move and a comment.
    let edited = format!("Dear reader,\n\n{body}");
    workspace.save(&there, &edited).unwrap();
    workspace.goal(&there, "Shorter").unwrap();
    workspace.create_folder("Letters", "").unwrap();
    let moving = workspace.draft(&note.id).unwrap().unwrap();
    workspace.move_drafts_native(&[moving], "Letters").unwrap();
    workspace.archive_user_comment(&comment.id).unwrap();
    drop(workspace);
    b.sync();
    a.sync();
    let back = a.note("Letters/Berlin.md");
    assert_eq!((back.id.as_str(), back.goal.as_str()), (note.id.as_str(), "Shorter"));
    assert_eq!(a.text("Letters/Berlin.md"), edited);
    assert!(!a.root().join("Essays/Berlin.md").exists());
    assert!(a.workspace().user_comments(&note.id, &edited).unwrap().is_empty());
    assert_eq!(a.workspace().archived_user_comments(&note.id, &edited).unwrap().len(), 1);

    // Both edit the same note while apart: neither version is lost.
    a.workspace().save(&a.note("Shopping.md"), "Milk and bread").unwrap();
    b.workspace().save(&b.note("Shopping.md"), "Milk and wine").unwrap();
    a.sync();
    b.sync();
    a.sync();
    for device in [&a, &b] {
        let texts: Vec<String> = device
            .workspace()
            .all_drafts()
            .unwrap()
            .iter()
            .filter(|draft| draft.path.starts_with("Shopping"))
            .map(|draft| device.text(&draft.path))
            .collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts.contains(&"Milk and bread".to_string()) && texts.contains(&"Milk and wine".to_string()));
    }

    // Deleting on one device moves the file to the Trash on the other.
    let gone = a.note("Letters/Berlin.md");
    a.workspace()
        .trash(&gone, |path| {
            fs::remove_file(path)?;
            Ok(())
        })
        .unwrap();
    a.sync();
    b.sync();
    assert!(!b.root().join("Letters/Berlin.md").exists());
    assert_eq!(fs::read_dir(b.trash()).unwrap().count(), 1);

    // Signing out keeps the notes and forgets the account.
    HttpSyncTransport::new(b.settings()).logout();
    assert!(run_sync(b.settings(), b.root(), b.store()).is_err());
    assert!(b.root().join("Shopping.md").exists());
    let kept = fs::read_to_string(b.settings()).unwrap();
    assert!(!kept.contains("refreshToken\":\"") && !kept.contains("\"key\""), "secrets left behind");
}

/// The Mac app's own storage code and this app taking turns on one folder and database.
/// `MATILDE_KIT_CHECK` is a small tool built on MatildeKit with `seed`, `track` and `show`.
#[test]
#[ignore = "needs a tool built from MatildeKit"]
fn live_takes_turns_with_the_mac_app() {
    let kit = std::env::var("MATILDE_KIT_CHECK").expect("MATILDE_KIT_CHECK");
    let device = Device::new();
    let mac = |command: &str| -> String {
        let output = std::process::Command::new(&kit).arg(command).arg(device.root()).arg(device.store()).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let here = || {
        let workspace = device.workspace();
        let result = workspace.track_sync_changes("0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6", crate::sync::ledger::now_ms()).unwrap();
        (result.updated, result.tombstoned)
    };
    mac("seed");
    // Nothing the Mac app wrote looks changed or deleted here, and the other way round.
    assert_eq!(here(), (0, 0));
    assert_eq!(mac("track"), "track 0 0\n");

    // Both apps find the same words, and editing here doesn't make a second copy.
    let note = device.note("Shared.md");
    let body = device.text("Shared.md");
    let workspace = device.workspace();
    let mut comments = workspace.user_comments(&note.id, &body).unwrap();
    assert_eq!(&body[comments[0].anchor.range()], "morning");
    comments[0].text = "edited here".into();
    workspace.save_user_comments(&comments, &body).unwrap();
    let mut reviews = workspace.review_history(&note.id, &body).unwrap();
    assert!(reviews[0].comments[0].matches(&body));
    reviews[0].comments[0].messages.as_mut().unwrap().push(ReviewMessage::new("assistant", "Because."));
    workspace.save_review(&reviews[0], &body).unwrap();
    drop(workspace);
    assert_eq!(mac("show"), "comment edited here morning\nthread Berlin 2\ntrack 2 0\n");
    assert_eq!(here(), (0, 0));

    // Both open and writing at once.
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..15 {
                mac("track");
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let workspace = device.workspace();
        let mut turn = 0;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            turn += 1;
            workspace.save(&note, &format!("{body} {turn}")).unwrap();
            workspace.save_user_comments(&comments, &body).unwrap();
            here();
        }
    });
    here();
    assert_eq!(mac("track"), "track 0 0\n");
}
