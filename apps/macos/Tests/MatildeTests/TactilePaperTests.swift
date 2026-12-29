import XCTest
import SwiftUI
import AppKit
@testable import Matilde
import MatildeKit

final class TactilePaperTests: XCTestCase {
    // MARK: Torn top edge (deckle)

    func testTornEdgeIsDeterministic() {
        let rect = CGRect(x: 0, y: 0, width: 260, height: 7)
        let first = TornEdgeShape(seed: 42).path(in: rect)
        let second = TornEdgeShape(seed: 42).path(in: rect)
        XCTAssertEqual(first.cgPath, second.cgPath)
        for index in 0...24 {
            XCTAssertEqual(TornEdgeShape.fibre(index, seed: 42), TornEdgeShape.fibre(index, seed: 42))
        }
    }

    func testTornEdgeChangesWithSeedAndStaysInsideTheRect() {
        let rect = CGRect(x: 0, y: 0, width: 260, height: 7)
        let first = TornEdgeShape(seed: 1).path(in: rect)
        let second = TornEdgeShape(seed: 2).path(in: rect)
        XCTAssertNotEqual(first.cgPath, second.cgPath)
        let box = first.boundingRect
        XCTAssertEqual(box.minX, rect.minX, accuracy: 0.001)
        XCTAssertEqual(box.maxX, rect.maxX, accuracy: 0.001)
        XCTAssertGreaterThanOrEqual(box.minY, rect.minY - 0.001)
        XCTAssertLessThanOrEqual(box.maxY, rect.maxY + 0.001)
    }

    func testTornEdgeFibresStayBoundedAndJagged() {
        for seed in UInt64(0)..<8 {
            let fibres = (0...30).map { TornEdgeShape.fibre($0, seed: seed) }
            for fibre in fibres {
                XCTAssertGreaterThanOrEqual(fibre, -1)
                XCTAssertLessThanOrEqual(fibre, 1)
            }
            // A torn edge is not a straight line.
            XCTAssertGreaterThan(fibres.max()! - fibres.min()!, 0.2)
        }
    }

    func testTornEdgeAmplitudeClampsToTinyRectangles() {
        let rect = CGRect(x: 0, y: 0, width: 80, height: 3)
        let path = TornEdgeShape(seed: 7, amplitude: 20).path(in: rect)
        XCTAssertGreaterThanOrEqual(path.boundingRect.minY, rect.minY - 0.001)
        XCTAssertLessThanOrEqual(path.boundingRect.maxY, rect.maxY + 0.001)
    }

    func testTornEdgeEmptyRectProducesNoArea() {
        let path = TornEdgeShape(seed: 1).path(in: .zero)
        XCTAssertEqual(path.boundingRect.width, 0)
        XCTAssertEqual(path.boundingRect.height, 0)
    }

    func testDeckleSeedIsStablePerDraftAndVariesBetweenDrafts() {
        XCTAssertEqual(TornEdgeShape.seed(for: "draft-a"), TornEdgeShape.seed(for: "draft-a"))
        XCTAssertNotEqual(TornEdgeShape.seed(for: "draft-a"), TornEdgeShape.seed(for: "draft-b"))
    }

    // MARK: PaperSound

    func testPaperSoundsAreOffByDefault() {
        let name = "TactilePaperTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defer { defaults.removePersistentDomain(forName: name) }
        XCTAssertNil(defaults.object(forKey: SettingKeys.paperSounds))
        XCTAssertFalse(PaperSound.isEnabled(in: defaults))
        XCTAssertEqual(SettingKeys.paperSounds, "writing.paperSounds")
    }

    func testPaperSoundTogglePersists() {
        let name = "TactilePaperTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defer { defaults.removePersistentDomain(forName: name) }
        XCTAssertFalse(PaperSound.isEnabled(in: defaults))
        PaperSound.setEnabled(true, in: defaults)
        XCTAssertTrue(PaperSound.isEnabled(in: defaults))
        // A second handle to the same suite sees the stored choice.
        XCTAssertTrue(PaperSound.isEnabled(in: UserDefaults(suiteName: name)!))
        PaperSound.setEnabled(false, in: defaults)
        XCTAssertFalse(PaperSound.isEnabled(in: defaults))
    }

