import XCTest
import MatildeKit

/// UI-32: word counting, session accounting, the weekly aggregation and the history table.
final class WordCountTests: XCTestCase {
    func testCountsPlainWords() {
        XCTAssertEqual(WordCount.count(""), 0)
        XCTAssertEqual(WordCount.count("   \n\t "), 0)
        XCTAssertEqual(WordCount.count("The quiet page"), 3)
        XCTAssertEqual(WordCount.count("one\ntwo\n\nthree   four"), 4)
    }

    func testIgnoresMarkdownSyntax() {
        let note = """
        # A heading

        - first item
        - [ ] a task
        1. numbered
        > a **bold** and *quiet* `code` line

        ---
        """
        XCTAssertEqual(WordCount.count(note), 13)
        XCTAssertEqual(WordCount.count("**bold**"), 1)
        XCTAssertEqual(WordCount.count("12. twelfth\n  - [x] done\n* star"), 3)
        XCTAssertEqual(WordCount.count("In 1990 we met"), 4, "numbers inside a line still count")
        XCTAssertEqual(WordCount.count("— – - * # >"), 0)
    }

    func testLinksCountTheirLabelOnly() {
        XCTAssertEqual(WordCount.count("Read [the letter](https://example.com/a/b-c) today"), 4)
        XCTAssertEqual(WordCount.count("![a small photo](Letter.assets/1.png)"), 3)
        XCTAssertEqual(WordCount.count("See https://example.com/some/long-path?x=1 for more"), 4)
    }

    func testJoinedWordsStayWhole() {
        XCTAssertEqual(WordCount.count("don't stop"), 2)
        XCTAssertEqual(WordCount.count("it’s well-known"), 2)
        XCTAssertEqual(WordCount.count("pi is 3.14 and 1,000 more"), 6)
        XCTAssertEqual(WordCount.count("end. Next, please"), 3)
        XCTAssertEqual(WordCount.count("'quoted' - dash"), 2)
    }

    func testAccentsAndOtherScripts() {
        XCTAssertEqual(WordCount.count("Café crème brûlée"), 3)
        XCTAssertEqual(WordCount.count("Привет мир"), 2)
        XCTAssertEqual(WordCount.count("日本語"), 3)
        XCTAssertEqual(WordCount.count("Matildeは静か"), 4)
        XCTAssertEqual(WordCount.count("Emoji 🌿 aren’t words"), 3)
    }
}

final class WritingSessionAccountingTests: XCTestCase {
    private let start = Date(timeIntervalSince1970: 1_000_000)

    func testElapsedTimeSkipsPauses() {
        var session = WritingSession(goal: .none, startedAt: start, draftID: "a", title: "Letter", words: 0)
        XCTAssertEqual(session.elapsed(at: start.addingTimeInterval(120)), 120)
        session.pause(at: start.addingTimeInterval(120))
        XCTAssertTrue(session.isPaused)
        XCTAssertEqual(session.elapsed(at: start.addingTimeInterval(500)), 120, "the clock stands still while paused")
        session.pause(at: start.addingTimeInterval(600))
        session.resume(at: start.addingTimeInterval(720))
        XCTAssertFalse(session.isPaused)
        XCTAssertEqual(session.elapsed(at: start.addingTimeInterval(780)), 180)
        session.resume(at: start.addingTimeInterval(900))
        XCTAssertEqual(session.elapsed(at: start.addingTimeInterval(900)), 300)
    }

    func testWordsAddedPerNoteNeverBelowZero() {
        var session = WritingSession(goal: .none, startedAt: start, draftID: "a", title: "Letter", words: 100)
        session.record(draftID: "a", title: "Letter", words: 160)
        XCTAssertEqual(session.wordsAdded, 60)
        session.record(draftID: "b", title: "Essay", words: 500)
        XCTAssertEqual(session.wordsAdded, 60, "a note joins with its own starting count")
        session.record(draftID: "b", title: "Essay", words: 420)
        XCTAssertEqual(session.wordsAdded, 60, "cutting one note doesn't take words from another")
        session.record(draftID: "b", title: "Essay", words: 530)
        XCTAssertEqual(session.wordsAdded, 90)
        session.record(draftID: "a", title: "Letter", words: 90)
        XCTAssertEqual(session.wordsAdded, 30)
        XCTAssertEqual(session.mainNote.draftID, "b")
    }

