import SwiftUI
import AppKit
import MatildeKit

/// Quiet time-of-day greeting and date line for the Home screen.
enum HomeGreeting {
    static func phrase(for date: Date = Date(), calendar: Calendar = .current) -> String {
        let hour = calendar.component(.hour, from: date)
        switch hour {
        case 4..<12: return "Good morning."
        case 12..<17: return "Good afternoon."
        default: return "Good evening."
        }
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

/// One entry in the Home screen's Recent grid, representing a draft family by its most recently edited draft.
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
    @ObservedObject private var session: WritingSessionController
    @State private var now = Date()

    init(model: AppModel) {
        self.model = model
        self.session = model.session
    }

    private var recent: [HomeRecentNote] {
        HomeRecentNote.select(from: model.drafts, limit: 3)
    }

    var body: some View {
        GeometryReader { geometry in
            let wide = geometry.size.width >= 660
            ScrollView {
                VStack(spacing: 0) {
                    Spacer(minLength: max(36, (geometry.size.height - 460) * 0.34))
                    VStack(alignment: .leading, spacing: 32) {
                        header
                        if !recent.isEmpty {
                            recentSection(wide: wide)
                        } else {
                            Text("Your desk is clear. Start a note whenever you’re ready.")
                                .font(Font(Paper.body(17, italic: true)))
                                .foregroundStyle(Color(Paper.muted))
                        }
                        if let week = session.week, !week.isEmpty {
                            weekLine(week)
                        }
                    }
                    .frame(maxWidth: 740, alignment: .leading)
                    .padding(.horizontal, 40)
                    Spacer(minLength: 48)
                }
                .frame(maxWidth: .infinity, minHeight: geometry.size.height)
            }
            .scrollIndicators(.hidden)
        }
        .onAppear { now = Date() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            now = Date()
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 20) {
            VStack(alignment: .leading, spacing: 6) {
                Text(HomeGreeting.dateLine(for: now))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Color(Paper.muted))
                Text(HomeGreeting.phrase(for: now))
                    .font(Font(Paper.body(36, weight: 500)))
                    .foregroundStyle(Color(Paper.ink))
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

    @ViewBuilder
    private func recentSection(wide: Bool) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Recent")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(Color(Paper.muted))
            if wide {
                HStack(alignment: .top, spacing: 14) {
                    ForEach(recent) { item in
                        HomeNoteCard(
                            item: item,
                            excerpt: excerpt(for: item.draft),
                            tall: true
                        ) {
                            model.select(item.draft)
                        }
                    }
                }
            } else {
                VStack(spacing: 10) {
                    ForEach(recent) { item in
                        HomeNoteCard(
                            item: item,
                            excerpt: excerpt(for: item.draft),
                            tall: false
                        ) {
                            model.select(item.draft)
                        }
                    }
                }
            }
        }
    }

    private func weekLine(_ week: WritingWeek) -> some View {
        Button {
            session.showWeek()
        } label: {
            HStack(spacing: 7) {
                MatildeIcon.week.image(size: 14)
                Text(WritingSessionCopy.weekSummary(week))
                    .font(.system(size: 12))
            }
            .foregroundStyle(Color(Paper.muted))
            .padding(.top, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(ConversationPointer())
        .help("Open Your Week")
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

private struct HomeNoteCard: View {
    let item: HomeRecentNote
    let excerpt: String
    let tall: Bool
    let open: () -> Void
    @State private var hovered = false
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        var datedDraft = item.draft
        datedDraft.editedAt = item.latestEdit
        let dark = colorScheme == .dark
        let radius: CGFloat = 12
        return Button(action: open) {
            VStack(alignment: .leading, spacing: 8) {
                Text(item.draft.title)
                    .font(Font(Paper.body(17, weight: 600)))
                    .foregroundStyle(Color(Paper.ink))
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                if !excerpt.isEmpty {
                    Text(excerpt)
                        .font(.system(size: 12.5))
                        .foregroundStyle(Color(Paper.muted))
                        .lineSpacing(3)
                        .lineLimit(tall ? 3 : 2)
                        .multilineTextAlignment(.leading)
                }
                Spacer(minLength: tall ? 12 : 6)
                HStack(spacing: 6) {
                    if !item.draft.folder.isEmpty {
                        Text(item.draft.folder)
                            .lineLimit(1)
                    }
                    if item.branchCount > 0 {
                        HStack(spacing: 2) {
                            MatildeIcon.branch.image(size: 12)
                            Text("\(item.branchCount)")
                        }
                    }
                    Spacer(minLength: 4)
                    DraftTimestamp(draft: datedDraft, compact: true).fixedSize()
                }
                .font(.system(size: 11))
                .foregroundStyle(Color(Paper.muted).opacity(0.85))
            }
            .padding(16)
            .frame(maxWidth: .infinity, minHeight: tall ? 142 : 96, alignment: .topLeading)
            .background(
                Color(Paper.elevated),
                in: RoundedRectangle(cornerRadius: radius, style: .continuous)
            )
            .overlay(PaperEdgeHighlight(cornerRadius: radius))
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(Color(Paper.ink).opacity(hovered ? (dark ? 0.18 : 0.14) : (dark ? 0.10 : 0.07)), lineWidth: 1)
            )
            .shadow(
                color: Color(Paper.shadow).opacity(hovered ? (dark ? 0.34 : 0.11) : (dark ? 0.20 : 0.05)),
                radius: hovered ? 12 : 5,
                y: hovered ? 5 : 2
            )
            .offset(y: hovered && !reduceMotion ? -1.5 : 0)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.16), value: hovered)
            .contentShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .background(ConversationPointer())
        .help(item.draft.path + "\n" + DraftDateFormat.details(datedDraft))
    }
}
