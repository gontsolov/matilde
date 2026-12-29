import XCTest
import AppKit
@testable import Matilde
import MatildeKit

final class PaperStockTests: XCTestCase {
    private var defaults: UserDefaults!
    private var suiteName: String!

    override func setUp() {
        super.setUp()
        suiteName = "app.matilde.tests.paperstock.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suiteName)
        super.tearDown()
    }

    func testAllFourStocksAreOffered() {
        XCTAssertEqual(PaperStock.allCases, [.kinari, .washi, .tomo, .sumi])
        XCTAssertEqual(Set(PaperStock.allCases.map(\.title)).count, 4)
        XCTAssertEqual(Set(PaperStock.allCases.map(\.note)).count, 4)
        XCTAssertEqual(PaperStock.kinari.spot, .vermilion)
        XCTAssertEqual(PaperStock.washi.spot, .indigo)
        XCTAssertEqual(PaperStock.tomo.spot, .moss)
        XCTAssertEqual(PaperStock.sumi.spot, .ochre)
        for stock in PaperStock.allCases {
            XCTAssertFalse(stock.title.isEmpty)
            XCTAssertFalse(stock.note.isEmpty)
        }
    }

    func testDefaultSelectionIsKinari() {
        XCTAssertEqual(PaperStock.standard, .kinari)
        XCTAssertEqual(PaperStock.stored(in: defaults), .kinari)
        XCTAssertEqual(PaperStock.resolved(nil), .kinari)
        XCTAssertEqual(PaperStockStore(defaults: defaults).stock, .kinari)
    }

    func testChoiceIsPersistedAndUnknownValuesFallBack() {
        for stock in PaperStock.allCases {
            stock.store(in: defaults)
            XCTAssertEqual(defaults.string(forKey: SettingKeys.paperStock), stock.rawValue)
            XCTAssertEqual(PaperStock.stored(in: defaults), stock)
            XCTAssertEqual(PaperStockStore(defaults: defaults).stock, stock)
        }
        for stale in ["", "snow", "Kinari", "indigo", "sumi "] {
            defaults.set(stale, forKey: SettingKeys.paperStock)
            XCTAssertEqual(PaperStock.stored(in: defaults), .kinari, "\(stale)")
        }
        defaults.removeObject(forKey: SettingKeys.paperStock)
        XCTAssertEqual(PaperStock.stored(in: defaults), .kinari)
    }

    func testSelectingAStockUpdatesTheStoreAndPersistsIt() {
        let store = PaperStockStore(defaults: defaults)
        var changes = 0
        let token = NotificationCenter.default.addObserver(forName: .paperStockDidChange, object: store, queue: nil) { _ in changes += 1 }
        defer { NotificationCenter.default.removeObserver(token) }

        store.select(.tomo, in: defaults)
        XCTAssertEqual(store.stock, .tomo)
        XCTAssertEqual(PaperStock.stored(in: defaults), .tomo)
        XCTAssertEqual(changes, 1)

        // Selecting the stock already in use changes nothing and posts nothing.
        store.select(.tomo, in: defaults)
        XCTAssertEqual(changes, 1)

        store.select(.sumi, in: defaults)
        XCTAssertEqual(store.stock, .sumi)
        XCTAssertEqual(changes, 2)
    }

    func testEachStockCarriesItsOwnSignaturePalette() {
        XCTAssertEqual(PaperStock.kinari.light.background.hex, "#f9f6ef")
        XCTAssertEqual(PaperStock.washi.light.background.hex, "#f2f1ed")
        XCTAssertEqual(PaperStock.tomo.light.background.hex, "#fcfaf2")
        XCTAssertEqual(PaperStock.sumi.light.background.hex, "#1c1b18")

        XCTAssertEqual(PaperStock.kinari.light.ink.hex, "#3d4038")
        XCTAssertEqual(PaperStock.washi.light.ink.hex, "#2f3437")
        XCTAssertEqual(PaperStock.tomo.light.ink.hex, "#34322d")
        XCTAssertEqual(PaperStock.sumi.light.ink.hex, "#e6e1d6")

        XCTAssertEqual(PaperStock.kinari.light.accent.hex, "#7a523b")
        XCTAssertEqual(PaperStock.washi.light.accent.hex, "#3b5578")
        XCTAssertEqual(PaperStock.tomo.light.accent.hex, "#48634a")
        XCTAssertEqual(PaperStock.sumi.light.accent.hex, "#c98a5b")
    }

