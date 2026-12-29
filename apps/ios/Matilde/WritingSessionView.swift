import SwiftUI
import UIKit
import Observation
import MatildeKit

/// UI-32: writing sessions on iPhone. The accounting, word counting, history and copy are shared
/// with the Mac (MatildeKit `Sessions/`); history stays in this device's workspace database.
@MainActor
@Observable
final class WritingSessionController {
    struct Source {
        let workspace: Workspace
        let draftID: String
        let title: String
        let text: String
    }

    private(set) var isActive = false
    /// Read only by the small progress views, so the per-second tick redraws nothing else.
    private(set) var session: WritingSession?
    private(set) var now = Date()
    var summary: WritingSessionRecord?
    var startVisible = false
    var weekVisible = false
    private(set) var week: WritingWeek?
    var errorMessage: String?

    /// The open note, set by its editor.
    @ObservationIgnored var source: (() -> Source?)?
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var workspace: Workspace?

    private static let goalKindKey = "writingSession.goalKind"
    private static let goalValueKey = "writingSession.goalValue"
    var lastGoal: SessionGoal {
        SessionGoal(kind: UserDefaults.standard.string(forKey: Self.goalKindKey) ?? "none",
                    value: UserDefaults.standard.integer(forKey: Self.goalValueKey))
    }

    func toggle() {
        if isActive { end() } else { summary = nil; startVisible = true }
    }

    func start(goal: SessionGoal) {
        guard !isActive, let source = source?() else { return }
        startVisible = false
        UserDefaults.standard.set(goal.kind, forKey: Self.goalKindKey)
        UserDefaults.standard.set(goal.value, forKey: Self.goalValueKey)
        workspace = source.workspace
        now = Date()
        session = WritingSession(goal: goal, startedAt: now, draftID: source.draftID, title: source.title,
                                 words: WordCount.count(source.text))
        isActive = true
        startTimer()
    }

    func end() {
        guard isActive else { return }
        capture()
        timer?.invalidate(); timer = nil
        let record = session?.finish(at: Date())
        session = nil; isActive = false
        if let record, record.isWorthKeeping {
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            if let workspace {
                do { try workspace.saveWritingSession(record) } catch { errorMessage = error.localizedDescription }
            }
        }
        reloadWeek()
        summary = record
    }

    func capture() {
        guard isActive, var current = session, let source = source?() else { return }
        current.record(draftID: source.draftID, title: source.title, words: WordCount.count(source.text))
        if current != session { session = current }
    }

    /// Time with the app in the background doesn't count as writing time.
    func scenePhaseChanged(_ phase: ScenePhase) {
        guard isActive, var current = session else { return }
        if phase == .active {
            guard current.isPaused else { return }
            current.resume(at: Date()); session = current; startTimer()
        } else if !current.isPaused {
            capture()
            current = session ?? current
            current.pause(at: Date()); session = current
            timer?.invalidate(); timer = nil
        }
    }

    func showWeek(workspace: Workspace?) {
        if let workspace { self.workspace = workspace }
        reloadWeek()
        let covered = summary != nil || startVisible
        summary = nil; startVisible = false
        guard covered else { weekVisible = true; return }
        // One sheet at a time: let the summary or start sheet leave first.
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(450))
            self?.weekVisible = true
        }
    }

    func reloadWeek() {
        guard let workspace else { week = nil; return }
        week = try? workspace.writingWeek()
    }

    private func startTimer() {
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
    }

    private func tick() {
        guard isActive else { return }
        now = Date()
        capture()
        if case .minutes = session?.goal, session?.goalReached(at: now) == true { end() }
    }
}

/// The note toolbar's session button: the hourglass when idle, a small ring during a session.
struct SessionToolbarButton: View {
    @Environment(WritingSessionController.self) private var sessions
    @State private var confirmingEnd = false

    var body: some View {
        Button {
            if sessions.isActive { confirmingEnd = true } else { sessions.toggle() }
        } label: {
            if sessions.isActive {
                SessionProgressLabel()
            } else {
                Label {
                    Text("Writing Session")
                } icon: {
                    Image("SessionHourglass").resizable().scaledToFit().frame(width: 22, height: 22)
                }
            }
        }
        .accessibilityLabel(sessions.isActive ? WritingSessionCopy.endTitle : "Writing session")
        .confirmationDialog(WritingSessionCopy.endTitle, isPresented: $confirmingEnd, titleVisibility: .hidden) {
            Button(WritingSessionCopy.end) { sessions.end() }
        }
    }
}

