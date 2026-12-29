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

    // MARK: Sheet-to-desk choreography

    func testFanCardFrameIsSymmetricAndAccountsForHover() {
        let canvas = CGSize(width: 1000, height: 800)
        let left = HomeChoreography.fanCardFrame(index: 0, count: 3, canvas: canvas, visibleHeight: 240, bleed: 46,
                                                 baseOffsetY: 14, hovered: false, reduceMotion: false)
        let center = HomeChoreography.fanCardFrame(index: 1, count: 3, canvas: canvas, visibleHeight: 240, bleed: 46,
                                                   baseOffsetY: 0, hovered: false, reduceMotion: false)
        let right = HomeChoreography.fanCardFrame(index: 2, count: 3, canvas: canvas, visibleHeight: 240, bleed: 46,
                                                  baseOffsetY: 14, hovered: false, reduceMotion: false)
        XCTAssertEqual(center.midX, canvas.width / 2, accuracy: 0.001)
        XCTAssertEqual(left.minX, canvas.width - right.maxX, accuracy: 0.001)
        XCTAssertEqual(center.height, 286, accuracy: 0.001)

        let hoveredCenter = HomeChoreography.fanCardFrame(index: 1, count: 3, canvas: canvas, visibleHeight: 240, bleed: 46,
                                                          baseOffsetY: 0, hovered: true, reduceMotion: false)
        XCTAssertEqual(hoveredCenter.minY, center.minY - 12, accuracy: 0.001)
    }

    func testFreshSheetFrameCentersAtBottomOfCanvas() {
        let canvas = CGSize(width: 1000, height: 800)
        let frame = HomeChoreography.freshSheetFrame(canvas: canvas)
        XCTAssertEqual(frame.midX, canvas.width / 2, accuracy: 0.001)
        XCTAssertGreaterThan(frame.minY, canvas.height * 0.5)
        XCTAssertLessThanOrEqual(frame.width, 680)
    }

    func testCardTransformHandlesArrivalDepartureAndSiblings() {
        let arriving = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: false,
                                                      reduceMotion: false, settled: false, phase: .resting)
        XCTAssertEqual(arriving.opacity, 0)
        XCTAssertEqual(arriving.offsetY, 14 + HomeChoreography.arrivalCardDrop, accuracy: 0.001)

        let resting = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: false,
                                                     reduceMotion: false, settled: true, phase: .resting)
        XCTAssertEqual(resting.opacity, 1)
        XCTAssertEqual(resting.rotation, -2.4, accuracy: 0.001)
        XCTAssertEqual(resting.offsetY, 14, accuracy: 0.001)

        let departing = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: true,
                                                       reduceMotion: false, settled: true, phase: .departing)
        XCTAssertEqual(departing.opacity, 0, "hidden in fan while HomeFlyingSheet takes over")

        let sibling = HomeChoreography.cardTransform(angle: 2.4, baseOffsetY: 14, hovered: false,
                                                     reduceMotion: false, settled: true, phase: .sibling)
        XCTAssertEqual(sibling.opacity, 0)
        XCTAssertGreaterThan(sibling.offsetY, resting.offsetY)
        XCTAssertGreaterThan(sibling.rotation, 2.4)
    }

    func testAnimationsRespectReduceMotion() {
        XCTAssertNil(HomeChoreography.sheetAnimation(reduceMotion: true))
        XCTAssertNil(HomeChoreography.dissolveAnimation(reduceMotion: true))
        XCTAssertNil(HomeChoreography.arrivalAnimation(reduceMotion: true, staggerIndex: 1))
        XCTAssertNotNil(HomeChoreography.sheetAnimation(reduceMotion: false))
        XCTAssertNotNil(HomeChoreography.dissolveAnimation(reduceMotion: false))
        XCTAssertNotNil(HomeChoreography.arrivalAnimation(reduceMotion: false, staggerIndex: 1))
        XCTAssertGreaterThan(HomeChoreography.cleanupTimeout, HomeChoreography.dissolveDelay + HomeChoreography.dissolveDuration)
    }
}
