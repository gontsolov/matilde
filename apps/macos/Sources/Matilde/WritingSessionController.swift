import SwiftUI
import AppKit
import Combine
import MatildeKit

/// Writing sessions (UI-32): a quiet stretch of writing with an optional time or word goal.
/// The shared accounting lives in MatildeKit (`WritingSession`, `WordCount`, `WritingWeek`);
/// this controller ticks the clock, follows the open note and stores finished sessions in the
/// workspace database on this device.
@MainActor
final class WritingSessionController: ObservableObject {
    /// The running session and the clock, published separately so the per-second tick only
    /// redraws the small progress views, never the window or the editor.
    @MainActor
    final class Live: ObservableObject {
        @Published fileprivate(set) var session: WritingSession?
        @Published fileprivate(set) var now = Date()
    }

    struct Source {
        let workspace: Workspace
        let draftID: String
        let title: String
        let text: String
    }

    enum Keys {
        static let dimsParagraphs = "writingSession.dimsParagraphs"
        static let showsProgress = "writingSession.showsProgress"
        static let lastGoalKind = "writingSession.goalKind"
        static let lastGoalValue = "writingSession.goalValue"
    }

    let live = Live()
    @Published private(set) var isActive = false
    @Published private(set) var goal: SessionGoal = .none
    /// The gentle summary shown when a session ends.
    @Published var summary: WritingSessionRecord?
    @Published var setupVisible = false
    @Published var weekVisible = false
    /// The writer asked for the comments margin (a comment or Ask Matilde) during the session.
    @Published var marginRevealed = false
    @Published var dimsParagraphs = UserDefaults.standard.bool(forKey: Keys.dimsParagraphs) {
        didSet { UserDefaults.standard.set(dimsParagraphs, forKey: Keys.dimsParagraphs) }
    }
    @Published var showsProgress = UserDefaults.standard.object(forKey: Keys.showsProgress) as? Bool ?? true {
        didSet { UserDefaults.standard.set(showsProgress, forKey: Keys.showsProgress) }
    }
    @Published private(set) var week: WritingWeek?

    /// The open note, read on every tick.
    var source: () -> Source? = { nil }
    var onStart: () -> Void = {}
    var onEnd: () -> Void = {}
    var reportError: (String) -> Void = { _ in }

    private var timer: Timer?
    private var workspace: Workspace?
    private var observers: [NSObjectProtocol] = []

    /// The goal offered first in the setup popover: the last one used.
    var lastGoal: SessionGoal {
        let defaults = UserDefaults.standard
        return SessionGoal(kind: defaults.string(forKey: Keys.lastGoalKind) ?? "none", value: defaults.integer(forKey: Keys.lastGoalValue))
    }

    init() {
        // Time away from the Mac (sleep) doesn't count as writing time.
        observers.append(NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.pause() }
        })
        observers.append(NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.resume() }
        })
    }

    /// The same command starts (through the setup popover) and ends a session.
    func toggle() {
        if isActive { end() } else { summary = nil; setupVisible = true }
    }

    func start(goal: SessionGoal) {
        guard !isActive, let source = source() else { return }
        setupVisible = false; summary = nil; marginRevealed = false
        self.goal = goal
        UserDefaults.standard.set(goal.kind, forKey: Keys.lastGoalKind)
        UserDefaults.standard.set(goal.value, forKey: Keys.lastGoalValue)
        workspace = source.workspace
        let now = Date()
        live.now = now
        live.session = WritingSession(goal: goal, startedAt: now, draftID: source.draftID, title: source.title,
                                      words: WordCount.count(source.text))
        isActive = true
        onStart()
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
    }

    /// Ends the session, keeps it in this device's history and shows the summary.
    @discardableResult
    func end(showingSummary: Bool = true) -> WritingSessionRecord? {
        guard isActive else { return nil }
        capture()
        timer?.invalidate(); timer = nil
        let record = live.session?.finish(at: Date())
        live.session = nil
        isActive = false; marginRevealed = false
        onEnd()
        if let record, record.isWorthKeeping, let workspace {
            do { try workspace.saveWritingSession(record) } catch { reportError(error.localizedDescription) }
        }
        reloadWeek()
        if showingSummary, let record { summary = record }
        return record
    }

    /// Records the open note's words, for example right before switching notes.
    func capture() {
        guard isActive, var session = live.session, let source = source() else { return }
        session.record(draftID: source.draftID, title: source.title, words: WordCount.count(source.text))
        if session != live.session { live.session = session }
    }

    /// A different workspace: a running session belongs to the previous one, so it ends quietly.
    func attach(_ workspace: Workspace?) {
        if isActive { end(showingSummary: false) }
        self.workspace = workspace
        reloadWeek()
    }

    func reloadWeek() {
        guard let workspace else { week = nil; return }
        do { week = try workspace.writingWeek() } catch { week = nil; reportError(error.localizedDescription) }
    }

    func showWeek() {
        reloadWeek()
        setupVisible = false
        summary = nil
        weekVisible = true
    }

    private func pause() {
        guard isActive, var session = live.session else { return }
        session.pause(at: Date()); live.session = session
    }

    private func resume() {
        guard isActive, var session = live.session, session.isPaused else { return }
        session.resume(at: Date()); live.session = session
    }

    private func tick() {
        guard isActive else { return }
        live.now = Date()
        capture()
        // A time goal ends the session by itself; a word goal just says so and lets the writer go on.
        if case .minutes = goal, live.session?.goalReached(at: live.now) == true { end() }
    }
}