    func testMainNoteIsTheFirstOnATieAndKeepsTheLatestTitle() {
        var session = WritingSession(goal: .none, startedAt: start, draftID: "a", title: "Untitled", words: 0)
        session.record(draftID: "b", title: "Other", words: 0)
        XCTAssertEqual(session.mainNote.draftID, "a")
        session.record(draftID: "a", title: "Letter", words: 0)
        session.record(draftID: "a", title: "", words: 0)
        XCTAssertEqual(session.mainNote.title, "Letter")
    }

    func testTimeGoal() {
        var session = WritingSession(goal: .minutes(25), startedAt: start, draftID: "a", title: "Letter", words: 0)
        XCTAssertEqual(session.remaining(at: start.addingTimeInterval(600)), 900)
        XCTAssertEqual(session.progress(at: start.addingTimeInterval(750))!, 0.5, accuracy: 0.0001)
        XCTAssertFalse(session.goalReached(at: start.addingTimeInterval(1499)))
        XCTAssertTrue(session.goalReached(at: start.addingTimeInterval(1500)))
        XCTAssertEqual(session.progress(at: start.addingTimeInterval(4000)), 1)
        XCTAssertEqual(session.remaining(at: start.addingTimeInterval(4000)), 0)
        session.record(draftID: "a", title: "Letter", words: 10_000)
        XCTAssertFalse(session.goalReached(at: start.addingTimeInterval(60)), "words don't count toward a time goal")
    }

    func testWordGoal() {
        var session = WritingSession(goal: .words(300), startedAt: start, draftID: "a", title: "Letter", words: 1_000)
        XCTAssertEqual(session.progress(at: start), 0)
        XCTAssertNil(session.remaining(at: start))
        session.record(draftID: "a", title: "Letter", words: 1_150)
        XCTAssertEqual(session.progress(at: start)!, 0.5, accuracy: 0.0001)
        session.record(draftID: "a", title: "Letter", words: 1_400)
        XCTAssertTrue(session.goalReached(at: start))
        XCTAssertEqual(session.progress(at: start), 1)
    }

    func testNoGoalHasNoProgress() {
        let session = WritingSession(goal: .none, startedAt: start, draftID: "a", title: "Letter", words: 0)
        XCTAssertNil(session.progress(at: start.addingTimeInterval(9_999)))
        XCTAssertFalse(session.goalReached(at: start.addingTimeInterval(9_999)))
    }

    func testFinishMakesARecord() {
        var session = WritingSession(goal: .words(100), startedAt: start, draftID: "a", title: "Letter", words: 20)
        session.record(draftID: "a", title: "Letter", words: 140)
        session.pause(at: start.addingTimeInterval(1_500))
        let record = session.finish(at: start.addingTimeInterval(2_000))
        XCTAssertEqual(record.id, session.id)
        XCTAssertEqual(record.draftID, "a")
        XCTAssertEqual(record.noteTitle, "Letter")
        XCTAssertEqual(record.seconds, 1_500)
        XCTAssertEqual(record.minutes, 25)
        XCTAssertEqual(record.endedAt, start.addingTimeInterval(1_500))
        XCTAssertEqual(record.wordsAdded, 120)
        XCTAssertTrue(record.goalReached)
        XCTAssertTrue(record.isWorthKeeping)
    }

    func testTinySessionsAreNotKept() {
        let session = WritingSession(goal: .none, startedAt: start, draftID: "a", title: "Letter", words: 5)
        XCTAssertFalse(session.finish(at: start.addingTimeInterval(20)).isWorthKeeping)
        var wrote = session
        wrote.record(draftID: "a", title: "Letter", words: 6)
        XCTAssertTrue(wrote.finish(at: start.addingTimeInterval(20)).isWorthKeeping)
    }

    func testGoalsRoundTripAndClamp() {
        for goal in [SessionGoal.none, .minutes(25), .words(300)] {
            XCTAssertEqual(SessionGoal(kind: goal.kind, value: goal.value), goal)
        }
        XCTAssertEqual(SessionGoal(kind: "minutes", value: 0), SessionGoal.none)
        XCTAssertEqual(SessionGoal(kind: "something", value: 4), SessionGoal.none)
        XCTAssertEqual(SessionGoal.custom(minutes: 0), .minutes(1))
        XCTAssertEqual(SessionGoal.custom(minutes: 1_000), .minutes(240))
        XCTAssertEqual(SessionGoal.custom(words: 3), .words(10))
    }
}

