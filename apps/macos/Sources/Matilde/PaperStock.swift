import SwiftUI
import AppKit
import Observation

/// A colour in the paper palette, stored as sRGB components so palettes can be compared,
/// previewed in Settings and converted to `NSColor` or SwiftUI `Color` without losing precision.
struct PaperColor: Equatable, Hashable {
    let red: Double
    let green: Double
    let blue: Double
    let alpha: Double

    init(_ red: Double, _ green: Double, _ blue: Double, _ alpha: Double = 1) {
        self.red = red; self.green = green; self.blue = blue; self.alpha = alpha
    }

    init(hex: UInt32, alpha: Double = 1) {
        self.init(Double((hex >> 16) & 0xFF) / 255,
                  Double((hex >> 8) & 0xFF) / 255,
                  Double(hex & 0xFF) / 255,
                  alpha)
    }

    var nsColor: NSColor { NSColor(srgbRed: red, green: green, blue: blue, alpha: alpha) }
    var color: Color { Color(.sRGB, red: red, green: green, blue: blue, opacity: alpha) }

    /// The colour's sRGB hex, without alpha: handy for comparing stocks and for swatches.
    var hex: String {
        func channel(_ value: Double) -> Int { Int((min(1, max(0, value)) * 255).rounded()) }
        return String(format: "#%02x%02x%02x", channel(red), channel(green), channel(blue))
    }

    var relativeLuminance: Double {
        func linear(_ value: Double) -> Double {
            value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }
}

/// One token of the paper palette. `Paper` exposes each as an adaptive `NSColor` that reads
/// the stock in use, so call sites never touch a stock directly.
enum PaperToken: String, CaseIterable {
    case background, ink, muted, accent, sidebar, canvas, underside, codeBackground, elevated, shadow, highlight
}

/// A complete palette for one paper stock in one appearance (light or dark).
struct PaperPalette: Equatable {
    let background: PaperColor
    let ink: PaperColor
    let muted: PaperColor
    let accent: PaperColor
    let sidebar: PaperColor
    let canvas: PaperColor
    let underside: PaperColor
    let codeBackground: PaperColor
    let elevated: PaperColor
    let shadow: PaperColor
    let highlight: PaperColor

    func color(_ token: PaperToken) -> PaperColor {
        switch token {
        case .background: return background
        case .ink: return ink
        case .muted: return muted
        case .accent: return accent
        case .sidebar: return sidebar
        case .canvas: return canvas
        case .underside: return underside
        case .codeBackground: return codeBackground
        case .elevated: return elevated
        case .shadow: return shadow
        case .highlight: return highlight
        }
    }

    func nsColor(_ token: PaperToken) -> NSColor { color(token).nsColor }
}

/// The four paper stocks a writer can lay under their notes. Each carries its own sheet, ink
/// and accent; Kinari is the original warm ivory and the default. Sumi is an evening sheet
/// that stays ink-dark in either appearance.
enum PaperStock: String, CaseIterable, Identifiable {
    case kinari
    case washi
    case tomo
    case sumi

    static let standard: PaperStock = .kinari
    var id: String { rawValue }

    var title: String {
        switch self {
        case .kinari: return "Kinari"
        case .washi: return "Washi"
        case .tomo: return "Tomo"
        case .sumi: return "Sumi"
        }
    }

    /// A quiet one-line descriptor for accessibility and the Settings pairing caption.
    var note: String {
        switch self {
        case .kinari: return "Warm ivory"
        case .washi: return "Warm gray fibre"
        case .tomo: return "Pale cream"
        case .sumi: return "Evening ink"
        }
    }

    /// The spot colour that signs this stock: the vermilion pen mark, deep indigo, botanical
    /// moss or muted ochre. Used for swatch marks and the Settings proof marks.
    var spot: SpotColor {
        switch self {
        case .kinari: return .vermilion
        case .washi: return .indigo
        case .tomo: return .moss
        case .sumi: return .ochre
        }
    }

    /// A stored value, or the default when it is missing or no longer offered.
    static func resolved(_ rawValue: String?) -> PaperStock {
        rawValue.flatMap(PaperStock.init(rawValue:)) ?? .standard
    }

    static func stored(in defaults: UserDefaults = .standard) -> PaperStock {
        resolved(defaults.string(forKey: SettingKeys.paperStock))
    }

    func store(in defaults: UserDefaults = .standard) {
        defaults.set(rawValue, forKey: SettingKeys.paperStock)
    }

    func palette(dark: Bool) -> PaperPalette { dark ? self.dark : light }

