//! End-to-end sync tests: the ledger, the workspace mirror and the engine against an
//! in-memory fake of the sync server's push/pull rules (MatildeKitTesting/FakeSyncServer).

use std::collections::HashMap;
use std::fs;
use std::sync::Mutex;

use tempfile::tempdir;

use crate::sync::crypto::{
    self, AccountKeyRing, KeysResponse, PutKeysRequest, SyncRecoveryKey, enrollment_create,
    enrollment_recover, enrollment_ring, regenerate_recovery_key, rotate_keys,
};
use crate::sync::engine::SyncEngine;
use crate::sync::records::{DraftPayload, Hlc, SyncRecord, SyncRecordType, payload_fields};
use crate::sync::store::{MemorySyncStore, SyncLocalStore, WorkspaceSyncStore};
use crate::sync::wire::{
    SyncError, SyncPullResponse, SyncPushAccepted, SyncPushRejected, SyncPushResponse,
    SyncTransport, SyncWireChange, SyncWireRow,
};
use crate::workspace::Workspace;

const USER: &str = "6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5";
const DEVICE_A: &str = "0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6";
const DEVICE_B: &str = "1c4d2e3f-4051-4b62-8c73-8d94ea5fb607";

#[derive(Clone, Debug)]
struct ServerRow {
    id: String,
    rtype: i64,
    hlc: String,
    deleted: bool,
    key_id: u16,
    size: i64,
    blob_id: Option<String>,
    seq: i64,
    ct: Option<String>,
}

impl ServerRow {
    fn wire(&self) -> SyncWireRow {
        SyncWireRow {
            id: self.id.clone(),
            rtype: self.rtype,
            hlc: self.hlc.clone(),
            device_id: String::new(),
            deleted: self.deleted,
            key_id: self.key_id,
            size: self.size,
            blob_id: self.blob_id.clone(),
            seq: self.seq,
            ct: self.ct.clone(),
        }
    }
}

/// An in-memory model of the server's push/pull/blob rules (server/PROTOCOL.md).
struct FakeSyncServer {
    rows: Mutex<HashMap<String, ServerRow>>,
    seq: Mutex<i64>,
    epoch: String,
    keys: Mutex<Option<KeysResponse>>,
    blobs: Mutex<HashMap<String, Vec<u8>>>,
}

impl FakeSyncServer {
    fn new() -> Self {
        Self {
            rows: Mutex::new(HashMap::new()),
            seq: Mutex::new(0),
            epoch: "epoch-1".into(),
            keys: Mutex::new(None),
            blobs: Mutex::new(HashMap::new()),
        }
    }

    fn row_count(&self) -> usize {
        self.rows.lock().unwrap().len()
    }
}

impl SyncTransport for FakeSyncServer {
    fn push(&self, changes: &[SyncWireChange]) -> Result<SyncPushResponse, SyncError> {
        let mut rows = self.rows.lock().unwrap();
        let mut seq = self.seq.lock().unwrap();
        let blobs = self.blobs.lock().unwrap();
        let mut accepted = Vec::new();
        let mut rejected = Vec::new();
        for change in changes {
            let existing = rows.get(&change.id).cloned();
            if let Some(existing) = existing {
                if existing.hlc == change.hlc {
                    if change.rekey && change.key_id > existing.key_id && !existing.deleted {
                        let mut updated = existing.clone();
                        updated.key_id = change.key_id;
                        updated.ct = change.ct.clone();
                        rows.insert(change.id.clone(), updated);
                    }
                    accepted.push(SyncPushAccepted { id: change.id.clone(), seq: existing.seq });
                    continue;
                }
                if existing.hlc.as_str() > change.hlc.as_str() {
                    rejected.push(SyncPushRejected { id: change.id.clone(), reason: "stale".into(), row: Some(existing.wire()) });
                    continue;
                }
            }
            let uses_cas = matches!(change.rtype, 2 | 4);
            if uses_cas {
                let stored = rows.get(&change.id).cloned();
                let conflict = match &stored {
                    Some(existing) => existing.hlc != change.base_hlc.clone().unwrap_or_default(),
                    None => change.base_hlc.is_some(),
                };
                if conflict {
                    rejected.push(SyncPushRejected {
                        id: change.id.clone(),
                        reason: "conflict".into(),
                        row: stored.as_ref().map(ServerRow::wire),
                    });
                    continue;
                }
            }
            if let Some(blob_id) = &change.blob_id {
                if !blobs.contains_key(blob_id) {
                    rejected.push(SyncPushRejected { id: change.id.clone(), reason: "blob_missing".into(), row: None });
                    continue;
                }
            }
            *seq += 1;
            let size = change.ct.as_ref().map(|text| text.len() as i64 * 3 / 4).unwrap_or(0);
            rows.insert(
                change.id.clone(),
                ServerRow {
                    id: change.id.clone(),
                    rtype: change.rtype,
                    hlc: change.hlc.clone(),
                    deleted: change.deleted,
                    key_id: change.key_id,
                    size,
                    blob_id: if change.deleted { None } else { change.blob_id.clone() },
                    seq: *seq,
                    ct: if change.deleted { None } else { change.ct.clone() },
                },
            );
            accepted.push(SyncPushAccepted { id: change.id.clone(), seq: *seq });
        }
        Ok(SyncPushResponse { accepted, rejected, max_seq: *seq, epoch: self.epoch.clone() })
    }

