import SwiftUI
import AppKit
import MatildeKit

/// Quiet time-of-day greeting and date line for the Home screen.
enum HomeGreeting {
    struct Line: Equatable {
        let opening: String
        let question: String
        var full: String { "\(opening) \(question)" }
    }

    static let morningQuestions = [
        "Time to write?",
        "What’s on your mind?",
        "Ready for a quiet page?",
        "Fresh page?",
        "Anything worth keeping today?",
    ]

    static let afternoonQuestions = [
        "Time to write?",
        "What’s on your mind?",
        "Picking up a thought?",
        "Ready for a few quiet minutes?",
        "Anything worth getting on paper?",
    ]

    static let eveningQuestions = [
        "Time to write?",
        "What’s still lingering today?",
        "Winding down with a page?",
        "Anything worth putting down?",
        "A few quiet lines before calling it?",
    ]

    static func opening(for date: Date = Date(), calendar: Calendar = .current) -> String {
        let hour = calendar.component(.hour, from: date)
        switch hour {
        case 4..<12: return "Good morning."
        case 12..<17: return "Good afternoon."
        default: return "Good evening."
        }
    }

    static func questions(for date: Date = Date(), calendar: Calendar = .current) -> [String] {
        let hour = calendar.component(.hour, from: date)
        switch hour {
        case 4..<12: return morningQuestions
        case 12..<17: return afternoonQuestions
        default: return eveningQuestions
        }
    }

    static func line(for date: Date = Date(), calendar: Calendar = .current, seed: Int = 0) -> Line {
        let pool = questions(for: date, calendar: calendar)
        let index = abs(seed) % pool.count
        return Line(opening: opening(for: date, calendar: calendar), question: pool[index])
    }

    static func dateLine(for date: Date = Date(), locale: Locale = .current) -> String {
        date.formatted(
            Date.FormatStyle(locale: locale)
                .weekday(.wide)
                .month(.wide)
                .day()
        )
    }
}

/// One entry in the Home screen's Recent fan, representing a draft family by its most recently edited draft.
struct HomeRecentNote: Identifiable, Equatable {
    let id: String
    let draft: Draft
    let latestEdit: Date?
    let branchCount: Int

    static func select(from drafts: [Draft], limit: Int = 3) -> [HomeRecentNote] {
        guard limit > 0, !drafts.isEmpty else { return [] }
        let grouped = Dictionary(grouping: drafts, by: \.family)
        let items: [HomeRecentNote] = grouped.compactMap { family, members in
            guard let chosen = members.sorted(by: draftOrder).first else { return nil }
            let latest = members.compactMap(\.editedAt).max() ?? chosen.editedAt ?? chosen.createdAt
            return HomeRecentNote(
                id: family,
                draft: chosen,
                latestEdit: latest,
                branchCount: max(0, members.count - 1)
            )
        }
        return Array(items.sorted(by: familyOrder).prefix(limit))
    }

    private static func timestamp(_ draft: Draft) -> Date {
        draft.editedAt ?? draft.createdAt ?? .distantPast
    }

    private static func draftOrder(_ lhs: Draft, _ rhs: Draft) -> Bool {
        let lt = timestamp(lhs), rt = timestamp(rhs)
        if lt != rt { return lt > rt }
        if (lhs.parent == nil) != (rhs.parent == nil) { return lhs.parent == nil }
        return lhs.path.localizedStandardCompare(rhs.path) == .orderedAscending
    }

    private static func familyOrder(_ lhs: HomeRecentNote, _ rhs: HomeRecentNote) -> Bool {
        let lt = lhs.latestEdit ?? .distantPast
        let rt = rhs.latestEdit ?? .distantPast
        if lt != rt { return lt > rt }
        let titleCompare = lhs.draft.title.localizedCaseInsensitiveCompare(rhs.draft.title)
        if titleCompare != .orderedSame { return titleCompare == .orderedAscending }
        return lhs.id < rhs.id
    }
}

/// Quiet arrival screen shown when Matilde opens or when returning Home from a note.
struct HomeView: View {
    @ObservedObject var model: AppModel
    @State private var now = Date()
    @State private var promptSeed = Int.random(in: 0..<1000)
    @State private var hoveredID: String?

    private var recent: [HomeRecentNote] {
        HomeRecentNote.select(from: model.drafts, limit: 3)
    }