/// A small ring that fills toward the goal; without a goal it shows a slow, steady dot.
struct SessionRing: View {
    let progress: Double?
    var size: CGFloat = 14
    var body: some View {
        ZStack {
            Circle().stroke(Color(Paper.ink).opacity(0.12), lineWidth: 1.5)
            if let progress {
                Circle().trim(from: 0, to: max(0.02, min(1, progress)))
                    .stroke(Color(Paper.accent).opacity(0.8), style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            } else {
                Circle().fill(Color(Paper.accent).opacity(0.7)).frame(width: size * 0.3, height: size * 0.3)
            }
        }.frame(width: size, height: size)
    }
}

/// The window control: the hourglass starts a session; during one, a small ring that opens
/// the progress and the End button.
struct SessionControl: View {
    @ObservedObject var controller: WritingSessionController
    @ObservedObject var live: WritingSessionController.Live
    let enabled: Bool

    init(controller: WritingSessionController, enabled: Bool) {
        self.controller = controller; self.live = controller.live; self.enabled = enabled
    }

    var body: some View {
        Button { controller.toggle() } label: {
            if controller.isActive, let session = live.session {
                SessionRing(progress: session.progress(at: live.now))
                    .frame(width: MatildeIcon.toolbarSize, height: MatildeIcon.toolbarSize)
            } else {
                MatildeIcon.session.image(size: MatildeIcon.toolbarSize)
            }
        }
        .buttonStyle(FloatingIconButtonStyle(selected: controller.isActive))
        .disabled(!enabled && !controller.isActive)
        .help(controller.isActive ? "\(WritingSessionCopy.endTitle) · ⇧⌘F" : "Writing session · ⇧⌘F")
        .accessibilityLabel(controller.isActive ? WritingSessionCopy.endTitle : "Writing session")
        .accessibilityValue(controller.isActive ? live.session.map { WritingSessionCopy.accessibilityProgress($0, at: live.now) } ?? "" : "")
        .popover(isPresented: $controller.setupVisible, arrowEdge: .bottom) {
            SessionSetup(controller: controller).scrollIndicators(.hidden)
        }
    }
}

/// Choose a goal (or none) and begin.
struct SessionSetup: View {
    @ObservedObject var controller: WritingSessionController
    @State private var kind = "none"
    @State private var minutes = 25
    @State private var words = 300
    @State private var customMinutes = ""
    @State private var customWords = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline) {
                    Text(WritingSessionCopy.setupTitle).font(.system(size: 14, weight: .semibold))
                    Spacer()
                    Button(WritingSessionCopy.weekTitle) { controller.showWeek() }
                        .buttonStyle(.plain)
                        .font(.system(size: 12))
                        .foregroundStyle(Color(Paper.accent))
                }
                Text(WritingSessionCopy.setupPromise).font(.system(size: 12)).foregroundStyle(Color(Paper.muted))
                    .fixedSize(horizontal: false, vertical: true)
            }
            Picker("Goal", selection: $kind) {
                Text(WritingSessionCopy.noGoal).tag("none")
                Text(WritingSessionCopy.timeGoal).tag("minutes")
                Text(WritingSessionCopy.wordGoal).tag("words")
            }.pickerStyle(.segmented).labelsHidden()
            if kind == "minutes" {
                presets(SessionGoal.minutePresets, selection: $minutes, custom: $customMinutes, unit: "min")
            } else if kind == "words" {
                presets(SessionGoal.wordPresets, selection: $words, custom: $customWords, unit: "words", labelUnit: "", prefix: "+")
            }
            VStack(alignment: .leading, spacing: 6) {
                Toggle(WritingSessionCopy.dimParagraphs, isOn: $controller.dimsParagraphs)
                Toggle(WritingSessionCopy.showProgress, isOn: $controller.showsProgress)
            }.toggleStyle(.checkbox).font(.system(size: 12))
            HStack {
                Text(WritingSessionCopy.escHint).font(.system(size: 11)).foregroundStyle(Color(Paper.muted))
                Spacer()
                Button(WritingSessionCopy.start) { controller.start(goal: chosenGoal) }
                    .buttonStyle(.borderedProminent).tint(Color(Paper.accent)).keyboardShortcut(.defaultAction)
            }
        }
        .padding(16).frame(width: 320)
        .onAppear {
            let last = controller.lastGoal
            kind = last.kind
            switch last {
            case .minutes(let value): if SessionGoal.minutePresets.contains(value) { minutes = value } else { minutes = 0; customMinutes = String(value) }
            case .words(let value): if SessionGoal.wordPresets.contains(value) { words = value } else { words = 0; customWords = String(value) }
            case .none: break
            }
        }
    }

    private var chosenGoal: SessionGoal {
        switch kind {
        case "minutes": minutes == 0 ? .custom(minutes: Int(customMinutes) ?? 25) : .minutes(minutes)
        case "words": words == 0 ? .custom(words: Int(customWords) ?? 300) : .words(words)
        default: .none
        }
    }

    private func presets(_ values: [Int], selection: Binding<Int>, custom: Binding<String>, unit: String, labelUnit: String? = nil, prefix: String = "") -> some View {
        let suffix = labelUnit ?? unit
        return HStack(spacing: 6) {
            ForEach(values, id: \.self) { value in
                Button(suffix.isEmpty ? "\(prefix)\(value)" : "\(prefix)\(value) \(suffix)") { selection.wrappedValue = value }
                    .buttonStyle(SessionChipStyle(selected: selection.wrappedValue == value))
                    .accessibilityLabel("\(value) \(unit)")
            }
            TextField(WritingSessionCopy.custom, text: custom)
                .textFieldStyle(.roundedBorder).frame(width: 70).font(.system(size: 12))
                .onChange(of: custom.wrappedValue) { _, value in
                    let digits = value.filter(\.isNumber)
                    if digits != value { custom.wrappedValue = digits }
                    if !digits.isEmpty { selection.wrappedValue = 0 }
                }
                .accessibilityLabel("Custom \(unit)")
        }
    }
}