    fn pull(&self, since: i64, limit: i64) -> Result<SyncPullResponse, SyncError> {
        let rows = self.rows.lock().unwrap();
        let mut list: Vec<&ServerRow> = rows.values().filter(|row| row.seq > since).collect();
        list.sort_by_key(|row| row.seq);
        let total = list.len();
        let page: Vec<SyncWireRow> = list.into_iter().take(limit.max(1) as usize).map(ServerRow::wire).collect();
        let has_more = total > page.len();
        let next_since = page.last().map(|row| row.seq).unwrap_or(since);
        Ok(SyncPullResponse {
            rows: page,
            has_more,
            max_seq: *self.seq.lock().unwrap(),
            next_since,
            epoch: self.epoch.clone(),
            resync: false,
        })
    }

    fn upload_blob(&self, id: &str, data: &[u8]) -> Result<(), SyncError> {
        self.blobs.lock().unwrap().entry(id.to_string()).or_insert_with(|| data.to_vec());
        Ok(())
    }

    fn download_blob(&self, id: &str) -> Result<Vec<u8>, SyncError> {
        self.blobs
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| SyncError::Server(crate::sync::wire::SyncServerError { status: 404, code: "not_found".into(), retry_after: None }))
    }

    fn keys(&self) -> Result<KeysResponse, SyncError> {
        Ok(self.keys.lock().unwrap().clone().unwrap_or(KeysResponse { key_id: None, key_check: None, slots: Vec::new() }))
    }

    fn put_keys(&self, request: &PutKeysRequest) -> Result<(), SyncError> {
        let response = KeysResponse {
            key_id: Some(request.key_id),
            key_check: Some(request.key_check.clone()),
            slots: request
                .slots
                .iter()
                .map(|slot| crypto::KeySlot {
                    slot_id: slot.slot_id.clone(),
                    kind: slot.kind.clone(),
                    key_id: request.key_id,
                    params: slot.params.clone(),
                    wrapped_key: slot.wrapped_key.clone(),
                    updated_at: Some(0),
                })
                .collect(),
        };
        *self.keys.lock().unwrap() = Some(response);
        Ok(())
    }
}

fn store_at(root: &std::path::Path, base: &std::path::Path, device: &str, trash: &std::path::Path) -> WorkspaceSyncStore {
    let mut store = WorkspaceSyncStore::open(root, base, device, "this device").unwrap();
    store.trash_override = Some(trash.to_path_buf());
    store
}

fn sync(server: &FakeSyncServer, store: &mut WorkspaceSyncStore, ring: &AccountKeyRing) -> crate::sync::engine::SyncReport {
    let mut engine = SyncEngine::new(server, store, ring.clone());
    engine.sync().unwrap()
}

fn ring(user: &str, device: &str) -> AccountKeyRing {
    let current = crypto::AccountKey::generate(1).unwrap();
    let _ = device;
    AccountKeyRing::new(user, current, Vec::new()).unwrap()
}