final class WritingWeekTests: XCTestCase {
    private var calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Europe/Berlin")!
        calendar.firstWeekday = 2 // Monday
        return calendar
    }()

    private func date(_ day: Int, _ hour: Int, _ minute: Int = 0) -> Date {
        calendar.date(from: DateComponents(year: 2026, month: 12, day: day, hour: hour, minute: minute))!
    }

    private func session(_ start: Date, minutes: Double, words: Int) -> WritingSessionRecord {
        WritingSessionRecord(draftID: "a", noteTitle: "Letter", startedAt: start, endedAt: start.addingTimeInterval(minutes * 60),
                             seconds: Int(minutes * 60), wordsAdded: words)
    }

    func testAggregatesTheWeekByDay() {
        // 2026-12-07 is a Monday.
        let sessions = [
            session(date(7, 9), minutes: 25, words: 300),
            session(date(7, 20), minutes: 15, words: 120),
            session(date(9, 8), minutes: 45, words: 610),
            session(date(13, 23, 50), minutes: 30, words: 40), // Sunday, runs past midnight
            session(date(6, 22), minutes: 60, words: 999),    // the Sunday before
            session(date(14, 0, 5), minutes: 60, words: 999), // the Monday after
        ]
        let week = WritingWeek(containing: date(10, 12), sessions: sessions, calendar: calendar)
        XCTAssertEqual(week.interval.start, date(7, 0))
        XCTAssertEqual(week.days.count, 7)
        XCTAssertEqual(week.days.map(\.date), (7...13).map { date($0, 0) })
        XCTAssertEqual(week.days.map(\.minutes), [40, 0, 45, 0, 0, 0, 30])
        XCTAssertEqual(week.days.map(\.words), [420, 0, 610, 0, 0, 0, 40])
        XCTAssertEqual(week.days.map(\.sessions), [2, 0, 1, 0, 0, 0, 1])
        XCTAssertEqual(week.daysWritten, 3)
        XCTAssertEqual(week.totalMinutes, 115)
        XCTAssertEqual(week.totalWords, 1_070)
        XCTAssertFalse(week.isEmpty)
        XCTAssertEqual(week.levels[2], 1)
        XCTAssertEqual(week.levels[0], 40.0 / 45, accuracy: 0.0001)
        XCTAssertEqual(week.levels[1], 0)
        XCTAssertEqual(week.index(of: date(10, 18), calendar: calendar), 3)
        XCTAssertNil(week.index(of: date(14, 1), calendar: calendar))
    }

    func testEmptyWeek() {
        let week = WritingWeek(containing: date(10, 12), sessions: [], calendar: calendar)
        XCTAssertTrue(week.isEmpty)
        XCTAssertEqual(week.totalMinutes, 0)
        XCTAssertEqual(week.levels, Array(repeating: 0, count: 7))
        XCTAssertEqual(WritingSessionCopy.weekSummary(week), WritingSessionCopy.emptyWeek)
    }

    func testWeekFollowsTheFirstWeekday() {
        var sundayFirst = calendar
        sundayFirst.firstWeekday = 1
        let week = WritingWeek(containing: date(10, 12), sessions: [session(date(13, 9), minutes: 10, words: 10)], calendar: sundayFirst)
        XCTAssertEqual(week.interval.start, date(6, 0))
        XCTAssertEqual(week.days.map(\.minutes), [0, 0, 0, 0, 0, 0, 0], "Sunday the 13th starts the next week")
    }
}

final class WritingSessionStoreTests: XCTestCase {
    var root: URL!
    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("matilde-session-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }
    override func tearDownWithError() throws { try FileManager.default.removeItem(at: root) }

    func testSessionsLiveInTheDatabaseNotTheNote() throws {
        let store = root.appendingPathComponent("store")
        let workspace = try Workspace(root: root.appendingPathComponent("notes", isDirectory: true).creatingDirectory(), storeBase: store)
        let draft = try workspace.create(name: "Letter", folder: "", goal: "", text: "Dear friend")
        let now = Date()
        let record = WritingSessionRecord(draftID: draft.id, noteTitle: "Letter", startedAt: now.addingTimeInterval(-1_500), endedAt: now,
                                          seconds: 1_500, wordsAdded: 412, goal: .minutes(25), goalReached: true)
        try workspace.saveWritingSession(record)
        try workspace.saveWritingSession(record) // saving twice keeps one row
        XCTAssertEqual(try workspace.read(draft), "Dear friend")

        let reopened = try Workspace(root: workspace.root, storeBase: store)
        let week = WritingWeek.interval(containing: now)
        let saved = try reopened.writingSessions(in: DateInterval(start: week.start.addingTimeInterval(-86_400 * 7), end: week.end))
        XCTAssertEqual(saved.count, 1)
        XCTAssertEqual(saved.first?.id, record.id)
        XCTAssertEqual(saved.first?.goal, .minutes(25))
        XCTAssertEqual(saved.first?.wordsAdded, 412)
        XCTAssertEqual(saved.first?.goalReached, true)
        XCTAssertEqual(saved.first!.startedAt.timeIntervalSince1970, record.startedAt.timeIntervalSince1970, accuracy: 0.001)
        XCTAssertEqual(try reopened.writingWeek(containing: now).totalWords, week.contains(record.startedAt) ? 412 : 0)
        XCTAssertTrue(try reopened.writingSessions(in: DateInterval(start: now.addingTimeInterval(60), duration: 60)).isEmpty)
    }
}

final class WritingSessionCopyTests: XCTestCase {
    private let start = Date(timeIntervalSince1970: 1_000_000)