/// The ring and its short text ("24 min left", "140 of 300 words"); the only view that ticks.
private struct SessionProgressLabel: View {
    @Environment(WritingSessionController.self) private var sessions

    var body: some View {
        if let session = sessions.session {
            HStack(spacing: 6) {
                SessionRing(progress: session.progress(at: sessions.now))
                Text(WritingSessionCopy.progress(session, at: sessions.now))
                    .font(.footnote.monospacedDigit())
                    .foregroundStyle(Paper.muted)
                    .lineLimit(1)
            }
            .fixedSize()
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(WritingSessionCopy.endTitle)
            .accessibilityValue(WritingSessionCopy.accessibilityProgress(session, at: sessions.now))
        }
    }
}

struct SessionRing: View {
    let progress: Double?
    var size: CGFloat = 16
    var body: some View {
        ZStack {
            Circle().stroke(Paper.ink.opacity(0.12), lineWidth: 1.5)
            if let progress {
                Circle().trim(from: 0, to: max(0.02, min(1, progress)))
                    .stroke(Paper.accent.opacity(0.85), style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            } else {
                Circle().fill(Paper.accent.opacity(0.7)).frame(width: size * 0.3, height: size * 0.3)
            }
        }.frame(width: size, height: size)
    }
}

/// Choose a goal, or none, and begin.
struct SessionStartSheet: View {
    @Environment(WritingSessionController.self) private var sessions
    @Environment(NoteLibrary.self) private var library
    @State private var kind = "none"
    @State private var minutes = 25
    @State private var words = 300

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("Goal", selection: $kind) {
                        Text(WritingSessionCopy.noGoal).tag("none")
                        Text(WritingSessionCopy.timeGoal).tag("minutes")
                        Text(WritingSessionCopy.wordGoal).tag("words")
                    }
                    .pickerStyle(.segmented)
                    if kind == "minutes" {
                        Stepper(value: $minutes, in: SessionGoal.minuteRange, step: 5) {
                            Text("\(minutes) min").monospacedDigit()
                        }
                        presets(SessionGoal.minutePresets, selection: $minutes) { "\($0) min" }
                    } else if kind == "words" {
                        Stepper(value: $words, in: SessionGoal.wordRange, step: 50) {
                            Text("+\(words) words").monospacedDigit()
                        }
                        presets(SessionGoal.wordPresets, selection: $words) { "+\($0)" }
                    }
                } footer: {
                    Text("Comments step aside and Matilde stays quiet until you ask.")
                }
                Section {
                    Button { sessions.showWeek(workspace: library.workspace) } label: {
                        Label {
                            Text(WritingSessionCopy.weekTitle)
                        } icon: {
                            Image("SessionWeek").resizable().scaledToFit().frame(width: 22, height: 22)
                        }
                    }
                }
            }
            .scrollIndicators(.hidden)
            .navigationTitle(WritingSessionCopy.setupTitle)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", role: .cancel) { sessions.startVisible = false }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(WritingSessionCopy.start) { sessions.start(goal: chosenGoal) }
                }
            }
        }
        .onAppear {
            let last = sessions.lastGoal
            kind = last.kind
            switch last {
            case .minutes(let value): minutes = value
            case .words(let value): words = value
            case .none: break
            }
        }
    }

    private var chosenGoal: SessionGoal {
        switch kind {
        case "minutes": .custom(minutes: minutes)
        case "words": .custom(words: words)
        default: .none
        }
    }

    private func presets(_ values: [Int], selection: Binding<Int>, label: @escaping (Int) -> String) -> some View {
        HStack(spacing: 8) {
            ForEach(values, id: \.self) { value in
                Button(label(value)) { selection.wrappedValue = value }
                    .buttonStyle(.bordered)
                    .tint(selection.wrappedValue == value ? Paper.accent : Paper.muted)
                    .accessibilityAddTraits(selection.wrappedValue == value ? .isSelected : [])
            }
        }
    }
}

/// The gentle note at the end, with a soft tap.
struct SessionSummarySheet: View {
    @Environment(WritingSessionController.self) private var sessions
    @Environment(NoteLibrary.self) private var library
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let record: WritingSessionRecord
    @State private var shown = false