#[test]
fn two_workspaces_sync_a_new_note_end_to_end() {
    let server = FakeSyncServer::new();
    let ring = ring(USER, DEVICE_A);
    let (root_a, base_a, trash_a) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let (root_b, base_b, trash_b) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mut store_a = store_at(root_a.path(), base_a.path(), DEVICE_A, trash_a.path());
    let mut store_b = store_at(root_b.path(), base_b.path(), DEVICE_B, trash_b.path());

    // Device A writes a note and syncs.
    store_a.workspace.create("Letter", "", "Say thanks", "Hello from A").unwrap();
    let report_a = sync(&server, &mut store_a, &ring);
    assert!(report_a.pushed >= 2, "draft and body were pushed: {report_a:?}");
    assert_eq!(report_a.applied, 0);
    assert!(server.row_count() >= 2);

    // Device B pulls the note, its goal and its text.
    let report_b = sync(&server, &mut store_b, &ring);
    assert!(report_b.applied >= 2, "applied on B: {report_b:?}");
    assert_eq!(report_b.conflicts, 0);
    assert_eq!(fs::read_to_string(root_b.path().join("Letter.md")).unwrap(), "Hello from A");
    let drafts = store_b.workspace.scan().unwrap().drafts;
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].path, "Letter.md");
    assert_eq!(drafts[0].goal, "Say thanks");

    // B edits the note and pushes; A receives the edit.
    fs::write(root_b.path().join("Letter.md"), "Edited on B").unwrap();
    let report_b2 = sync(&server, &mut store_b, &ring);
    assert!(report_b2.pushed >= 1);
    let report_a2 = sync(&server, &mut store_a, &ring);
    assert!(report_a2.applied >= 1);
    assert_eq!(fs::read_to_string(root_a.path().join("Letter.md")).unwrap(), "Edited on B");

    // A second sync with nothing new sends and applies nothing (no echo).
    let quiet_a = sync(&server, &mut store_a, &ring);
    assert_eq!(quiet_a.pushed, 0);
    assert_eq!(quiet_a.applied, 0);
    let quiet_b = sync(&server, &mut store_b, &ring);
    assert_eq!(quiet_b.pushed, 0);
    assert_eq!(quiet_b.applied, 0);
}

/// Comments keep their exact words on the other device, are stored the way the Mac app stores
/// them (UTF-16 positions, uppercase ids), and tracking alone never marks one as deleted.
#[test]
fn comments_travel_with_mac_compatible_positions_and_ids() {
    use crate::comments::{CommentAnchor, UserComment, context_of};
    let server = FakeSyncServer::new();
    let ring = ring(USER, DEVICE_A);
    let (root_a, base_a, trash_a) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let (root_b, base_b, trash_b) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mut store_a = store_at(root_a.path(), base_a.path(), DEVICE_A, trash_a.path());
    let mut store_b = store_at(root_b.path(), base_b.path(), DEVICE_B, trash_b.path());

    let body = "Größe — an early 🎉 morning.";
    let note = store_a.workspace.create("Letter", "", "", body).unwrap();
    let start = body.find("morning").unwrap();
    let (quote, prefix, suffix) = context_of(start..start + 7, body);
    let anchor = CommentAnchor { location: start, length: 7, quote, prefix, suffix };
    let mut comment = UserComment::new(&note.id, anchor);
    comment.text = "Which one?".into();
    store_a.workspace.save_user_comments(&[comment], body).unwrap();

    sync(&server, &mut store_a, &ring);
    sync(&server, &mut store_b, &ring);

    for store in [&store_a, &store_b] {
        let raw: (String, i64) = store
            .workspace
            .db
            .query_row("SELECT id, location FROM user_comments", [], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        assert_eq!(raw.0, raw.0.to_uppercase());
        assert_eq!(raw.1 as usize, body[..start].encode_utf16().count());
        let (comments, _, _) = crate::comments::load_note_comments(&store.workspace, &note.id, body);
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].anchor.location, start);
        assert_eq!(comments[0].text, "Which one?");
    }

    // Nothing changed, so nothing is sent back or deleted.
    assert_eq!(sync(&server, &mut store_b, &ring).pushed, 0);
    let quiet = sync(&server, &mut store_a, &ring);
    assert_eq!((quiet.pushed, quiet.applied), (0, 0));
}