    /// The palette that fits the given appearance. Sumi's two palettes are both dark sheets.
    func palette(for appearance: NSAppearance) -> PaperPalette {
        palette(dark: appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua)
    }

    // MARK: Palettes

    /// The sheet as it looks in a light appearance (or, for Sumi, its signature evening sheet).
    var light: PaperPalette {
        switch self {
        case .kinari:
            return PaperPalette(
                background: PaperColor(hex: 0xf9f6ef),
                ink: PaperColor(hex: 0x3d4038),
                muted: PaperColor(hex: 0x7a7a6e),
                accent: PaperColor(hex: 0x7a523b),
                sidebar: PaperColor(hex: 0xf4f2ee),
                canvas: PaperColor(hex: 0xe9e9e3),
                underside: PaperColor(hex: 0xf3efe6),
                codeBackground: PaperColor(0, 0, 0, 0.04),
                elevated: PaperColor(hex: 0xfefdfa),
                shadow: PaperColor(hex: 0x382412),
                highlight: PaperColor(1, 1, 1, 0.85)
            )
        case .washi:
            return PaperPalette(
                background: PaperColor(hex: 0xf2f1ed),
                ink: PaperColor(hex: 0x2f3437),
                muted: PaperColor(hex: 0x6e7478),
                accent: PaperColor(hex: 0x3b5578),
                sidebar: PaperColor(hex: 0xeceae5),
                canvas: PaperColor(hex: 0xe2e1dc),
                underside: PaperColor(hex: 0xebe9e3),
                codeBackground: PaperColor(0.18, 0.2, 0.22, 0.06),
                elevated: PaperColor(hex: 0xfbfaf7),
                shadow: PaperColor(hex: 0x1f2428),
                highlight: PaperColor(1, 1, 1, 0.8)
            )
        case .tomo:
            return PaperPalette(
                background: PaperColor(hex: 0xfcfaf2),
                ink: PaperColor(hex: 0x34322d),
                muted: PaperColor(hex: 0x77746a),
                accent: PaperColor(hex: 0x48634a),
                sidebar: PaperColor(hex: 0xf6f4ea),
                canvas: PaperColor(hex: 0xefede2),
                underside: PaperColor(hex: 0xf6f2e6),
                codeBackground: PaperColor(0, 0, 0, 0.035),
                elevated: PaperColor(hex: 0xfffff9),
                shadow: PaperColor(hex: 0x2a2618),
                highlight: PaperColor(1, 1, 1, 0.88)
            )
        case .sumi:
            return PaperPalette(
                background: PaperColor(hex: 0x1c1b18),
                ink: PaperColor(hex: 0xe6e1d6),
                muted: PaperColor(hex: 0xa29b8c),
                accent: PaperColor(hex: 0xc98a5b),
                sidebar: PaperColor(hex: 0x181714),
                canvas: PaperColor(hex: 0x121110),
                underside: PaperColor(hex: 0x262420),
                codeBackground: PaperColor(1, 1, 1, 0.07),
                elevated: PaperColor(hex: 0x25221d),
                shadow: PaperColor(0, 0, 0, 1),
                highlight: PaperColor(1, 1, 1, 0.09)
            )
        }
    }