private struct SessionChipStyle: ButtonStyle {
    let selected: Bool
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: selected ? .semibold : .regular))
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, 10).padding(.vertical, 4)
            .background(Color(selected ? Paper.accent : Paper.ink).opacity(selected ? 0.16 : configuration.isPressed ? 0.1 : 0.05),
                        in: Capsule())
            .foregroundStyle(Color(selected ? Paper.accent : Paper.ink))
            .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The tiny in-session progress at the bottom of the page. Right-click hides it.
struct SessionProgressBadge: View {
    @ObservedObject var controller: WritingSessionController
    @ObservedObject var live: WritingSessionController.Live

    init(controller: WritingSessionController) { self.controller = controller; self.live = controller.live }

    var body: some View {
        if controller.isActive, controller.showsProgress, let session = live.session {
            HStack(spacing: 7) {
                SessionRing(progress: session.progress(at: live.now), size: 12)
                Text(WritingSessionCopy.progress(session, at: live.now))
                    .font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(Color(Paper.muted))
            }
            .padding(.horizontal, 10).padding(.vertical, 5)
            .background(Color(Paper.elevated).opacity(0.92), in: Capsule())
            .overlay(Capsule().strokeBorder(Color(Paper.ink).opacity(0.08), lineWidth: 0.75))
            .shadow(color: Color(Paper.shadow).opacity(0.08), radius: 6, y: 2)
            .contentShape(Capsule())
            .contextMenu {
                Button(WritingSessionCopy.hideProgress) { controller.showsProgress = false }
                Button(WritingSessionCopy.end) { controller.end() }
            }
            .help(WritingSessionCopy.escHint)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Writing session")
            .accessibilityValue(WritingSessionCopy.accessibilityProgress(session, at: live.now))
            .transition(.opacity)
        }
    }
}

/// The gentle note at the end of a session.
struct SessionSummaryCard: View {
    @ObservedObject var controller: WritingSessionController
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var shown = false

