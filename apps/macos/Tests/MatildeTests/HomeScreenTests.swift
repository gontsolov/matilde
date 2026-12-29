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

    // MARK: Type on the desk

    func testTypingAcceptsPrintableCharacters() {
        XCTAssertEqual(HomeTyping.seed(fromCharacters: "a", modifiers: []), "a")
        XCTAssertEqual(HomeTyping.seed(fromCharacters: "A", modifiers: [.shift]), "A")
        XCTAssertEqual(HomeTyping.seed(fromCharacters: "?", modifiers: [.shift]), "?")
        XCTAssertEqual(HomeTyping.seed(fromCharacters: "7", modifiers: [.numericPad]), "7")
        XCTAssertEqual(HomeTyping.seed(fromCharacters: "é", modifiers: []), "é")
        XCTAssertEqual(HomeTyping.seed(fromCharacters: "é", modifiers: [.capsLock]), "é")
    }

    func testTypingRejectsShortcutsAndControlKeys() {
        // Shortcuts and alternate characters belong to the menu system, not a new note.
        for modifier: NSEvent.ModifierFlags in [.command, .control, .option] {
            XCTAssertNil(HomeTyping.seed(fromCharacters: "a", modifiers: modifier), "\(modifier)")
            XCTAssertNil(HomeTyping.seed(fromCharacters: "a", modifiers: [modifier, .shift]), "\(modifier)")
        }
        // Whitespace, Return, Tab, Escape, Delete and control characters.
        for character in [" ", "\t", "\r", "\n", "\u{1b}", "\u{7f}", "\u{08}"] {
            XCTAssertNil(HomeTyping.seed(fromCharacters: character, modifiers: []), character.debugDescription)
        }
        // Arrows and function keys arrive as Private Use scalars.
        for scalar in [0xF700, 0xF701, 0xF728, 0xF8FF] {
            let character = String(UnicodeScalar(scalar)!)
            XCTAssertNil(HomeTyping.seed(fromCharacters: character, modifiers: []), "U+\(String(scalar, radix: 16))")
        }
        XCTAssertNil(HomeTyping.seed(fromCharacters: "", modifiers: []))
        XCTAssertNil(HomeTyping.seed(fromCharacters: nil, modifiers: []))
        XCTAssertNil(HomeTyping.seed(fromCharacters: "ab", modifiers: []))
    }

    // MARK: Lightweight Home ↔ editor transition

    func testDepartingCardStraightensAndLiftsSubtly() {
        let departing = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: true, reduceMotion: false, phase: .departing)
        XCTAssertEqual(departing.rotation, 0, accuracy: 0.001)
        XCTAssertEqual(departing.scale, HomeChoreography.cardLiftScale, accuracy: 0.001)
        XCTAssertLessThanOrEqual(departing.scale, 1.05, "keep scale subtle and GPU-cheap")
        XCTAssertLessThan(departing.offsetY, 14)
    }

    func testSiblingCardsDropSoftly() {
        let resting = HomeChoreography.cardTransform(angle: 2.4, baseOffsetY: 14, hovered: false, reduceMotion: false, phase: .resting)
        let sibling = HomeChoreography.cardTransform(angle: 2.4, baseOffsetY: 14, hovered: false, reduceMotion: false, phase: .sibling)
        XCTAssertEqual(sibling.rotation, resting.rotation, accuracy: 0.001)
        XCTAssertEqual(sibling.scale, 1, accuracy: 0.001)
        XCTAssertEqual(sibling.offsetY, resting.offsetY + HomeChoreography.siblingDropOffset, accuracy: 0.001)
    }

    func testRestingCardRespectsReduceMotion() {
        let resting = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: false, reduceMotion: true, phase: .resting)
        let calmHover = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: true, reduceMotion: true, phase: .resting)
        XCTAssertEqual(calmHover, resting)
    }

    func testTransitionTimingIsShortAndRespectsReduceMotion() {
        XCTAssertGreaterThanOrEqual(HomeChoreography.duration, 0.14)
        XCTAssertLessThanOrEqual(HomeChoreography.duration, 0.22)
        XCTAssertNil(HomeChoreography.transitionAnimation(reduceMotion: true))
        XCTAssertNotNil(HomeChoreography.transitionAnimation(reduceMotion: false))
        XCTAssertEqual(HomeChoreography.headerOffset(departing: false), 0)
        XCTAssertEqual(HomeChoreography.headerOffset(departing: true), HomeChoreography.headerDropOffset)
        XCTAssertEqual(HomeChoreography.homeArrivalOffset(settled: false), HomeChoreography.arrivalOffset)
        XCTAssertEqual(HomeChoreography.homeArrivalOffset(settled: true), 0)
    }
}