    /// The sheet as it looks in a dark appearance.
    var dark: PaperPalette {
        switch self {
        case .kinari:
            return PaperPalette(
                background: PaperColor(hex: 0x212222),
                ink: PaperColor(hex: 0xdedddb),
                muted: PaperColor(hex: 0x9e9fa1),
                accent: PaperColor(hex: 0xb0a699),
                sidebar: PaperColor(hex: 0x1b1b1c),
                canvas: PaperColor(hex: 0x161617),
                underside: PaperColor(hex: 0x2e2e2f),
                codeBackground: PaperColor(1, 1, 1, 0.06),
                elevated: PaperColor(hex: 0x2d2e2f),
                shadow: PaperColor(0, 0, 0, 1),
                highlight: PaperColor(1, 1, 1, 0.11)
            )
        case .washi:
            return PaperPalette(
                background: PaperColor(hex: 0x1b1e21),
                ink: PaperColor(hex: 0xe3e7ea),
                muted: PaperColor(hex: 0x98a1a8),
                accent: PaperColor(hex: 0x8aa6c9),
                sidebar: PaperColor(hex: 0x17191c),
                canvas: PaperColor(hex: 0x131518),
                underside: PaperColor(hex: 0x24282c),
                codeBackground: PaperColor(1, 1, 1, 0.06),
                elevated: PaperColor(hex: 0x23272b),
                shadow: PaperColor(0, 0, 0, 1),
                highlight: PaperColor(1, 1, 1, 0.11)
            )
        case .tomo:
            return PaperPalette(
                background: PaperColor(hex: 0x191a17),
                ink: PaperColor(hex: 0xe8e6dc),
                muted: PaperColor(hex: 0x9c9a8f),
                accent: PaperColor(hex: 0x8fac8f),
                sidebar: PaperColor(hex: 0x151613),
                canvas: PaperColor(hex: 0x111210),
                underside: PaperColor(hex: 0x22241f),
                codeBackground: PaperColor(1, 1, 1, 0.06),
                elevated: PaperColor(hex: 0x21231e),
                shadow: PaperColor(0, 0, 0, 1),
                highlight: PaperColor(1, 1, 1, 0.1)
            )
        case .sumi:
            return PaperPalette(
                background: PaperColor(hex: 0x161513),
                ink: PaperColor(hex: 0xe6e1d6),
                muted: PaperColor(hex: 0x9a9385),
                accent: PaperColor(hex: 0xc98a5b),
                sidebar: PaperColor(hex: 0x131210),
                canvas: PaperColor(hex: 0x0e0d0c),
                underside: PaperColor(hex: 0x201e1a),
                codeBackground: PaperColor(1, 1, 1, 0.07),
                elevated: PaperColor(hex: 0x201e1a),
                shadow: PaperColor(0, 0, 0, 1),
                highlight: PaperColor(1, 1, 1, 0.08)
            )
        }
    }
}

/// The stock in use, observable so SwiftUI views reading `Paper` colours redraw the moment a
/// writer picks another paper in Settings. AppKit views that cache resolved colours listen
/// for `.paperStockDidChange`.
@Observable
final class PaperStockStore {
    static let shared = PaperStockStore()

    var stock: PaperStock {
        didSet {
            guard oldValue != stock else { return }
            NotificationCenter.default.post(name: .paperStockDidChange, object: self)
        }
    }

    init(defaults: UserDefaults = .standard) {
        stock = PaperStock.stored(in: defaults)
    }

    /// Persists the choice and switches the app's paper live.
    func select(_ newStock: PaperStock, in defaults: UserDefaults = .standard) {
        newStock.store(in: defaults)
        stock = newStock
    }
}

extension Notification.Name {
    static let paperStockDidChange = Notification.Name("Matilde.paperStockDidChange")
}

extension Paper {
    private static let paletteColors: [PaperToken: NSColor] = {
        var colors: [PaperToken: NSColor] = [:]
        for token in PaperToken.allCases {
            colors[token] = NSColor(name: NSColor.Name("Matilde.paper." + token.rawValue)) { appearance in
                PaperStockStore.shared.stock.palette(for: appearance).nsColor(token)
            }
        }
        return colors
    }()

    /// Resolves a palette token against the stock in use. Reading the store here also makes
    /// every SwiftUI body that draws with a `Paper` colour observe stock changes.
    private static func token(_ token: PaperToken) -> NSColor {
        _ = PaperStockStore.shared.stock
        return paletteColors[token] ?? .textBackgroundColor
    }

    static var background: NSColor { token(.background) }
    static var ink: NSColor { token(.ink) }
    static var muted: NSColor { token(.muted) }
    static var accent: NSColor { token(.accent) }
    static var sidebar: NSColor { token(.sidebar) }
    static var canvas: NSColor { token(.canvas) }
    static var underside: NSColor { token(.underside) }
    static var codeBackground: NSColor { token(.codeBackground) }

    /// Crisp paper for raised slips (margin cards, stash, palette, session card)
    /// so they read as sheets laid on top of the writing page rather than flat boxes.
    static var elevated: NSColor { token(.elevated) }

    /// Warm brown-black shadow tint in light mode so depth reads as paper rather than digital chrome.
    static var shadow: NSColor { token(.shadow) }

    /// Subtle top-edge light catch along raised paper slips.
    static var highlight: NSColor { token(.highlight) }

    /// Whether the sheet in use is dark for the given SwiftUI colour scheme. Sumi stays dark
    /// even when the system is in a light appearance, so grain and folds follow the sheet's
    /// own tone rather than the system appearance alone.
    static func isDarkSheet(in scheme: ColorScheme) -> Bool {
        let dark = scheme == .dark
        if dark { return true }
        return PaperStockStore.shared.stock.palette(dark: false).background.relativeLuminance < 0.4
    }
}