    var body: some View {
        if let record = controller.summary {
            VStack(spacing: 10) {
                MatildeIcon.session.image(size: 20).foregroundStyle(Color(Paper.accent))
                    .scaleEffect(shown || reduceMotion ? 1 : 0.6)
                    .rotationEffect(.degrees(shown || reduceMotion ? 0 : -180))
                Text(WritingSessionCopy.summaryHeadline(record)).font(.system(size: 15, weight: .semibold))
                VStack(spacing: 3) {
                    Text(WritingSessionCopy.summaryDetail(record)).font(.system(size: 12).monospacedDigit())
                    Text(WritingSessionCopy.summaryNote(record)).font(.system(size: 12)).foregroundStyle(Color(Paper.muted)).lineLimit(1)
                }
                HStack(spacing: 10) {
                    Button(WritingSessionCopy.seeWeek) { controller.showWeek() }.buttonStyle(.plain)
                        .font(.system(size: 12)).foregroundStyle(Color(Paper.accent))
                    Button(WritingSessionCopy.done) { dismiss() }
                        .buttonStyle(.borderedProminent).tint(Color(Paper.accent)).keyboardShortcut(.defaultAction)
                }.padding(.top, 4)
            }
            .padding(.horizontal, 22).padding(.vertical, 18)
            .frame(minWidth: 240)
            .background(Color(Paper.elevated), in: RoundedRectangle(cornerRadius: 12))
            .overlay(PaperEdgeHighlight(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(Color(Paper.ink).opacity(0.08)))
            .shadow(color: .black.opacity(0.08), radius: 18, y: 6)
            .opacity(shown ? 1 : 0)
            .scaleEffect(shown || reduceMotion ? 1 : 0.96)
            .accessibilityElement(children: .contain)
            .accessibilityAddTraits(.isModal)
            .id(record.id)
            .onAppear {
                withAnimation(reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.5, dampingFraction: 0.8)) { shown = true }
                NSAccessibility.post(element: NSApplication.shared, notification: .announcementRequested,
                                     userInfo: [.announcement: "\(WritingSessionCopy.summaryHeadline(record)) \(WritingSessionCopy.summaryDetail(record))",
                                                .priority: NSAccessibilityPriorityLevel.medium.rawValue])
            }
            .task(id: record.id) {
                // It leaves by itself after a while, like a note on the desk.
                do { try await Task.sleep(for: .seconds(12)) } catch { return }
                if controller.summary?.id == record.id { dismiss() }
            }
        }
    }

    private func dismiss() {
        withAnimation(reduceMotion ? nil : .easeIn(duration: 0.2)) { shown = false }
        DispatchQueue.main.asyncAfter(deadline: .now() + (reduceMotion ? 0 : 0.2)) { controller.summary = nil }
    }
}

/// Your Week: which days you wrote, the time and the words, as a calm chart.
struct YourWeekView: View {
    @ObservedObject var controller: WritingSessionController
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(WritingSessionCopy.weekTitle).font(.system(size: 18, weight: .semibold))
            if let week = controller.week {
                Text(week.isEmpty ? WritingSessionCopy.emptyWeek : WritingSessionCopy.weekSummary(week))
                    .font(.system(size: 13)).foregroundStyle(Color(Paper.muted))
                WeekChart(week: week, height: 120)
            } else {
                Text(WritingSessionCopy.emptyWeek).font(.system(size: 13)).foregroundStyle(Color(Paper.muted))
            }
            Text("Your sessions stay on this Mac.").font(.system(size: 11)).foregroundStyle(Color(Paper.muted))
            HStack {
                Spacer()
                Button(WritingSessionCopy.done) { dismiss() }
                    .buttonStyle(.borderedProminent).tint(Color(Paper.accent)).keyboardShortcut(.defaultAction)
            }
        }
        .padding(24).frame(width: 420)
        .background(Color(Paper.background))
        .tint(Color(Paper.accent))
        .onAppear { controller.reloadWeek() }
    }
}

/// Seven soft bars, Monday to Sunday (or the locale's first weekday).
struct WeekChart: View {
    let week: WritingWeek
    var height: CGFloat = 120
    var labels = true
    private static let weekday: DateFormatter = {
        let formatter = DateFormatter(); formatter.setLocalizedDateFormatFromTemplate("EEEEE"); return formatter
    }()
    private static let longDay: DateFormatter = {
        let formatter = DateFormatter(); formatter.setLocalizedDateFormatFromTemplate("EEEE"); return formatter
    }()

    var body: some View {
        let levels = week.levels
        let today = week.index(of: Date())
        HStack(alignment: .bottom, spacing: labels ? 10 : 2) {
            ForEach(Array(week.days.enumerated()), id: \.element.id) { index, day in
                VStack(spacing: 6) {
                    RoundedRectangle(cornerRadius: labels ? 4 : 1)
                        .fill(Color(day.wrote ? Paper.accent : Paper.ink).opacity(day.wrote ? 0.25 + 0.5 * levels[index] : 0.08))
                        .frame(height: max(labels ? 4 : 2, (height - (labels ? 20 : 0)) * CGFloat(max(levels[index], day.wrote ? 0.08 : 0.03))))
                    if labels {
                        Text(Self.weekday.string(from: day.date))
                            .font(.system(size: 11, weight: index == today ? .semibold : .regular))
                            .foregroundStyle(Color(index == today ? Paper.ink : Paper.muted))
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Self.longDay.string(from: day.date))
                .accessibilityValue(day.wrote ? "\(WritingSessionCopy.duration(seconds: day.seconds)), \(WritingSessionCopy.words(day.words))" : "No session")
            }
        }.frame(height: height)
    }
}