    var body: some View {
        GeometryReader { geometry in
            let wide = geometry.size.width >= 660
            let fanHeight = min(250, max(175, geometry.size.height * 0.34))
            VStack(spacing: 0) {
                Spacer(minLength: 48)
                Spacer(minLength: 0)
                header
                    .frame(maxWidth: 860, alignment: .leading)
                    .padding(.horizontal, 48)
                if recent.isEmpty {
                    Text("Your desk is clear. Start a note whenever you’re ready.")
                        .font(Font(Paper.body(17, italic: true)))
                        .foregroundStyle(Color(Paper.muted))
                        .frame(maxWidth: 860, alignment: .leading)
                        .padding(.horizontal, 48)
                        .padding(.top, 28)
                    Spacer(minLength: 48)
                    Spacer(minLength: 0)
                } else if wide {
                    Spacer(minLength: 36)
                    recentFan(availableWidth: geometry.size.width, visibleHeight: fanHeight)
                } else {
                    Spacer(minLength: 28)
                    recentStack
                        .padding(.horizontal, 28)
                        .padding(.bottom, 24)
                }
            }
            .frame(width: geometry.size.width, height: geometry.size.height)
            .clipped()
        }
        .onAppear {
            now = Date()
            promptSeed = Int.random(in: 0..<1000)
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            now = Date()
        }
    }

    private var header: some View {
        let greeting = HomeGreeting.line(for: now, seed: promptSeed)
        return VStack(alignment: .leading, spacing: 22) {
            VStack(alignment: .leading, spacing: 12) {
                Text(HomeGreeting.dateLine(for: now))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Color(Paper.muted))
                (Text(greeting.opening).foregroundStyle(Color(Paper.ink))
                 + Text(" " + greeting.question).foregroundStyle(Color(Paper.muted)))
                    .font(Font(Paper.body(36, weight: 500)))
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 10) {
                HomePrimaryButton(title: "New note", icon: .newDocument, shortcut: "⌘N") {
                    model.newDocument()
                }
                HomeSecondaryButton(title: "Search", icon: .search, shortcut: "⌘K") {
                    CommandPaletteController.shared.toggle()
                }
            }
        }
    }

    private func recentFan(availableWidth: CGFloat, visibleHeight: CGFloat) -> some View {
        let count = recent.count
        let overlap: CGFloat = count == 3 ? 26 : (count == 2 ? 16 : 0)
        let usable = min(availableWidth - 72, 920)
        let cardWidth = min(336, max(230, (usable + overlap * CGFloat(max(0, count - 1))) / CGFloat(max(1, count))))
        // Extra bleed below the bottom edge so tilted sheets stay cleanly cut off with no exposed bottom corners.
        let bleed: CGFloat = 46

        return HStack(alignment: .bottom, spacing: -overlap) {
            ForEach(Array(recent.enumerated()), id: \.element.id) { index, item in
                let pose = fanPose(index: index, count: count)
                let isHovered = hoveredID == item.id
                HomeSheetCard(
                    item: item,
                    excerpt: excerpt(for: item.draft),
                    horizontalPadding: pose.extraHorizontalPadding,
                    hovered: isHovered,
                    rotation: pose.angle,
                    baseOffsetY: pose.offsetY,
                    height: visibleHeight + bleed
                ) {
                    model.select(item.draft)
                }
                .frame(width: cardWidth)
                .zIndex(isHovered ? 10 : pose.zIndex)
                .onHover { inside in
                    if inside {
                        hoveredID = item.id
                    } else if hoveredID == item.id {
                        hoveredID = nil
                    }
                }
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: visibleHeight, alignment: .top)
    }

    private struct FanPose {
        let angle: Double
        let offsetY: CGFloat
        let zIndex: Double
        let extraHorizontalPadding: CGFloat
    }

    private func fanPose(index: Int, count: Int) -> FanPose {
        switch count {
        case 3:
            switch index {
            case 0: return FanPose(angle: -2.4, offsetY: 14, zIndex: 2, extraHorizontalPadding: 0)
            case 1: return FanPose(angle: 0, offsetY: 0, zIndex: 1, extraHorizontalPadding: 10)
            default: return FanPose(angle: 2.4, offsetY: 14, zIndex: 2, extraHorizontalPadding: 0)
            }
        case 2:
            return index == 0
                ? FanPose(angle: -1.6, offsetY: 6, zIndex: 2, extraHorizontalPadding: 0)
                : FanPose(angle: 1.6, offsetY: 6, zIndex: 1, extraHorizontalPadding: 6)
        default:
            return FanPose(angle: 0, offsetY: 0, zIndex: 1, extraHorizontalPadding: 0)
        }
    }

    private var recentStack: some View {
        VStack(spacing: 10) {
            ForEach(recent) { item in
                let isHovered = hoveredID == item.id
                HomeSheetCard(
                    item: item,
                    excerpt: excerpt(for: item.draft),
                    horizontalPadding: 0,
                    hovered: isHovered,
                    rotation: 0,
                    baseOffsetY: 0,
                    height: 104
                ) {
                    model.select(item.draft)
                }
                .onHover { inside in
                    if inside {
                        hoveredID = item.id
                    } else if hoveredID == item.id {
                        hoveredID = nil
                    }
                }
            }
        }
    }

    private func excerpt(for draft: Draft) -> String {
        let goal = draft.goal.trimmingCharacters(in: .whitespacesAndNewlines)
        if !goal.isEmpty {
            return goal.split(whereSeparator: \.isNewline).joined(separator: " ")
        }
        return model.preview(for: draft)
    }
}

