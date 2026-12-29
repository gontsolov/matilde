import SwiftUI
import AppKit

/// Home ↔ writing-sheet choreography: the recent-note card that lifts off the desk into the
/// editor, the Home surface settling back on return, and the first typed character on Home.
enum HomeChoreography {
    /// Named coordinate space of the Home surface, shared by the fan layout and its flight.
    static let space = "Matilde.HomeCanvas"
    /// Same crisp curve as the board flight into a draft: quick lift, gentle settle.
    static let duration: TimeInterval = 0.32
    static let fadeDuration: TimeInterval = 0.16
    static let fadeDelay: TimeInterval = 0.14
    /// How far the greeting and sibling cards drop while a card leaves Home.
    static let greetingDrop: CGFloat = 18
    static let siblingDrop: CGFloat = 30

    static func liftAnimation(reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .timingCurve(0.2, 0.65, 0.25, 1, duration: duration)
    }

    static func fadeAnimation(reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeIn(duration: fadeDuration).delay(fadeDelay)
    }

    /// How much the departing card enlarges: wide enough to read as the sheet it becomes.
    static func liftScale(cardFrame: CGRect?, canvas: CGSize) -> CGFloat {
        guard let cardFrame, cardFrame.width > 0, canvas.width > 0, canvas.height > 0 else { return 1 }
        let cover = min(max(canvas.width / cardFrame.width, canvas.height / cardFrame.height), 4.5)
        return max(1, cover * 0.82)
    }
}

/// Where a recent-note card sits during the Home ↔ editor choreography.
enum HomeCardPhase: Equatable {
    case resting
    case departing
    case sibling
}

/// The visible pose of one Home recent card.
struct HomeCardTransform: Equatable {
    var rotation: Double
    var scale: CGFloat
    var offset: CGSize
    var elevation: CGFloat
    var opacity: CGFloat
}

extension HomeChoreography {
    /// Resting: gently tilted in the fan, lifting a little on hover. Departing: the clicked card
    /// straightens, enlarges and travels to the centre of the canvas as it fades. Sibling: the
    /// other cards drop away and fade behind it.
    static func cardTransform(angle: Double, baseOffsetY: CGFloat, hovered: Bool, reduceMotion: Bool,
                              phase: HomeCardPhase, lift: CGFloat, fade: CGFloat,
                              cardFrame: CGRect?, canvas: CGSize) -> HomeCardTransform {
        let lift = min(max(lift, 0), 1)
        let fade = min(max(fade, 0), 1)
        let hoverLift: CGFloat = hovered && !reduceMotion ? 1 : 0
        let restingRotation = angle * (hoverLift > 0 ? 0.45 : 1)
        let restingOffsetY = baseOffsetY - 12 * hoverLift
        switch phase {
        case .resting:
            return HomeCardTransform(rotation: restingRotation, scale: 1,
                                     offset: CGSize(width: 0, height: restingOffsetY),
                                     elevation: 0, opacity: 1)
        case .sibling:
            return HomeCardTransform(rotation: restingRotation, scale: 1,
                                     offset: CGSize(width: 0, height: restingOffsetY + siblingDrop * lift),
                                     elevation: 0, opacity: 1 - fade)
        case .departing:
            let targetScale = liftScale(cardFrame: cardFrame, canvas: canvas)
            var offset = CGSize(width: 0, height: restingOffsetY)
            if let cardFrame, canvas.width > 0, canvas.height > 0 {
                let dx = canvas.width / 2 - cardFrame.midX
                let dy = canvas.height / 2 - cardFrame.midY
                offset.width = dx * lift
                offset.height = restingOffsetY + (dy - restingOffsetY) * lift
            }
            return HomeCardTransform(rotation: restingRotation * (1 - lift),
                                     scale: 1 + (targetScale - 1) * lift,
                                     offset: offset,
                                     elevation: lift,
                                     opacity: 1 - fade)
        }
    }