    func testPalettesAreDistinctAcrossStocksAndAppearances() {
        let signatures = PaperStock.allCases.map { stock in
            [stock.light, stock.dark].map { palette in
                [palette.background, palette.ink, palette.muted, palette.accent, palette.sidebar,
                 palette.canvas, palette.underside, palette.elevated].map(\.hex).joined(separator: "|")
            }
        }
        let all = signatures.flatMap { $0 }
        XCTAssertEqual(Set(all).count, PaperStock.allCases.count * 2)
        XCTAssertEqual(Set(PaperStock.allCases.map { $0.light.background.hex }).count, 4)
        XCTAssertEqual(Set(PaperStock.allCases.map { $0.light.accent.hex }).count, 4)
        XCTAssertEqual(Set(PaperStock.allCases.map { $0.light.ink.hex }).count, 4)
    }

    func testEveryStockIsReadableInLightAndDarkAppearances() throws {
        for stock in PaperStock.allCases {
            for palette in [stock.light, stock.dark] {
                let background = palette.background.relativeLuminance
                let ink = palette.ink.relativeLuminance
                let ratio = (max(background, ink) + 0.05) / (min(background, ink) + 0.05)
                XCTAssertGreaterThan(ratio, 7, "\(stock.title) ink should stay crisp on its sheet")
                let accent = palette.accent.relativeLuminance
                let accentRatio = (max(background, accent) + 0.05) / (min(background, accent) + 0.05)
                XCTAssertGreaterThan(accentRatio, 4.5, "\(stock.title) accent should read clearly on its sheet")
            }
        }
        // Light papers stay light, and Sumi stays an evening sheet in both appearances.
        for stock in [PaperStock.kinari, .washi, .tomo] {
            XCTAssertGreaterThan(stock.light.background.relativeLuminance, 0.8, stock.title)
            XCTAssertLessThan(stock.dark.background.relativeLuminance, 0.05, stock.title)
        }
        XCTAssertLessThan(PaperStock.sumi.light.background.relativeLuminance, 0.05)
        XCTAssertLessThan(PaperStock.sumi.dark.background.relativeLuminance, 0.05)
    }

    func testPaperColorsResolveToTheStockInUse() throws {
        let light = try XCTUnwrap(NSAppearance(named: .aqua))
        let dark = try XCTUnwrap(NSAppearance(named: .darkAqua))
        let store = PaperStockStore.shared
        let previous = store.stock
        defer { store.stock = previous }

        for stock in PaperStock.allCases {
            store.stock = stock
            func resolved(_ color: NSColor, _ appearance: NSAppearance) -> NSColor {
                var output = color
                appearance.performAsCurrentDrawingAppearance { output = color.usingColorSpace(.sRGB) ?? color }
                return output
            }
            let expectedLight = stock.palette(dark: false).background.nsColor.usingColorSpace(.sRGB)!
            let actualLight = resolved(Paper.background, light).usingColorSpace(.sRGB)!
            XCTAssertEqual(actualLight.redComponent, expectedLight.redComponent, accuracy: 0.002, "\(stock.title) light paper")
            XCTAssertEqual(actualLight.greenComponent, expectedLight.greenComponent, accuracy: 0.002, "\(stock.title) light paper")
            XCTAssertEqual(actualLight.blueComponent, expectedLight.blueComponent, accuracy: 0.002, "\(stock.title) light paper")

            let expectedDark = stock.palette(dark: true).accent.nsColor.usingColorSpace(.sRGB)!
            let actualDark = resolved(Paper.accent, dark).usingColorSpace(.sRGB)!
            XCTAssertEqual(actualDark.redComponent, expectedDark.redComponent, accuracy: 0.002, "\(stock.title) dark accent")
            XCTAssertEqual(actualDark.greenComponent, expectedDark.greenComponent, accuracy: 0.002, "\(stock.title) dark accent")
            XCTAssertEqual(actualDark.blueComponent, expectedDark.blueComponent, accuracy: 0.002, "\(stock.title) dark accent")
        }
    }
}