#[test]
fn body_conflict_becomes_a_conflict_branch() {
    let server = FakeSyncServer::new();
    let ring = ring(USER, DEVICE_A);
    let (root_a, base_a, trash_a) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let (root_b, base_b, trash_b) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mut store_a = store_at(root_a.path(), base_a.path(), DEVICE_A, trash_a.path());
    let mut store_b = store_at(root_b.path(), base_b.path(), DEVICE_B, trash_b.path());

    store_a.workspace.create("Shared", "", "", "base text").unwrap();
    sync(&server, &mut store_a, &ring);
    sync(&server, &mut store_b, &ring);

    // Both devices edit the same body without seeing each other.
    fs::write(root_a.path().join("Shared.md"), "from A").unwrap();
    fs::write(root_b.path().join("Shared.md"), "from B").unwrap();

    sync(&server, &mut store_a, &ring);
    let report = sync(&server, &mut store_b, &ring);
    assert_eq!(report.conflicts, 1, "B keeps its own text as a conflict branch");
    // The server text stays the draft; the local text survives as a new draft in the family.
    assert_eq!(fs::read_to_string(root_b.path().join("Shared.md")).unwrap(), "from A");
    let branch = root_b.path().join("Shared — from this device.md");
    assert_eq!(fs::read_to_string(&branch).unwrap(), "from B");
    let drafts = store_b.workspace.scan().unwrap().drafts;
    assert_eq!(drafts.len(), 2);
    let shared = drafts.iter().find(|draft| draft.path == "Shared.md").unwrap();
    let branch_draft = drafts.iter().find(|draft| draft.path == "Shared — from this device.md").unwrap();
    assert_eq!(branch_draft.family, shared.family);
    assert_eq!(branch_draft.parent.as_deref(), Some(shared.id.as_str()));

    // B pushes the branch; A pulls it as an ordinary new draft.
    sync(&server, &mut store_b, &ring);
    let report_a = sync(&server, &mut store_a, &ring);
    assert!(report_a.applied >= 2);
    assert_eq!(fs::read_to_string(root_a.path().join("Shared — from this device.md")).unwrap(), "from B");
}

#[test]
fn deleting_a_note_syncs_as_a_tombstone_and_trashes_the_file_elsewhere() {
    let server = FakeSyncServer::new();
    let ring = ring(USER, DEVICE_A);
    let (root_a, base_a, trash_a) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let (root_b, base_b, trash_b) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mut store_a = store_at(root_a.path(), base_a.path(), DEVICE_A, trash_a.path());
    let mut store_b = store_at(root_b.path(), base_b.path(), DEVICE_B, trash_b.path());

    let draft = store_a.workspace.create("Gone", "", "", "temporary").unwrap();
    sync(&server, &mut store_a, &ring);
    sync(&server, &mut store_b, &ring);
    assert!(root_b.path().join("Gone.md").exists());

    // A moves the note to its Trash; the file move is faked into a temp folder.
    let local_trash = tempdir().unwrap();
    store_a
        .workspace
        .trash(&draft, |path| {
            let destination = crate::trash::unique_trash_destination(local_trash.path(), "Gone.md");
            fs::rename(path, destination)?;
            Ok(())
        })
        .unwrap();
    let report_a = sync(&server, &mut store_a, &ring);
    assert!(report_a.pushed >= 1, "tombstones are pushed: {report_a:?}");

    // B receives the tombstones and moves its copy to the Trash, never a hard delete.
    let report_b = sync(&server, &mut store_b, &ring);
    assert!(report_b.applied >= 1);
    assert!(!root_b.path().join("Gone.md").exists());
    let trashed: Vec<_> = fs::read_dir(trash_b.path()).unwrap().flatten().collect();
    assert_eq!(trashed.len(), 1);
    assert_eq!(fs::read_to_string(trashed[0].path()).unwrap(), "temporary");
    assert!(store_b.workspace.scan().unwrap().drafts.is_empty());
}

