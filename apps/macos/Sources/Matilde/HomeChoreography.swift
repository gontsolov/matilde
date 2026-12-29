import SwiftUI
import AppKit

/// Lightweight, GPU-only Home ↔ editor transitions and type-on-the-desk input handling.
enum HomeChoreography {
    /// Short, crisp transition so switching between Home and a note stays immediate.
    static let duration: TimeInterval = 0.18
    static let cardLiftOffset: CGFloat = -18
    static let cardLiftScale: CGFloat = 1.03
    static let siblingDropOffset: CGFloat = 14
    static let headerDropOffset: CGFloat = 10
    static let arrivalOffset: CGFloat = 10

    static func transitionAnimation(reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: duration)
    }

    /// Resting: gently tilted in the fan, lifting slightly on hover. Departing: the clicked card
    /// straightens and lifts slightly with a subtle GPU-only scale. Sibling: drops away softly.
    static func cardTransform(angle: Double, baseOffsetY: CGFloat, hovered: Bool, reduceMotion: Bool,
                              phase: HomeCardPhase) -> HomeCardTransform {
        let hoverLift: CGFloat = hovered && !reduceMotion ? 1 : 0
        let restingRotation = angle * (hoverLift > 0 ? 0.45 : 1)
        let restingOffsetY = baseOffsetY - 12 * hoverLift
        switch phase {
        case .resting:
            return HomeCardTransform(rotation: restingRotation, scale: 1, offsetY: restingOffsetY)
        case .sibling:
            return HomeCardTransform(rotation: restingRotation, scale: 1, offsetY: restingOffsetY + siblingDropOffset)
        case .departing:
            return HomeCardTransform(rotation: 0, scale: cardLiftScale, offsetY: restingOffsetY + cardLiftOffset)
        }
    }

    static func headerOffset(departing: Bool) -> CGFloat { departing ? headerDropOffset : 0 }
    static func homeArrivalOffset(settled: Bool) -> CGFloat { settled ? 0 : arrivalOffset }
}

/// Where a recent-note card sits during a Home → editor departure.
enum HomeCardPhase: Equatable {
    case resting
    case departing
    case sibling
}

/// Lightweight GPU-only pose for a Home recent card.
struct HomeCardTransform: Equatable {
    var rotation: Double
    var scale: CGFloat
    var offsetY: CGFloat
}

/// Tracks one active Home → editor departure overlay so Home fades out smoothly over the editor.
struct HomeDeparture: Identifiable, Equatable {
    let id = UUID()
    let cardID: String?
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

        func stop() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
        }

        deinit {
            if let monitor { NSEvent.removeMonitor(monitor) }
        }
    }
}
