import XCTest
import MatildeKit
@testable import Matilde

final class HomeScreenTests: XCTestCase {
    private var utcCalendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        return calendar
    }

    private func makeDate(hour: Int, minute: Int = 0) -> Date {
        utcCalendar.date(from: DateComponents(year: 2026, month: 12, day: 28, hour: hour, minute: minute))!
    }

    private func makeDraft(id: String, path: String, family: String, parent: String? = nil, editedAt: Date?) -> Draft {
        Draft(id: id, path: path, family: family, parent: parent, goal: "", cursor: 0, scroll: 0, createdAt: editedAt, editedAt: editedAt)
    }

    func testGreetingTimeOfDayBuckets() {
        XCTAssertEqual(HomeGreeting.opening(for: makeDate(hour: 4), calendar: utcCalendar), "Good morning.")
        XCTAssertEqual(HomeGreeting.opening(for: makeDate(hour: 11, minute: 59), calendar: utcCalendar), "Good morning.")
        XCTAssertEqual(HomeGreeting.opening(for: makeDate(hour: 12), calendar: utcCalendar), "Good afternoon.")
        XCTAssertEqual(HomeGreeting.opening(for: makeDate(hour: 16, minute: 59), calendar: utcCalendar), "Good afternoon.")
        XCTAssertEqual(HomeGreeting.opening(for: makeDate(hour: 17), calendar: utcCalendar), "Good evening.")
        XCTAssertEqual(HomeGreeting.opening(for: makeDate(hour: 23), calendar: utcCalendar), "Good evening.")
        XCTAssertEqual(HomeGreeting.opening(for: makeDate(hour: 2), calendar: utcCalendar), "Good evening.")
    }

    func testGreetingQuestionsRotateCleanly() {
        let evening = makeDate(hour: 20)
        let first = HomeGreeting.line(for: evening, calendar: utcCalendar, seed: 0)
        let second = HomeGreeting.line(for: evening, calendar: utcCalendar, seed: 1)
        XCTAssertEqual(first.opening, "Good evening.")
        XCTAssertEqual(first.question, HomeGreeting.eveningQuestions[0])
        XCTAssertEqual(second.question, HomeGreeting.eveningQuestions[1])
        XCTAssertTrue(first.full.hasPrefix("Good evening. "))
        XCTAssertTrue(first.question.hasSuffix("?"))
    }

    func testDateLineIncludesWeekdayAndDay() {
        let line = HomeGreeting.dateLine(for: makeDate(hour: 10), locale: Locale(identifier: "en_US"))
        XCTAssertTrue(line.contains("Monday"), line)
        XCTAssertTrue(line.contains("28"), line)
    }

    func testRecentNotesGroupsByFamilyAndLimitsToThree() {
        let t1 = makeDate(hour: 8)
        let t2 = makeDate(hour: 9)
        let t3 = makeDate(hour: 10)
        let t4 = makeDate(hour: 11)
        let t5 = makeDate(hour: 12)

        let drafts = [
            makeDraft(id: "d1", path: "Oldest.md", family: "f1", editedAt: t1),
            makeDraft(id: "d2", path: "Essays/Berlin.md", family: "f2", editedAt: t2),
            makeDraft(id: "d2b", path: "Essays/Berlin — Alternative 2.md", family: "f2", parent: "d2", editedAt: t5),
            makeDraft(id: "d3", path: "Notes.md", family: "f3", editedAt: t3),
            makeDraft(id: "d4", path: "Letter.md", family: "f4", editedAt: t4),
        ]

        let recent = HomeRecentNote.select(from: drafts, limit: 3)
        XCTAssertEqual(recent.map(\.id), ["f2", "f4", "f3"])
        XCTAssertEqual(recent.first?.draft.id, "d2b")
        XCTAssertEqual(recent.first?.branchCount, 1)
        XCTAssertEqual(recent.first?.latestEdit, t5)
        XCTAssertEqual(recent[1].branchCount, 0)
    }

    func testRecentNotesHandlesEmptyWorkspace() {
        XCTAssertTrue(HomeRecentNote.select(from: [], limit: 3).isEmpty)
    }
}