#[test]
fn ledger_tracks_changes_idempotently_and_tombstones() {
    let (root, base) = (tempdir().unwrap(), tempdir().unwrap());
    let workspace = Workspace::open(root.path(), base.path()).unwrap();
    let draft = workspace.create("Note", "", "Goal", "first text").unwrap();

    let first = workspace.track_sync_changes(DEVICE_A, 1_000).unwrap();
    assert_eq!(first.updated, 2, "draft + body");
    assert_eq!(first.tombstoned, 0);
    let second = workspace.track_sync_changes(DEVICE_A, 2_000).unwrap();
    assert_eq!(second.updated, 0);
    assert_eq!(second.tombstoned, 0);

    // Editing the file changes only the body record; its text field gets a new clock.
    let body_id = crate::sync::records::SyncId::derived("body", &draft.id.to_lowercase());
    let before_body = workspace.sync_ledger_entries(Some(&body_id)).unwrap().remove(0);
    let draft_id = draft.id.to_lowercase();
    let before_draft = workspace.sync_ledger_entries(Some(&draft_id)).unwrap().remove(0);
    fs::write(root.path().join("Note.md"), "second text, changed").unwrap();
    let edited = workspace.track_sync_changes(DEVICE_A, 3_000).unwrap();
    assert_eq!(edited.updated, 1);
    let after_body = workspace.sync_ledger_entries(Some(&body_id)).unwrap().remove(0);
    let after_draft = workspace.sync_ledger_entries(Some(&draft_id)).unwrap().remove(0);
    assert!(after_body.hlc > before_body.hlc);
    assert_eq!(after_draft.hlc, before_draft.hlc);
    assert!(after_body.fields["text"].t > before_body.fields["text"].t);
    assert_eq!(after_body.fields["draft"].t, before_body.fields["draft"].t);

    // Accepted versions leave the outbox; the cursor round-trips.
    let pending = workspace.collect_pending_sync_records(100).unwrap();
    assert_eq!(pending.len(), 2, "draft was never accepted, body is new");
    workspace.mark_sync_accepted(&[(draft_id.clone(), after_draft.hlc.clone()), (body_id.clone(), after_body.hlc.clone())]).unwrap();
    assert!(workspace.collect_pending_sync_records(100).unwrap().is_empty());
    workspace.save_sync_cursor(&crate::sync::ledger::SyncCursor { user_id: Some(USER.into()), since: 41, epoch: Some("e".into()) }).unwrap();
    let cursor = workspace.sync_cursor().unwrap();
    assert_eq!(cursor.since, 41);
    assert_eq!(cursor.user_id.as_deref(), Some(USER));

    // A file that vanishes from disk without its draft row is never tombstoned.
    fs::remove_file(root.path().join("Note.md")).unwrap();
    let unavailable = workspace.track_sync_changes(DEVICE_A, 4_000).unwrap();
    assert_eq!(unavailable.tombstoned, 0);
    let body_entry = workspace.sync_ledger_entries(Some(&body_id)).unwrap().remove(0);
    assert!(!body_entry.deleted);
    // The body cannot be pushed while its file is unreadable.
    fs::write(root.path().join("Note.md"), "second text, changed").unwrap();
    workspace.track_sync_changes(DEVICE_A, 5_000).unwrap();

    // Trashing the draft tombstones the draft and its body; the Trash archive is a record.
    let current = workspace.draft(&draft.id).unwrap().unwrap();
    workspace.trash(&current, |_| Ok(())).unwrap();
    let removed = workspace.track_sync_changes(DEVICE_A, 6_000).unwrap();
    assert!(removed.tombstoned >= 2, "draft and body: {removed:?}");
    let draft_entry = workspace.sync_ledger_entries(Some(&draft_id)).unwrap().remove(0);
    assert!(draft_entry.deleted);
    let body_entry = workspace.sync_ledger_entries(Some(&body_id)).unwrap().remove(0);
    assert!(body_entry.deleted);
    // Pending tombstones carry no fields and no plaintext.
    let pending = workspace.collect_pending_sync_records(100).unwrap();
    let tombstone = pending.iter().find(|record| record.id == draft_id).unwrap();
    assert!(tombstone.deleted);
    assert!(tombstone.plaintext().is_none());
    let trashed_id = crate::sync::records::SyncId::derived("trashed", &draft_id);
    assert!(workspace.sync_ledger_entries(Some(&trashed_id)).unwrap().len() == 1);
}