    var body: some View {
        VStack(spacing: 14) {
            Image("SessionHourglass").resizable().scaledToFit().frame(width: 30, height: 30)
                .foregroundStyle(Paper.accent)
                .scaleEffect(shown || reduceMotion ? 1 : 0.6)
                .rotationEffect(.degrees(shown || reduceMotion ? 0 : -180))
                .accessibilityHidden(true)
            Text(WritingSessionCopy.summaryHeadline(record)).font(.title3.weight(.semibold))
            VStack(spacing: 4) {
                Text(WritingSessionCopy.summaryDetail(record)).monospacedDigit()
                Text(WritingSessionCopy.summaryNote(record)).foregroundStyle(Paper.muted).lineLimit(1)
            }.font(.subheadline)
            HStack(spacing: 12) {
                Button(WritingSessionCopy.seeWeek) { sessions.showWeek(workspace: library.workspace) }
                    .buttonStyle(.bordered)
                Button(WritingSessionCopy.done) { sessions.summary = nil }
                    .buttonStyle(.borderedProminent)
            }.padding(.top, 6)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Paper.background.ignoresSafeArea())
        .opacity(shown ? 1 : 0)
        .sensoryFeedback(.impact(flexibility: .soft), trigger: shown) { _, new in new }
        .onAppear {
            withAnimation(reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.5, dampingFraction: 0.8)) { shown = true }
        }
    }
}

/// Your Week: which days you wrote, the time and the words, as a calm chart.
struct YourWeekView: View {
    @Environment(WritingSessionController.self) private var sessions

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 20) {
                if let week = sessions.week {
                    Text(week.isEmpty ? WritingSessionCopy.emptyWeek : WritingSessionCopy.weekSummary(week))
                        .foregroundStyle(Paper.muted)
                    WeekChart(week: week)
                } else {
                    Text(WritingSessionCopy.emptyWeek).foregroundStyle(Paper.muted)
                }
                Text("Your sessions stay on this iPhone.").font(.footnote).foregroundStyle(Paper.muted)
                Spacer()
            }
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Paper.background.ignoresSafeArea())
            .navigationTitle(WritingSessionCopy.weekTitle)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(WritingSessionCopy.done) { sessions.weekVisible = false }
                }
            }
        }
        .onAppear { sessions.reloadWeek() }
    }
}

private struct WeekChart: View {
    let week: WritingWeek
    var height: CGFloat = 140
    private static let weekday: DateFormatter = {
        let formatter = DateFormatter(); formatter.setLocalizedDateFormatFromTemplate("EEEEE"); return formatter
    }()
    private static let longDay: DateFormatter = {
        let formatter = DateFormatter(); formatter.setLocalizedDateFormatFromTemplate("EEEE"); return formatter
    }()

    var body: some View {
        let levels = week.levels
        let today = week.index(of: Date())
        HStack(alignment: .bottom, spacing: 10) {
            ForEach(Array(week.days.enumerated()), id: \.element.id) { index, day in
                VStack(spacing: 6) {
                    RoundedRectangle(cornerRadius: 4)
                        .fill((day.wrote ? Paper.accent : Paper.ink).opacity(day.wrote ? 0.25 + 0.5 * levels[index] : 0.08))
                        .frame(height: max(4, (height - 22) * CGFloat(max(levels[index], day.wrote ? 0.08 : 0.03))))
                    Text(Self.weekday.string(from: day.date))
                        .font(.caption.weight(index == today ? .semibold : .regular))
                        .foregroundStyle(index == today ? Paper.ink : Paper.muted)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Self.longDay.string(from: day.date))
                .accessibilityValue(day.wrote ? "\(WritingSessionCopy.duration(seconds: day.seconds)), \(WritingSessionCopy.words(day.words))" : "No session")
            }
        }.frame(height: height)
    }
}

/// Session sheets and the note's source, attached to the note editor.
struct WritingSessionHost: ViewModifier {
    @Environment(WritingSessionController.self) private var sessions
    @Environment(NoteLibrary.self) private var library
    @Environment(\.scenePhase) private var scenePhase
    let model: NoteEditorModel

    func body(content: Content) -> some View {
        @Bindable var sessions = sessions
        content
            .sheet(isPresented: $sessions.startVisible) {
                SessionStartSheet().presentationDetents([.medium])
            }
            .sheet(item: $sessions.summary) { record in
                SessionSummarySheet(record: record).presentationDetents([.height(280)])
            }
            .sheet(isPresented: $sessions.weekVisible) {
                YourWeekView().presentationDetents([.medium, .large])
            }
            .onAppear {
                let open = model
                sessions.source = { [weak open, weak library] in
                    guard let open, let workspace = library?.workspace else { return nil }
                    return .init(workspace: workspace, draftID: open.draft.id,
                                 title: open.title.isEmpty ? "Untitled" : open.title, text: open.text)
                }
            }
            .onDisappear {
                sessions.capture()
                sessions.source = nil
            }
            .onChange(of: scenePhase) { _, phase in sessions.scenePhaseChanged(phase) }
    }
}
