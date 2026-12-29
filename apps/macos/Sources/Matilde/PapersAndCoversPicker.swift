import SwiftUI
import AppKit
import MatildeKit

/// Settings → General: the four paper stocks under the writer's notes, paired with the app
/// cover icon. Picking a paper switches the app live; picking a cover swaps the Dock icon.
struct PapersAndCoversPicker: View {
    @Binding var paper: String
    @Binding var cover: String

    var body: some View {
        let stock = PaperStock.resolved(paper)
        let icon = AppIconChoice.resolved(cover)
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Paper").font(.caption).foregroundStyle(.secondary)
                PaperStockPicker(selection: $paper)
            }
            VStack(alignment: .leading, spacing: 6) {
                Text("Cover").font(.caption).foregroundStyle(.secondary)
                AppIconPicker(selection: $cover)
            }
            HStack(spacing: 6) {
                ProofMarkView(kind: .asterisk, color: stock.spot.color)
                    .frame(width: 9, height: 9)
                Text("\(stock.title) · \(icon.title)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .padding(.top, 1)
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(stock.title) paper, \(icon.title) cover")
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Papers and Covers")
    }
}

/// A row of paper swatches for Settings. Each swatch is a miniature sheet carrying a tiny
/// proof mark in the stock's own spot colour.
struct PaperStockPicker: View {
    @Binding var selection: String

    var body: some View {
        let current = PaperStock.resolved(selection)
        HStack(alignment: .top, spacing: 4) {
            ForEach(PaperStock.allCases) { stock in
                let selected = stock == current
                Button { selection = stock.rawValue } label: {
                    VStack(spacing: 5) {
                        PaperSwatch(stock: stock)
                            .frame(width: 56, height: 70)
                            .padding(5)
                            .background(RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(Color(Paper.accent).opacity(selected ? 0.12 : 0)))
                            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(Color(Paper.accent).opacity(selected ? 0.9 : 0), lineWidth: 2))
                        Text(stock.title).font(.caption).lineLimit(1)
                            .foregroundStyle(selected ? Color.primary : Color.secondary)
                    }
                    .frame(maxWidth: .infinity)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(stock.title), \(stock.note)")
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Paper")
    }
}

/// A miniature paper card: the stock's own sheet colour and ink lines, with a small hand-drawn
/// mark in its spot colour at the corner.
struct PaperSwatch: View {
    let stock: PaperStock

    var body: some View {
        let palette = stock.light
        ZStack(alignment: .bottomTrailing) {
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(palette.background.color)
            VStack(alignment: .leading, spacing: 4) {
                RoundedRectangle(cornerRadius: 1).fill(palette.ink.color.opacity(0.26)).frame(width: 24, height: 2.5)
                RoundedRectangle(cornerRadius: 1).fill(palette.ink.color.opacity(0.14)).frame(width: 32, height: 2)
                RoundedRectangle(cornerRadius: 1).fill(palette.ink.color.opacity(0.14)).frame(width: 20, height: 2)
                Spacer(minLength: 0)
            }
            .padding(.top, 10).padding(.leading, 8)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            ProofMarkView(kind: .asterisk, color: spotColor)
                .frame(width: 12, height: 12)
                .padding(.trailing, 7).padding(.bottom, 7)
        }
        .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous)
            .strokeBorder(palette.ink.color.opacity(0.14), lineWidth: 0.75))
        .shadow(color: palette.shadow.color.opacity(0.18), radius: 2, x: 0, y: 1)
        .accessibilityHidden(true)
    }

    /// The stock's signature spot colour against its own sheet: the vermilion pen mark on
    /// Kinari, indigo on Washi, moss on Tomo and ochre on Sumi.
    private var spotColor: Color {
        let hex = stock == .sumi ? stock.spot.darkHex : stock.spot.hex
        return PaperColor(hex: hex).color
    }
}