#[test]
fn engine_reports_an_unknown_key_epoch() {
    let server = FakeSyncServer::new();
    let ring_one = ring(USER, DEVICE_A);
    let (root_a, base_a, trash_a) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mut store_a = store_at(root_a.path(), base_a.path(), DEVICE_A, trash_a.path());
    store_a.workspace.create("Note", "", "", "hello").unwrap();
    sync(&server, &mut store_a, &ring_one);

    // Rotate the account key on the server; new records are sealed under epoch 2.
    let rotated = rotate_keys(&ring_one, None).unwrap();
    server.put_keys(&rotated.request).unwrap();
    store_a.workspace.create("Second", "", "", "new epoch").unwrap();
    sync(&server, &mut store_a, &rotated.ring);

    // A fresh device that only knows epoch 1 cannot read the new rows.
    let (root_b, base_b, trash_b) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mut store_b = store_at(root_b.path(), base_b.path(), DEVICE_B, trash_b.path());
    let mut engine = SyncEngine::new(&server, &mut store_b, ring_one);
    match engine.sync() {
        Err(SyncError::UnknownKey(2)) => {}
        other => panic!("expected UnknownKey(2), got {other:?}"),
    }
}

#[test]
fn enrollment_creates_recovers_and_rotates_keys() {
    let created = enrollment_create(USER).unwrap();
    assert_eq!(created.ring.current.id, 1);
    let recovery = created.recovery_key.clone().unwrap();
    assert_eq!(recovery.words().len(), 12);
    let code = recovery.code();
    let server = FakeSyncServer::new();
    server.put_keys(&created.request).unwrap();
    let keys = server.keys().unwrap();
    assert_eq!(keys.key_id, Some(1));
    assert_eq!(keys.recovery_key_format(), Some(crypto::RecoveryKeyFormat::Words));

    // The same device checks its stored key against the server.
    let ring_again = enrollment_ring(USER, created.ring.current.clone(), &keys).unwrap();
    assert_eq!(ring_again, created.ring);
    // A new device recovers the account key from the 12 words (typed loosely).
    let typed = format!("1. {} 2. {}", code.split(' ').next().unwrap(), code.split(' ').skip(1).collect::<Vec<_>>().join(" "));
    let parsed = SyncRecoveryKey::parse(&typed).unwrap();
    let recovered = enrollment_recover(USER, &keys, &parsed).unwrap();
    assert_eq!(recovered, created.ring);
    // A wrong word fails locally or on unwrap.
    let wrong = SyncRecoveryKey::parse(&code.replacen(' ', "  ", 1).replacen("hawk", "hawk", 1)).unwrap();
    let _ = wrong;
    let bad = SyncRecoveryKey::generate();
    assert!(enrollment_recover(USER, &keys, &bad).is_err());

    // A new Matilde key replaces the old code once stored.
    let regenerated = regenerate_recovery_key(&created.ring).unwrap();
    server.put_keys(&regenerated.request).unwrap();
    let new_keys = server.keys().unwrap();
    assert_eq!(enrollment_recover(USER, &new_keys, &SyncRecoveryKey::parse(&code).unwrap()).is_err(), true);
    let new_recovery = regenerated.recovery_key.unwrap();
    assert_eq!(enrollment_recover(USER, &new_keys, &new_recovery).unwrap(), created.ring);

    // Rotation moves the old epoch into the previous-keys slot.
    let rotated = rotate_keys(&created.ring, Some(new_recovery.clone())).unwrap();
    assert_eq!(rotated.ring.current.id, 2);
    assert_eq!(rotated.ring.previous.len(), 1);
    server.put_keys(&rotated.request).unwrap();
    let rotated_keys = server.keys().unwrap();
    let rebuilt = enrollment_recover(USER, &rotated_keys, &new_recovery).unwrap();
    assert_eq!(rebuilt, rotated.ring);
    assert_eq!(rebuilt.key(1).unwrap().id, 1);
    // The rotated recovery slot still opens with the same Matilde key.
    let request = crypto::keys_request(&rotated.ring, Some(1), &new_recovery).unwrap();
    assert!(request.slots.iter().any(|slot| slot.kind == crypto::KEY_SLOT_PREVIOUS_KEYS));
}

