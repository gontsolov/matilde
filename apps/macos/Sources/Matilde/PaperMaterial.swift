import SwiftUI
import AppKit

extension Paper {
    private static func material(_ name: String, light: NSColor, dark: NSColor) -> NSColor {
        NSColor(name: NSColor.Name("Matilde.material." + name)) { appearance in
            appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
        }
    }

    /// Crisp warm paper for raised slips (margin cards, stash, palette, session card)
    /// so they read as sheets laid on top of the writing page rather than flat boxes.
    static let elevated = material(
        "elevated",
        light: NSColor(calibratedRed: 0.996, green: 0.992, blue: 0.980, alpha: 1),
        dark: NSColor(calibratedRed: 0.178, green: 0.180, blue: 0.186, alpha: 1)
    )

    /// Warm brown-black shadow tint in light mode so depth reads as paper rather than digital chrome.
    static let shadow = material(
        "shadow",
        light: NSColor(calibratedRed: 0.22, green: 0.14, blue: 0.07, alpha: 1),
        dark: NSColor.black
    )

    /// Subtle top-edge light catch along raised paper slips.
    static let highlight = material(
        "highlight",
        light: NSColor.white.withAlphaComponent(0.85),
        dark: NSColor.white.withAlphaComponent(0.11)
    )
}

/// Deterministic, once-generated laid-paper grain tiles (256x256 @ 2x) in premultiplied RGBA.
/// Uses normal alpha compositing with warm umber/cream pigments instead of overlay blending,
/// because overlay math collapses to <1/255 on bright ivory paper. Combines:
///  - soft low-frequency paper tooth (gentle organic undulation across the sheet)
///  - fine warm cotton/washi fibre grain and delicate horizontal laid lines
///  - occasional natural warm paper flecks
enum PaperGrainTile {
    static let size = 256

    static let light: CGImage? = makeTile(dark: false)
    static let dark: CGImage? = makeTile(dark: true)

    private static func makeTile(dark: Bool) -> CGImage? {
        let n = size
        var state: UInt32 = dark ? 0x3D8A_7F21 : 0x5A17_9C3B
        func nextUnit() -> Double {
            state ^= state << 13
            state ^= state >> 17
            state ^= state << 5
            return Double(state) / Double(UInt32.max)
        }

        // Low-frequency seamless 16x16 value noise grid for gentle organic paper tooth.
        let grid = 16
        var coarse = [Double](repeating: 0, count: grid * grid)
        for i in 0..<coarse.count {
            coarse[i] = nextUnit() * 2.0 - 1.0
        }
        func sampleCoarse(x: Int, y: Int) -> Double {
            let fx = Double(x) / Double(n) * Double(grid)
            let fy = Double(y) / Double(n) * Double(grid)
            let x0 = Int(fx) % grid
            let y0 = Int(fy) % grid
            let x1 = (x0 + 1) % grid
            let y1 = (y0 + 1) % grid
            let tx = fx - floor(fx)
            let ty = fy - floor(fy)
            let sx = tx * tx * (3.0 - 2.0 * tx)
            let sy = ty * ty * (3.0 - 2.0 * ty)
            let c00 = coarse[y0 * grid + x0]
            let c10 = coarse[y0 * grid + x1]
            let c01 = coarse[y1 * grid + x0]
            let c11 = coarse[y1 * grid + x1]
            let top = c00 + (c10 - c00) * sx
            let bottom = c01 + (c11 - c01) * sx
            return top + (bottom - top) * sy
        }

        // Subtle horizontal laid-paper fibre rows.
        var rowBias = [Double](repeating: 0, count: n)
        var running = 0.0
        for y in 0..<n {
            running = running * 0.68 + (nextUnit() - 0.5) * 0.32
            let laidLine = (y % 8 == 0) ? -0.18 : 0.0
            rowBias[y] = running + laidLine
        }

        // Premultiplied RGBA bytes.
        var rgba = [UInt8](repeating: 0, count: n * n * 4)
        for y in 0..<n {
            let fibre = rowBias[y]
            for x in 0..<n {
                let fine = (nextUnit() + nextUnit() - 1.0) // [-1, 1], triangular
                let tooth = sampleCoarse(x: x, y: y)       // [-1, 1], smooth
                let fleckRoll = nextUnit()
                // Rare tiny warm mulberry/cotton flecks (~0.4% of pixels).
                let fleck: Double = fleckRoll < 0.004 ? -1.35 : 0.0

                let signal = fine * 0.52 + tooth * 0.34 + fibre * 0.28 + fleck

                let r: Double, g: Double, b: Double, a: Double
                if dark {
                    if signal >= 0 {
                        // Warm chalky tooth on dark slate paper.
                        r = 232; g = 220; b = 200
                        a = min(1.0, signal * 0.048)
                    } else {
                        // Subtle deep pits.
                        r = 8; g = 7; b = 6
                        a = min(1.0, -signal * 0.065)
                    }
                } else {
                    if signal < 0 {
                        // Warm sepia/umber paper fibre & flecks on ivory paper.
                        r = 118; g = 88; b = 56
                        a = min(1.0, -signal * 0.062)
                    } else {
                        // Soft warm-white paper catch.
                        r = 255; g = 253; b = 247
                        a = min(1.0, signal * 0.055)
                    }
                }

                let idx = (y * n + x) * 4
                rgba[idx] = UInt8(max(0, min(255, Int((r * a).rounded()))))
                rgba[idx + 1] = UInt8(max(0, min(255, Int((g * a).rounded()))))
                rgba[idx + 2] = UInt8(max(0, min(255, Int((b * a).rounded()))))
                rgba[idx + 3] = UInt8(max(0, min(255, Int((a * 255.0).rounded()))))
            }
        }

        let data = Data(rgba)
        guard let provider = CGDataProvider(data: data as CFData) else { return nil }
        return CGImage(
            width: n, height: n,
            bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: n * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
        )
    }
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
                // Soft directional daylight: warm top-left catch, gentle bottom-right warmth.
                LinearGradient(
                    stops: [
                        .init(color: Color.white.opacity(dark ? 0.032 : 0.16), location: 0),
                        .init(color: Color.clear, location: 0.44),
                        .init(color: Color(Paper.shadow).opacity(dark ? 0.14 : 0.048), location: 1)
                    ],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
                if let cgImage = dark ? PaperGrainTile.dark : PaperGrainTile.light {
                    Image(decorative: cgImage, scale: 2, orientation: .up)
                        .resizable(resizingMode: .tile)
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}

/// Soft notebook-spine fold between the recessed sidebar and the top writing sheet.
struct SidebarFoldDivider: View {
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let dark = colorScheme == .dark
        HStack(spacing: 0) {
            LinearGradient(
                stops: [
                    .init(color: Color(Paper.shadow).opacity(0), location: 0),
                    .init(color: Color(Paper.shadow).opacity(dark ? 0.05 : 0.012), location: 0.55),
                    .init(color: Color(Paper.shadow).opacity(dark ? 0.18 : 0.055), location: 1)
                ],
                startPoint: .leading,
                endPoint: .trailing
            )
            .frame(width: 9)
            Rectangle()
                .fill(Color(Paper.shadow).opacity(dark ? 0.20 : 0.09))
                .frame(width: 1)
        }
        .frame(width: 10)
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
                        .init(color: Color(Paper.highlight).opacity(0), location: 0.28)
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                ),
                lineWidth: 0.75
            )
            .allowsHitTesting(false)
    }
}
