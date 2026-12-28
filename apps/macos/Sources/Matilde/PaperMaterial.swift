import SwiftUI
import AppKit

extension Paper {
    private static func material(_ name: String, light: NSColor, dark: NSColor) -> NSColor {
        NSColor(name: NSColor.Name("Matilde.material." + name)) { appearance in
            appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
        }
    }

    /// Slightly lighter warm paper for raised slips (margin cards, stash, palette, session card)
    /// so they read as sheets laid on top of the writing page rather than flat boxes.
    static let elevated = material(
        "elevated",
        light: NSColor(calibratedRed: 0.992, green: 0.986, blue: 0.968, alpha: 1),
        dark: NSColor(calibratedRed: 0.168, green: 0.170, blue: 0.175, alpha: 1)
    )

    /// Warm brown-black shadow tint in light mode so depth reads as paper rather than digital chrome.
    static let shadow = material(
        "shadow",
        light: NSColor(calibratedRed: 0.20, green: 0.13, blue: 0.07, alpha: 1),
        dark: NSColor.black
    )

    /// Subtle top-edge light catch along raised paper slips.
    static let highlight = material(
        "highlight",
        light: NSColor.white.withAlphaComponent(0.75),
        dark: NSColor.white.withAlphaComponent(0.09)
    )
}

/// Deterministic, once-generated laid-paper grain tile (256x256 @ 1:1 pixels).
/// Combines fine organic grain with gentle horizontal paper-fibre variation so it reads as
/// tactile Japanese paper rather than digital noise, at zero per-frame cost.
enum PaperGrainTile {
    static let size = 256

    static let cgImage: CGImage? = {
        let n = size
        var bytes = [UInt8](repeating: 128, count: n * n)
        // Deterministic xorshift32 state.
        var state: UInt32 = 0x5A17_9C3B
        func nextUnit() -> Double {
            state ^= state << 13
            state ^= state >> 17
            state ^= state << 5
            return Double(state) / Double(UInt32.max)
        }
        // Subtle horizontal laid-paper fibre rows (very low frequency).
        var rowBias = [Double](repeating: 0, count: n)
        var running = 0.0
        for y in 0..<n {
            running = running * 0.72 + (nextUnit() - 0.5) * 0.28
            rowBias[y] = running
        }
        for y in 0..<n {
            let fibre = rowBias[y] * 36.0
            for x in 0..<n {
                // Triangular-distributed fine noise (warmer and smoother than uniform noise).
                let fine = (nextUnit() + nextUnit() - 1.0) * 62.0
                let v = 128.0 + fine + fibre
                bytes[y * n + x] = UInt8(max(0, min(255, Int(v.rounded()))))
            }
        }
        let data = Data(bytes)
        guard let provider = CGDataProvider(data: data as CFData) else { return nil }
        return CGImage(
            width: n, height: n,
            bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: n,
            space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent
        )
    }()
}

/// Static window-level paper grain and warm directional desk-lamp light.
/// Lives completely outside the editor's text-storage/invalidation path so typing latency is
/// unaffected, and automatically steps aside under Reduce Transparency or Increase Contrast.
struct PaperTextureOverlay: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        if !reduceTransparency && contrast != .increased {
            let dark = colorScheme == .dark
            ZStack {
                // Barely-there warm directional light: top-left catch, bottom-right warmth.
                LinearGradient(
                    stops: [
                        .init(color: Color.white.opacity(dark ? 0.018 : 0.032), location: 0),
                        .init(color: Color.clear, location: 0.48),
                        .init(color: Color(Paper.shadow).opacity(dark ? 0.05 : 0.024), location: 1)
                    ],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
                if let cgImage = PaperGrainTile.cgImage {
                    Image(decorative: cgImage, scale: 2, orientation: .up)
                        .resizable(resizingMode: .tile)
                        .opacity(dark ? 0.022 : 0.032)
                        .blendMode(.overlay)
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}

/// Soft paper fold between the recessed sidebar and the top writing sheet.
struct SidebarFoldDivider: View {
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let dark = colorScheme == .dark
        HStack(spacing: 0) {
            LinearGradient(
                colors: [
                    Color(Paper.shadow).opacity(0),
                    Color(Paper.shadow).opacity(dark ? 0.22 : 0.05)
                ],
                startPoint: .leading,
                endPoint: .trailing
            )
            .frame(width: 4)
            Rectangle()
                .fill(Color(Paper.ink).opacity(dark ? 0.14 : 0.09))
                .frame(width: 1)
        }
        .frame(width: 5)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Delicate top-edge light catch for raised paper slips (cards, stash, palette, board sheets).
struct PaperEdgeHighlight: View {
    let cornerRadius: CGFloat

    var body: some View {
        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
            .strokeBorder(
                LinearGradient(
                    stops: [
                        .init(color: Color(Paper.highlight), location: 0),
                        .init(color: Color(Paper.highlight).opacity(0), location: 0.24)
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                ),
                lineWidth: 0.75
            )
            .allowsHitTesting(false)
    }
}
