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

    private let canvas = CGSize(width: 1000, height: 800)
    private let cardFrame = CGRect(x: 300, y: 500, width: 300, height: 220)

    func testDepartingCardLiftsStraightAndExpandsIntoCanvas() {
        let start = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: false, reduceMotion: false,
                                                   phase: .departing, lift: 0, fade: 0,
                                                   cardFrame: cardFrame, canvas: canvas)
        XCTAssertEqual(start.rotation, -2.4, accuracy: 0.001)
        XCTAssertEqual(start.scale, 1, accuracy: 0.001)
        XCTAssertEqual(start.offset.width, 0, accuracy: 0.001)
        XCTAssertEqual(start.offset.height, 14, accuracy: 0.001)
        XCTAssertEqual(start.elevation, 0, accuracy: 0.001)
        XCTAssertEqual(start.opacity, 1, accuracy: 0.001)

        let middle = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: false, reduceMotion: false,
                                                    phase: .departing, lift: 0.5, fade: 0.25,
                                                    cardFrame: cardFrame, canvas: canvas)
        XCTAssertEqual(middle.rotation, -1.2, accuracy: 0.001)
        XCTAssertGreaterThan(middle.scale, 1)
        XCTAssertLessThan(middle.scale, HomeChoreography.liftScale(cardFrame: cardFrame, canvas: canvas))
        XCTAssertEqual(middle.elevation, 0.5, accuracy: 0.001)
        XCTAssertEqual(middle.opacity, 0.75, accuracy: 0.001)

        let end = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: false, reduceMotion: false,
                                                 phase: .departing, lift: 1, fade: 1,
                                                 cardFrame: cardFrame, canvas: canvas)
        XCTAssertEqual(end.rotation, 0, accuracy: 0.001)
        XCTAssertEqual(end.scale, HomeChoreography.liftScale(cardFrame: cardFrame, canvas: canvas), accuracy: 0.001)
        XCTAssertGreaterThan(end.scale, 1.5)
        // The card's centre ends at the canvas centre.
        XCTAssertEqual(end.offset.width, canvas.width / 2 - cardFrame.midX, accuracy: 0.001)
        XCTAssertEqual(end.offset.height, canvas.height / 2 - cardFrame.midY, accuracy: 0.001)
        XCTAssertEqual(end.elevation, 1, accuracy: 0.001)
        XCTAssertEqual(end.opacity, 0, accuracy: 0.001)
    }

    func testDepartingCardStartsFromItsHoverPose() {
        let start = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: true, reduceMotion: false,
                                                   phase: .departing, lift: 0, fade: 0,
                                                   cardFrame: cardFrame, canvas: canvas)
        let resting = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: true, reduceMotion: false,
                                                     phase: .resting, lift: 0, fade: 0,
                                                     cardFrame: cardFrame, canvas: canvas)
        // No jump when the click starts the flight from the hovered card.
        XCTAssertEqual(start.rotation, resting.rotation, accuracy: 0.001)
        XCTAssertEqual(start.offset.height, resting.offset.height, accuracy: 0.001)
        XCTAssertLessThan(start.rotation, 0, "hovered tilt is calmer than the resting fan angle")
    }

    func testDepartingCardWithoutAFrameOnlyStraightensAndFades() {
        let end = HomeChoreography.cardTransform(angle: 2.4, baseOffsetY: 14, hovered: false, reduceMotion: true,
                                                 phase: .departing, lift: 1, fade: 1,
                                                 cardFrame: nil, canvas: canvas)
        XCTAssertEqual(end.rotation, 0, accuracy: 0.001)
        XCTAssertEqual(end.scale, 1, accuracy: 0.001)
        XCTAssertEqual(end.offset, CGSize(width: 0, height: 14))
        XCTAssertEqual(HomeChoreography.liftScale(cardFrame: nil, canvas: canvas), 1)
        XCTAssertEqual(HomeChoreography.liftScale(cardFrame: .zero, canvas: canvas), 1)
    }

    func testSiblingCardsDropAwayAndFade() {
        let resting = HomeChoreography.cardTransform(angle: 2.4, baseOffsetY: 14, hovered: false, reduceMotion: false,
                                                     phase: .resting, lift: 0, fade: 0,
                                                     cardFrame: cardFrame, canvas: canvas)
        XCTAssertEqual(resting.rotation, 2.4, accuracy: 0.001)
        XCTAssertEqual(resting.offset.height, 14, accuracy: 0.001)
        XCTAssertEqual(resting.opacity, 1, accuracy: 0.001)

        let dropping = HomeChoreography.cardTransform(angle: 2.4, baseOffsetY: 14, hovered: false, reduceMotion: false,
                                                      phase: .sibling, lift: 1, fade: 1,
                                                      cardFrame: cardFrame, canvas: canvas)
        XCTAssertEqual(dropping.rotation, 2.4, accuracy: 0.001)
        XCTAssertEqual(dropping.scale, 1, accuracy: 0.001)
        XCTAssertEqual(dropping.offset.width, 0, accuracy: 0.001)
        XCTAssertEqual(dropping.offset.height, 14 + HomeChoreography.siblingDrop, accuracy: 0.001)
        XCTAssertEqual(dropping.elevation, 0, accuracy: 0.001)
        XCTAssertEqual(dropping.opacity, 0, accuracy: 0.001)
    }

    func testRestingCardKeepsFanPoseAndCalmsHover() {
        let resting = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: false, reduceMotion: true,
                                                     phase: .resting, lift: 0, fade: 0,
                                                     cardFrame: cardFrame, canvas: canvas)
        XCTAssertEqual(resting.rotation, -2.4, accuracy: 0.001)
        XCTAssertEqual(resting.offset.height, 14, accuracy: 0.001)
        XCTAssertEqual(resting.scale, 1, accuracy: 0.001)
        XCTAssertEqual(resting.opacity, 1, accuracy: 0.001)

        // Reduce Motion never lifts or tilts a card further.
        let calmHover = HomeChoreography.cardTransform(angle: -2.4, baseOffsetY: 14, hovered: true, reduceMotion: true,
                                                       phase: .resting, lift: 0, fade: 0,
                                                       cardFrame: cardFrame, canvas: canvas)
        XCTAssertEqual(calmHover.rotation, -2.4, accuracy: 0.001)
        XCTAssertEqual(calmHover.offset.height, 14, accuracy: 0.001)
    }

    func testGreetingDropsAndFadesDuringDeparture() {
        XCTAssertEqual(HomeChoreography.headerOffset(lift: 0), 0)
        XCTAssertEqual(HomeChoreography.headerOffset(lift: 1), HomeChoreography.greetingDrop)
        XCTAssertEqual(HomeChoreography.headerOpacity(fade: 0), 1)
        XCTAssertEqual(HomeChoreography.headerOpacity(fade: 1), 0)
    }

    func testHomeChoreographyTimingMatchesBoardFlight() {
        // A crisp, tactile transition in the board flight's range; no motion for Reduce Motion.
        XCTAssertGreaterThanOrEqual(HomeChoreography.duration, 0.28)
        XCTAssertLessThanOrEqual(HomeChoreography.duration, 0.34)
        XCTAssertNil(HomeChoreography.liftAnimation(reduceMotion: true))
        XCTAssertNil(HomeChoreography.fadeAnimation(reduceMotion: true))
        XCTAssertNotNil(HomeChoreography.liftAnimation(reduceMotion: false))
        XCTAssertNotNil(HomeChoreography.fadeAnimation(reduceMotion: false))
        XCTAssertLessThan(HomeChoreography.fadeDelay, HomeChoreography.duration)
    }

    func testArrivalSettlesHomeAndDissolvesThePage() {
        XCTAssertEqual(HomeChoreography.arrivalOffset(progress: 0), 16)
        XCTAssertEqual(HomeChoreography.arrivalOffset(progress: 1), 0)
        XCTAssertEqual(HomeChoreography.arrivalPageOpacity(progress: 0), 1)
        XCTAssertEqual(HomeChoreography.arrivalPageOpacity(progress: 1), 0)
        XCTAssertEqual(HomeChoreography.arrivalPageScale(progress: 0), 1, accuracy: 0.0001)
        XCTAssertLessThan(HomeChoreography.arrivalPageScale(progress: 1), 1)
        // Values clamp so clamped progress never overshoots.
        XCTAssertEqual(HomeChoreography.arrivalOffset(progress: -1), 16)
        XCTAssertEqual(HomeChoreography.arrivalPageOpacity(progress: 2), 0)
    }
}