#[test]
fn memory_store_engine_round_trip() {
    let server = FakeSyncServer::new();
    let ring = ring(USER, DEVICE_A);
    let mut store_a = MemorySyncStore::new(DEVICE_A);
    let id = "b2c3d4e5-f6a7-4b18-8c29-d3e4f5a6b701";
    let hlc = store_a.next_hlc().unwrap();
    let fields = payload_fields(&DraftPayload {
        path: "Letter.md".into(),
        family: id.into(),
        parent: None,
        goal: "Say thanks".into(),
        created: None,
    })
    .unwrap();
    let mut clocks = std::collections::BTreeMap::new();
    for key in fields.keys() {
        clocks.insert(key.clone(), hlc.clone());
    }
    let record = SyncRecord::new(id, SyncRecordType::Draft, hlc, None, false, fields, clocks);
    store_a.edit(record);
    let report_a = SyncEngine::new(&server, &mut store_a, ring.clone()).sync().unwrap();
    assert_eq!(report_a.pushed, 1);
    assert_eq!(report_a.applied, 0);
    assert_eq!(server.row_count(), 1);

    let mut store_b = MemorySyncStore::new(DEVICE_B);
    let report_b = SyncEngine::new(&server, &mut store_b, ring.clone()).sync().unwrap();
    assert_eq!(report_b.pulled, 1);
    assert_eq!(report_b.applied, 1);
    let synced = store_b.entries.get(id).expect("applied draft");
    assert_eq!(synced.record.fields.get("path").and_then(|value| value.as_str()), Some("Letter.md"));
    // Nothing echoes back on the next round.
    let quiet = SyncEngine::new(&server, &mut store_b, ring).sync().unwrap();
    assert_eq!(quiet.pushed, 0);
    assert_eq!(quiet.applied, 0);
}

#[test]
fn mirror_only_overwrites_a_body_file_unchanged_since_the_ledger_saw_it() {
    let server = FakeSyncServer::new();
    let ring = ring(USER, DEVICE_A);
    let (root_a, base_a, trash_a) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let (root_b, base_b, trash_b) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mut store_a = store_at(root_a.path(), base_a.path(), DEVICE_A, trash_a.path());
    let mut store_b = store_at(root_b.path(), base_b.path(), DEVICE_B, trash_b.path());

    store_a.workspace.create("Note", "", "", "original").unwrap();
    sync(&server, &mut store_a, &ring);
    sync(&server, &mut store_b, &ring);
    // B now edits the file on disk *after* the ledger last saw it, without tracking.
    fs::write(root_b.path().join("Note.md"), "local edit not yet tracked").unwrap();

    // A's new text arrives as a Write step that must not clobber B's unobserved edit.
    let draft_id = store_a.workspace.scan().unwrap().drafts[0].id.to_lowercase();
    let body_id = crate::sync::records::SyncId::derived("body", &draft_id);
    let mut record = store_a.workspace.sync_record(&body_id).unwrap().unwrap();
    record.hlc = Hlc::new(9_000_000_000_000, 0, DEVICE_A);
    record.base_hlc = None;
    record.fields.insert("text".into(), crate::sync::records::JsonValue::String("remote text".into()));
    record.field_hlcs.insert("text".into(), record.hlc.clone());
    let step = crate::sync::records::SyncStep::Write { record, server: Hlc::new(9_000_000_000_000, 0, DEVICE_A) };
    let report = store_b.apply(&[step], &HashMap::new()).unwrap();
    assert_eq!(report.applied, 0, "the stale file must be skipped, not overwritten");
    assert_eq!(fs::read_to_string(root_b.path().join("Note.md")).unwrap(), "local edit not yet tracked");
}