    func testProgressLabels() {
        var timed = WritingSession(goal: .minutes(25), startedAt: start, draftID: "a", title: "Letter", words: 0)
        XCTAssertEqual(WritingSessionCopy.progress(timed, at: start.addingTimeInterval(60)), "24 min left")
        XCTAssertEqual(WritingSessionCopy.progress(timed, at: start.addingTimeInterval(61)), "24 min left")
        XCTAssertEqual(WritingSessionCopy.progress(timed, at: start.addingTimeInterval(1_470)), "Under a minute left")
        XCTAssertEqual(WritingSessionCopy.progress(timed, at: start.addingTimeInterval(1_500)), "Time’s up")
        timed.record(draftID: "a", title: "Letter", words: 3)
        var counted = WritingSession(goal: .words(300), startedAt: start, draftID: "a", title: "Letter", words: 10)
        counted.record(draftID: "a", title: "Letter", words: 150)
        XCTAssertEqual(WritingSessionCopy.progress(counted, at: start), "140 of 300 words")
        var open = WritingSession(goal: .none, startedAt: start, draftID: "a", title: "Letter", words: 0)
        open.record(draftID: "a", title: "Letter", words: 1)
        XCTAssertEqual(WritingSessionCopy.progress(open, at: start.addingTimeInterval(18 * 60 + 30)), "18 min · 1 word")
    }

    func testSummary() {
        let record = WritingSessionRecord(draftID: "a", noteTitle: "Letter", startedAt: start, endedAt: start, seconds: 1_510, wordsAdded: 412, goal: .minutes(25), goalReached: true)
        XCTAssertEqual(WritingSessionCopy.summaryHeadline(record), "You reached your goal.")
        XCTAssertEqual(WritingSessionCopy.summaryDetail(record), "25 minutes · 412 words added")
        XCTAssertEqual(WritingSessionCopy.summaryNote(record), "In “Letter”")
        let quiet = WritingSessionRecord(draftID: "a", noteTitle: " ", startedAt: start, endedAt: start, seconds: 30, wordsAdded: 0)
        XCTAssertEqual(WritingSessionCopy.summaryHeadline(quiet), "Thinking time counts too.")
        XCTAssertEqual(WritingSessionCopy.summaryDetail(quiet), "Under a minute · 0 words added")
        XCTAssertEqual(WritingSessionCopy.summaryNote(quiet), "In “Untitled”")
        XCTAssertEqual(WritingSessionCopy.duration(seconds: 3_600), "1 hour")
        XCTAssertEqual(WritingSessionCopy.duration(seconds: 5_700), "1 hour 35 min")
        XCTAssertEqual(WritingSessionCopy.goalLabel(.words(300)), "+300 words")
        XCTAssertEqual(WritingSessionCopy.goalLabel(.minutes(15)), "15 min")
    }

    /// The owner's wording rule (AGENTS.md): no developer voice, no streak guilt.
    func testCopyStaysWarmAndPersonal() {
        let start = Date(timeIntervalSince1970: 1_000_000)
        let record = WritingSessionRecord(draftID: "a", noteTitle: "Letter", startedAt: start, endedAt: start, seconds: 600, wordsAdded: 10)
        let texts = [WritingSessionCopy.setupPromise, WritingSessionCopy.emptyWeek, WritingSessionCopy.summaryHeadline(record),
                     WritingSessionCopy.dimParagraphs, WritingSessionCopy.escHint]
        for text in texts {
            let lower = " " + text.lowercased() + " "
            for banned in [" we ", " us ", " us.", "filip", "streak", "don’t break", "missed"] {
                XCTAssertFalse(lower.contains(banned), "\(text) contains \(banned)")
            }
        }
    }
}

private extension URL {
    func creatingDirectory() throws -> URL {
        try FileManager.default.createDirectory(at: self, withIntermediateDirectories: true)
        return self
    }
}
