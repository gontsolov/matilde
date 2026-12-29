import SwiftUI
import AppKit

/// Tactile, GPU-composited Home ↔ editor choreography and type-on-the-desk input handling.
enum HomeChoreography {
    /// Crisp spring for the paper sheet lifting off the desk and unfolding into the editor.
    static let sheetResponse: Double = 0.32
    static let sheetDamping: Double = 0.88
    /// Once the unfolding sheet fills the canvas, it dissolves cleanly onto the live editor.
    static let dissolveDelay: TimeInterval = 0.16
    static let dissolveDuration: TimeInterval = 0.14
    /// Safety ceiling for tearing down the departure overlay if a completion callback is dropped.
    static let cleanupTimeout: TimeInterval = 0.45

    /// Desk arrival when returning Home: cards fan up from the bottom edge with a light stagger.
    static let arrivalResponse: Double = 0.36
    static let arrivalDamping: Double = 0.84
    static let arrivalStagger: TimeInterval = 0.025
    static let arrivalCardDrop: CGFloat = 46
    static let arrivalHeaderLift: CGFloat = -10

    /// Retreating desk elements while a chosen card lifts away.
    static let headerRetreatOffset: CGFloat = -12
    static let siblingRetreatOffset: CGFloat = 28

    static func sheetAnimation(reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .spring(response: sheetResponse, dampingFraction: sheetDamping)
    }

    static func dissolveAnimation(reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: dissolveDuration).delay(dissolveDelay)
    }

    static func arrivalAnimation(reduceMotion: Bool, staggerIndex: Int = 0) -> Animation? {
        guard !reduceMotion else { return nil }
        return .spring(response: arrivalResponse, dampingFraction: arrivalDamping)
            .delay(Double(max(0, staggerIndex)) * arrivalStagger)
    }

    /// Deterministic geometry for a card in the wide fan — avoids GeometryReader/PreferenceKey
    /// layout feedback loops during animation while matching the rendered card pixel-for-pixel.
    static func fanCardFrame(index: Int, count: Int, canvas: CGSize, visibleHeight: CGFloat, bleed: CGFloat,
                             baseOffsetY: CGFloat, hovered: Bool, reduceMotion: Bool) -> CGRect {
        let overlap: CGFloat = count == 3 ? 26 : (count == 2 ? 16 : 0)
        let usable = min(canvas.width - 72, 920)
        let cardWidth = min(336, max(230, (usable + overlap * CGFloat(max(0, count - 1))) / CGFloat(max(1, count))))
        let totalWidth = cardWidth * CGFloat(count) - overlap * CGFloat(max(0, count - 1))
        let startX = (canvas.width - totalWidth) / 2
        let x = startX + CGFloat(index) * (cardWidth - overlap)
        let hoverLift: CGFloat = (hovered && !reduceMotion) ? 12 : 0
        let y = canvas.height - visibleHeight + baseOffsetY - hoverLift
        return CGRect(x: x, y: y, width: cardWidth, height: visibleHeight + bleed)
    }

    /// Starting sheet frame for a brand-new note (New note button, ⌘N, or type-on-the-desk).
    static func freshSheetFrame(canvas: CGSize) -> CGRect {
        let width = max(240, min(canvas.width - 80, 680))
        let height = max(220, min(canvas.height * 0.62, 460))
        let x = (canvas.width - width) / 2
        let y = canvas.height - height * 0.62
        return CGRect(x: x, y: y, width: width, height: height)
    }

    /// Resting, arriving, or retreating pose for a recent card on the desk.
    static func cardTransform(angle: Double, baseOffsetY: CGFloat, hovered: Bool, reduceMotion: Bool,
                              settled: Bool, phase: HomeCardPhase) -> HomeCardTransform {
        let hoverLift: CGFloat = hovered && !reduceMotion ? 1 : 0
        let restingRotation = angle * (hoverLift > 0 ? 0.45 : 1)
        let restingOffsetY = baseOffsetY - 12 * hoverLift

        if !settled && !reduceMotion && phase == .resting {
            return HomeCardTransform(
                rotation: angle * 1.55,
                offsetY: baseOffsetY + arrivalCardDrop,
                opacity: 0
            )
        }

        switch phase {
        case .resting:
            return HomeCardTransform(rotation: restingRotation, offsetY: restingOffsetY, opacity: 1)
        case .departing:
            // Replaced seamlessly at t=0 by the unfolding HomeFlyingSheet overlay.
            return HomeCardTransform(rotation: restingRotation, offsetY: restingOffsetY, opacity: 0)
        case .sibling:
            return HomeCardTransform(
                rotation: angle * 1.35,
                offsetY: restingOffsetY + siblingRetreatOffset,
                opacity: 0
            )
        }
    }
}

/// Where a recent-note card sits on the desk during a Home → editor departure.
enum HomeCardPhase: Equatable {
    case resting
    case departing
    case sibling
}

/// GPU-only pose for a Home recent card.
struct HomeCardTransform: Equatable {
    var rotation: Double
    var offsetY: CGFloat
    var opacity: Double
}

/// One active Home → editor sheet departure, carrying the clicked card's deterministic origin.
struct HomeDeparture: Identifiable, Equatable {
    let id = UUID()
    let cardID: String?
    let title: String
    let excerpt: String
    let originFrame: CGRect?
    let originAngle: Double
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
