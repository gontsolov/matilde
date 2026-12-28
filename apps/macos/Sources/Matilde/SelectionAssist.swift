import AppKit
import MatildeKit

private final class SelectionAssistSurface: NSView {
    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        Paper.elevated.setFill()
        path.fill()
        Paper.ink.withAlphaComponent(0.11).setStroke()
        path.lineWidth = 0.75
        path.stroke()
    }
}

/// A nonactivating child window sits above the entire writing surface without taking its selection.
final class SelectionAssistPanel: NSPanel {
    private var observers: [NSObjectProtocol] = []
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    init(editor: WritingTextView, parent: NSWindow, anchor: NSRect) {
        func makeButton(title: String, action: Selector, tip: String) -> NSButton {
            let button = NSButton(title: title, target: editor, action: action)
            button.isBordered = false
            button.font = .systemFont(ofSize: NSFont.systemFontSize)
            button.toolTip = tip
            parent.effectiveAppearance.performAsCurrentDrawingAppearance {
                button.attributedTitle = NSAttributedString(string: title, attributes: [
                    .font: NSFont.systemFont(ofSize: NSFont.systemFontSize),
                    .foregroundColor: Paper.ink.usingColorSpace(.deviceRGB) ?? .labelColor
                ])
            }
            button.sizeToFit()
            button.frame.size.width += 14
            button.frame.size.height = max(button.frame.height + 6, 26)
            return button
        }

        var buttons: [NSButton] = []
        if editor.onAskSelection != nil {
            buttons.append(makeButton(title: "Ask Matilde", action: #selector(WritingTextView.askAboutSelection), tip: "Ask Matilde · ⇧⌘A"))
        }
        if editor.commentStore != nil {
            buttons.append(makeButton(title: "Comment", action: #selector(WritingTextView.addUserComment(_:)), tip: "Add comment · ⇧⌘K"))
        }

        let padX: CGFloat = 4
        let padY: CGFloat = 3
        let dividerWidth: CGFloat = 1
        let totalButtonsWidth = buttons.reduce(0) { $0 + $1.frame.width }
        let dividersCount = max(0, buttons.count - 1)
        let rowHeight = buttons.map(\.frame.height).max() ?? 26
        let size = NSSize(
            width: padX * 2 + totalButtonsWidth + CGFloat(dividersCount) * dividerWidth,
            height: padY * 2 + rowHeight
        )
        let screen = parent.screen?.visibleFrame ?? parent.frame
        let origin = NSPoint(x: max(screen.minX + 4, min(anchor.minX, screen.maxX - size.width - 4)),
                             y: min(anchor.maxY + 8, screen.maxY - size.height - 4))
        super.init(contentRect: NSRect(origin: origin, size: size), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        appearance = parent.effectiveAppearance
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        hidesOnDeactivate = true
        collectionBehavior = [.transient, .fullScreenAuxiliary]

        let surface = SelectionAssistSurface(frame: NSRect(origin: .zero, size: size))
        var x = padX
        for (index, button) in buttons.enumerated() {
            button.frame.origin = NSPoint(x: x, y: padY + (rowHeight - button.frame.height) / 2)
            surface.addSubview(button)
            x += button.frame.width
            if index < buttons.count - 1 {
                let divider = NSView(frame: NSRect(x: x, y: padY + 5, width: dividerWidth, height: max(8, rowHeight - 10)))
                divider.wantsLayer = true
                parent.effectiveAppearance.performAsCurrentDrawingAppearance {
                    divider.layer?.backgroundColor = Paper.ink.withAlphaComponent(0.11).cgColor
                }
                surface.addSubview(divider)
                x += dividerWidth
            }
        }
        contentView = surface
        for name in [NSWindow.didResignKeyNotification, NSWindow.didResizeNotification] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: parent, queue: .main) { [weak editor] _ in editor?.hideSelectionAssist() })
        }
        if let clip = editor.enclosingScrollView?.contentView {
            observers.append(NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification, object: clip, queue: .main) { [weak editor] _ in editor?.hideSelectionAssist() })
        }
    }
    deinit { observers.forEach(NotificationCenter.default.removeObserver) }
}

extension WritingTextView {
    func hideSelectionAssist() {
        guard let panel = selectionAssistPanel else { return }
        panel.parent?.removeChildWindow(panel)
        panel.orderOut(nil)
        selectionAssistPanel = nil
    }
    func showSelectionAssist() {
        hideSelectionAssist()
        let selection = selectedRange()
        guard (onAskSelection != nil || commentStore != nil), selection.length > 0, window?.firstResponder === self,
              NSMaxRange(selection) <= (string as NSString).length, let window else { return }
        let anchor = firstRect(forCharacterRange: selection, actualRange: nil)
        guard visibleRect.intersects(convert(window.convertFromScreen(anchor), from: nil)) else { return }
        let panel = SelectionAssistPanel(editor: self, parent: window, anchor: anchor)
        selectionAssistPanel = panel
        window.addChildWindow(panel, ordered: .above)
        panel.orderFront(nil)
    }
    /// The selection, or else the paragraph around the insertion point without surrounding
    /// whitespace. Nil when that paragraph is empty.
    var askRange: NSRange? {
        let source = string as NSString
        let selection = selectedRange()
        guard selection.location != NSNotFound, NSMaxRange(selection) <= source.length else { return nil }
        if selection.length > 0 { return selection }
        guard source.length > 0 else { return nil }
        let paragraph = source.paragraphRange(for: NSRange(location: selection.location, length: 0))
        var start = paragraph.location, end = NSMaxRange(paragraph)
        let blank = CharacterSet.whitespacesAndNewlines
        func isBlank(_ index: Int) -> Bool { UnicodeScalar(source.character(at: index)).map { blank.contains($0) } ?? false }
        while start < end, isBlank(start) { start += 1 }
        while end > start, isBlank(end - 1) { end -= 1 }
        return end > start ? NSRange(location: start, length: end - start) : nil
    }
    /// Ask Matilde about the selection or current paragraph; on an empty line, review the draft.
    @objc func askAboutSelection() {
        hideSelectionAssist()
        onAskSelection?(askRange)
    }
}