    /// Greeting and buttons drift down and fade as Home gives way to the writing sheet.
    static func headerOffset(lift: CGFloat) -> CGFloat { greetingDrop * min(max(lift, 0), 1) }
    static func headerOpacity(fade: CGFloat) -> Double { Double(1 - min(max(fade, 0), 1)) }

    /// Home settling back in after returning from a note: the surface rises into place while
    /// the page snapshot left over the editor shrinks and dissolves.
    static func arrivalOffset(progress: CGFloat) -> CGFloat { 16 * (1 - min(max(progress, 0), 1)) }
    static func arrivalPageOpacity(progress: CGFloat) -> Double { Double(1 - min(max(progress, 0), 1)) }
    static func arrivalPageScale(progress: CGFloat) -> CGFloat { 1 - 0.045 * min(max(progress, 0), 1) }
}

/// One Home → editor flight: the clicked card (when there is one), where it sat on the desk,
/// and the canvas it expands into.
struct HomeFlight: Identifiable, Equatable {
    let id = UUID()
    let cardID: String?
    let cardFrame: CGRect?
    let canvas: CGSize
}

/// The page that just left the editor, kept for the Home return transition.
struct HomeReturn: Identifiable {
    let id = UUID()
    let draftID: String
    let family: String
    let image: NSImage?
}

/// Type on the desk: the first printable key press on Home starts a note titled with it.
enum HomeTyping {
    /// Command, Control and Option make shortcuts or alternate characters, never prose.
    static let blockingModifiers: NSEvent.ModifierFlags = [.command, .control, .option]

    static func seed(from event: NSEvent) -> String? {
        guard !event.isARepeat else { return nil }
        return seed(fromCharacters: event.characters, modifiers: event.modifierFlags)
    }

    /// One printable, non-whitespace character (Shift allowed); nil for shortcuts, navigation,
    /// Return, Escape, Tab, Delete, function keys and dead keys.
    static func seed(fromCharacters characters: String?, modifiers: NSEvent.ModifierFlags) -> String? {
        guard modifiers.intersection(blockingModifiers).isEmpty else { return nil }
        guard let characters, characters.count == 1, let character = characters.first else { return nil }
        guard !character.isWhitespace, !character.isNewline else { return nil }
        let forbidden = CharacterSet.controlCharacters
        guard character.unicodeScalars.allSatisfy({ !forbidden.contains($0) && !isFunctionKeyScalar($0) }) else { return nil }
        return String(character)
    }

    /// AppKit sends arrows, function keys and other navigation as Private Use scalars (e.g. `NSUpArrowFunctionKey`).
    private static func isFunctionKeyScalar(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0xE000...0xF8FF, 0xF0000...0xFFFFD, 0x100000...0x10FFFD: return true
        default: return false
        }
    }
}

/// Watches the main window while Home is on screen: the first printable key starts a note
/// seeded with that character. Installed only by Home, removed with it.
struct HomeTypingMonitor: NSViewRepresentable {
    var enabled: Bool
    var onType: (String) -> Void

    func makeNSView(context: Context) -> Monitor { Monitor() }

    func updateNSView(_ view: Monitor, context: Context) {
        view.enabled = enabled
        view.onType = onType
    }

    static func dismantleNSView(_ view: Monitor, coordinator: ()) { view.stop() }

    final class Monitor: NSView {
        var enabled = false
        var onType: ((String) -> Void)?
        private var monitor: Any?

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            stop()
            guard let window else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self, weak window] event in
                MainActor.assumeIsolated {
                    guard let self, let window, self.window === window, self.enabled,
                          event.window === window,
                          window.attachedSheet == nil,
                          NSApp.keyWindow === window,
                          NSApp.modalWindow == nil,
                          !CommandPaletteController.shared.isOpen else { return event }
                    guard let seed = HomeTyping.seed(from: event) else { return event }
                    self.onType?(seed)
                    return nil
                }
            }
        }

        func stop() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
        }

        deinit {
            if let monitor { NSEvent.removeMonitor(monitor) }
        }
    }
}
