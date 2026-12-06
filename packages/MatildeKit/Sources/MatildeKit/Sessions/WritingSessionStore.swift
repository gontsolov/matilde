import Foundation

/// Session history (UI-32) in the workspace database, beside the review data. Never written into
/// the Markdown files. Kept on this device: sessions are not sync records (yet), so each device
/// shows its own week.
extension Workspace {
    public func ensureWritingSessions() throws {
        try db.execute("""
            CREATE TABLE IF NOT EXISTS writing_sessions (
              id TEXT PRIMARY KEY, draft_id TEXT NOT NULL, note_title TEXT NOT NULL,
              started REAL NOT NULL, ended REAL NOT NULL, seconds INTEGER NOT NULL, words INTEGER NOT NULL,
              goal_kind TEXT NOT NULL DEFAULT 'none', goal_value INTEGER NOT NULL DEFAULT 0,
              goal_reached INTEGER NOT NULL DEFAULT 0)
            """)
        try db.execute("CREATE INDEX IF NOT EXISTS writing_sessions_started ON writing_sessions (started)")
    }

    public func saveWritingSession(_ record: WritingSessionRecord) throws {
        try ensureWritingSessions()
        try db.execute("""
            INSERT INTO writing_sessions (id, draft_id, note_title, started, ended, seconds, words, goal_kind, goal_value, goal_reached)
            VALUES (?,?,?,?,?,?,?,?,?,?)
            ON CONFLICT(id) DO UPDATE SET draft_id=excluded.draft_id, note_title=excluded.note_title, started=excluded.started,
              ended=excluded.ended, seconds=excluded.seconds, words=excluded.words, goal_kind=excluded.goal_kind,
              goal_value=excluded.goal_value, goal_reached=excluded.goal_reached
            """, [record.id.uuidString, record.draftID, record.noteTitle,
                  String(record.startedAt.timeIntervalSince1970), String(record.endedAt.timeIntervalSince1970),
                  String(record.seconds), String(record.wordsAdded), record.goal.kind, String(record.goal.value),
                  record.goalReached ? "1" : "0"])
    }

    /// Sessions that started in `interval`, oldest first.
    public func writingSessions(in interval: DateInterval) throws -> [WritingSessionRecord] {
        try ensureWritingSessions()
        return try db.execute("SELECT * FROM writing_sessions WHERE started >= ? AND started < ? ORDER BY started",
                              [String(interval.start.timeIntervalSince1970), String(interval.end.timeIntervalSince1970)])
            .compactMap(Self.writingSession)
    }

    private static func writingSession(_ row: [String: String]) -> WritingSessionRecord? {
        guard let id = row["id"].flatMap(UUID.init(uuidString:)), let draftID = row["draft_id"],
              let started = row["started"].flatMap(Double.init), let ended = row["ended"].flatMap(Double.init) else { return nil }
        return WritingSessionRecord(id: id, draftID: draftID, noteTitle: row["note_title"] ?? "",
                                    startedAt: Date(timeIntervalSince1970: started), endedAt: Date(timeIntervalSince1970: ended),
                                    seconds: row["seconds"].flatMap(Int.init) ?? 0, wordsAdded: row["words"].flatMap(Int.init) ?? 0,
                                    goal: SessionGoal(kind: row["goal_kind"] ?? "none", value: row["goal_value"].flatMap(Int.init) ?? 0),
                                    goalReached: row["goal_reached"] == "1")
    }
}