private struct HomePrimaryButton: View {
    let title: String
    let icon: MatildeIcon
    let shortcut: String
    let action: () -> Void
    @State private var hovered = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                icon.image(size: 15)
                Text(title).font(.system(size: 13, weight: .medium))
                Text(shortcut)
                    .font(.system(size: 11))
                    .opacity(0.6)
                    .padding(.leading, 2)
            }
            .foregroundStyle(Color(Paper.background))
            .padding(.horizontal, 14)
            .frame(height: 34)
            .background(
                Color(Paper.ink).opacity(hovered ? 0.90 : 1.0),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .shadow(
                color: Color(Paper.shadow).opacity(colorScheme == .dark ? 0.25 : 0.14),
                radius: hovered ? 8 : 4,
                y: hovered ? 3 : 2
            )
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .background(ConversationPointer())
    }
}

private struct HomeSecondaryButton: View {
    let title: String
    let icon: MatildeIcon
    let shortcut: String
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 7) {
                icon.image(size: 14)
                Text(title).font(.system(size: 13, weight: .medium))
                Text(shortcut)
                    .font(.system(size: 11))
                    .foregroundStyle(Color(Paper.muted).opacity(0.75))
                    .padding(.leading, 2)
            }
            .foregroundStyle(Color(Paper.ink).opacity(0.85))
            .padding(.horizontal, 13)
            .frame(height: 34)
            .background(
                Color(Paper.elevated).opacity(hovered ? 1 : 0.78),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .strokeBorder(Color(Paper.ink).opacity(hovered ? 0.14 : 0.08), lineWidth: 1)
            )
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .background(ConversationPointer())
    }
}

private struct HomeSheetCard: View {
    let item: HomeRecentNote
    let excerpt: String
    let horizontalPadding: CGFloat
    let hovered: Bool
    let rotation: Double
    let baseOffsetY: CGFloat
    let height: CGFloat
    let open: () -> Void
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        var datedDraft = item.draft
        datedDraft.editedAt = item.latestEdit
        let dark = colorScheme == .dark
        let radius: CGFloat = 14
        let lift: CGFloat = hovered && !reduceMotion ? -12 : 0

        return Button(action: open) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    DraftTimestamp(draft: datedDraft, compact: true).fixedSize()
                    if !item.draft.folder.isEmpty {
                        Text("·")
                        Text(item.draft.folder).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    if item.branchCount > 0 {
                        HStack(spacing: 2) {
                            MatildeIcon.branch.image(size: 12)
                            Text("\(item.branchCount)")
                        }
                    }
                }
                .font(.system(size: 11))
                .foregroundStyle(Color(Paper.muted).opacity(0.82))

                Text(item.draft.title)
                    .font(Font(Paper.body(18, weight: 600)))
                    .foregroundStyle(Color(Paper.ink))
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)

                if !excerpt.isEmpty {
                    Text(excerpt)
                        .font(.system(size: 13))
                        .foregroundStyle(Color(Paper.muted))
                        .lineSpacing(4)
                        .lineLimit(4)
                        .multilineTextAlignment(.leading)
                }
                Spacer(minLength: 0)
            }
            .padding(.top, 20)
            .padding(.bottom, 16)
            .padding(.horizontal, 22 + horizontalPadding)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .frame(height: height, alignment: .topLeading)
            .background(
                Color(Paper.elevated),
                in: RoundedRectangle(cornerRadius: radius, style: .continuous)
            )
            .overlay(PaperEdgeHighlight(cornerRadius: radius))
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(Color(Paper.ink).opacity(hovered ? (dark ? 0.20 : 0.14) : (dark ? 0.11 : 0.08)), lineWidth: 1)
            )
            .shadow(
                color: Color(Paper.shadow).opacity(hovered ? (dark ? 0.40 : 0.14) : (dark ? 0.24 : 0.075)),
                radius: hovered ? 18 : 10,
                y: hovered ? 8 : 3
            )
            .contentShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
        }
        .buttonStyle(.plain)
        .background(ConversationPointer())
        .rotationEffect(.degrees(hovered && !reduceMotion ? rotation * 0.45 : rotation), anchor: .bottom)
        .offset(y: baseOffsetY + lift)
        .animation(reduceMotion ? nil : .spring(response: 0.28, dampingFraction: 0.82), value: hovered)
        .help(item.draft.path + "\n" + DraftDateFormat.details(datedDraft))
    }
}