    func testEveryCueSynthesizesQuietDeterministicAudio() {
        for cue in PaperSound.Cue.allCases {
            let first = PaperSoundSynthesis.samples(for: cue)
            let second = PaperSoundSynthesis.samples(for: cue)
            XCTAssertFalse(first.isEmpty, "\(cue)")
            XCTAssertEqual(first, second, "\(cue)")
            let peak = first.map { abs($0) }.max() ?? 0
            XCTAssertGreaterThan(peak, 0.005, "\(cue) should be audible")
            XCTAssertLessThan(peak, 0.12, "\(cue) should stay quiet")
            XCTAssertLessThanOrEqual(Double(first.count) / PaperSoundSynthesis.sampleRate, 0.6, "\(cue) should be short")
        }
    }

    // MARK: PaperSheet

    func testPaperSheetMetrics() {
        XCTAssertEqual(PaperSheetMetrics.edgeHighlightWidth, 1)
        XCTAssertGreaterThan(PaperSheetMetrics.lipOffset.width, 0)
        XCTAssertGreaterThan(PaperSheetMetrics.lipOffset.height, 0)
        XCTAssertEqual(PaperSheetMetrics.pressedSink, 1)
        XCTAssertGreaterThan(PaperSheetMetrics.pressAnimation, 0)
    }

    func testPaperSheetShadowsFallDownAndRight() {
        for elevation in PaperSheetElevation.allCases {
            // One lamplight direction: every shadow falls toward the bottom right.
            XCTAssertGreaterThan(elevation.shadowOffset.width, 0, "\(elevation)")
            XCTAssertGreaterThan(elevation.shadowOffset.height, 0, "\(elevation)")
            XCTAssertGreaterThan(elevation.pressedShadowOffset.width, 0, "\(elevation)")
            XCTAssertGreaterThan(elevation.pressedShadowOffset.height, 0, "\(elevation)")
            // Pressing tightens the shadow: closer, smaller and lighter.
            XCTAssertLessThan(elevation.pressedShadowOffset.height, elevation.shadowOffset.height, "\(elevation)")
            XCTAssertLessThan(elevation.pressedShadowRadius, elevation.shadowRadius, "\(elevation)")
            XCTAssertLessThan(elevation.pressedShadowOpacity, elevation.shadowOpacity, "\(elevation)")
        }
    }

    func testHigherElevationCastsADeeperShadow() {
        let ordered: [PaperSheetElevation] = [.resting, .raised, .lifted]
        for (lower, higher) in zip(ordered, ordered.dropFirst()) {
            XCTAssertGreaterThan(higher.shadowRadius, lower.shadowRadius)
            XCTAssertGreaterThan(higher.shadowOpacity, lower.shadowOpacity)
            XCTAssertGreaterThan(higher.shadowOffset.height, lower.shadowOffset.height)
        }
    }

    // MARK: Marked moments

    @MainActor
    func testCheckboxHaloRectMatchesTheTickedGlyph() throws {
        let storage = NSTextStorage()
        let layout = WritingLayoutManager()
        let container = NSTextContainer(containerSize: NSSize(width: 680, height: CGFloat.greatestFiniteMagnitude))
        container.lineFragmentPadding = 5
        storage.addLayoutManager(layout)
        layout.addTextContainer(container)
        storage.setAttributedString(NSAttributedString(string: "- [x] Checked task\n"))
        MarkdownStyler.style(storage)
        var checkboxIndex: Int?
        storage.enumerateAttribute(.replacement, in: NSRange(location: 0, length: storage.length)) { value, range, _ in
            if (value as? String) == "☑" { checkboxIndex = range.location }
        }
        let checkbox = try XCTUnwrap(checkboxIndex)
        layout.ensureLayout(for: container)
        let rect = try XCTUnwrap(layout.checkboxRect(forCharacter: checkbox))
        // Same box the text view draws: the glyph bounds capped at 15 points, centred.
        let glyph = layout.glyphIndexForCharacter(at: checkbox)
        let bounds = layout.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: container)
        let side = min(bounds.width - 1, 15)
        XCTAssertEqual(rect.width, side, accuracy: 0.01)
        XCTAssertEqual(rect.height, side, accuracy: 0.01)
        XCTAssertEqual(rect.midX, bounds.midX, accuracy: 0.01)
        XCTAssertGreaterThan(rect.width, 0)
        XCTAssertLessThanOrEqual(rect.width, 15)
        // The halo never touches the text storage.
        let before = storage.string
        layout.beginHalo(at: checkbox)
        XCTAssertEqual(storage.string, before)
        layout.clearHalo()
        XCTAssertNil(layout.checkboxRect(forCharacter: storage.length))
    }
}

