#if canImport(CoreText) && canImport(ImageIO)
import Foundation
import CoreGraphics
import CoreText
import ImageIO

/// The serif faces a PDF is set in: Newsreader (bundled with both apps, a variable font) when
/// its files are given, otherwise Georgia.
public struct PDFFonts: Sendable {
    public var regular: URL?
    public var italic: URL?

    public init(regular: URL?, italic: URL?) {
        self.regular = regular
        self.italic = italic
    }

    public static let system = PDFFonts(regular: nil, italic: nil)
}

/// DATA-04: a note as a PDF, drawn with CoreText into a PDF context (shared by the Mac and
/// iPhone apps). The page looks like the editor: serif type on calm margins, headings on the
/// editor's scale, quotes with a bar, code on a tinted ground, real checkboxes, and images
/// scaled to the text width. Web links stay clickable.
public enum PDFRenderer {
    public static func data(_ document: ExportDocument, page: DocxWriter.PageSize = .forRegion(), fonts: PDFFonts = .system,
                            style: PDFStyleSheet = PDFStyleSheet(), image: (String) -> Data? = { _ in nil }) -> Data {
        let output = NSMutableData()
        let size = CGSize(width: CGFloat(page.width) / 20, height: CGFloat(page.height) / 20)
        var box = CGRect(origin: .zero, size: size)
        var info: [CFString: Any] = [kCGPDFContextCreator: "Matilde"]
        if let title = document.title { info[kCGPDFContextTitle] = title }
        guard let consumer = CGDataConsumer(data: output as CFMutableData),
              let context = CGContext(consumer: consumer, mediaBox: &box, info as CFDictionary) else { return Data() }
        let layout = Layout(context: context, size: size, style: style, fonts: FontBook(fonts))
        layout.render(document, image: image)
        context.closePDF()
        return output as Data
    }

    // MARK: Fonts

    final class FontBook {
        private let regular: CTFontDescriptor?
        private let italic: CTFontDescriptor?
        private var cache: [String: CTFont] = [:]

        init(_ fonts: PDFFonts) {
            func descriptor(_ url: URL?) -> CTFontDescriptor? {
                guard let url, let list = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor] else { return nil }
                return list.first
            }
            regular = descriptor(fonts.regular)
            italic = descriptor(fonts.italic)
        }

        func serif(_ size: CGFloat, bold: Bool = false, italic wantsItalic: Bool = false) -> CTFont {
            let key = "s\(size)-\(bold)-\(wantsItalic)"
            if let font = cache[key] { return font }
            let font: CTFont
            if let base = wantsItalic ? (italic ?? regular) : regular {
                // Weight and optical size on Newsreader's axes, as in the editor.
                let axes: [NSNumber: NSNumber] = [
                    NSNumber(value: 0x77676874): NSNumber(value: bold ? 600 : 400),
                    NSNumber(value: 0x6F70737A): NSNumber(value: Double(min(72, max(6, size))))
                ]
                let attributes = [kCTFontVariationAttribute as String: axes] as CFDictionary
                var made = CTFontCreateWithFontDescriptor(CTFontDescriptorCreateCopyWithAttributes(base, attributes), size, nil)
                if wantsItalic, italic == nil {
                    made = CTFontCreateCopyWithSymbolicTraits(made, size, nil, .traitItalic, .traitItalic) ?? made
                }
                font = made
            } else {
                let name = bold ? (wantsItalic ? "Georgia-BoldItalic" : "Georgia-Bold") : (wantsItalic ? "Georgia-Italic" : "Georgia")
                font = CTFontCreateWithName(name as CFString, size, nil)
            }
            cache[key] = font
            return font
        }

        func mono(_ size: CGFloat, bold: Bool = false) -> CTFont {
            let key = "m\(size)-\(bold)"
            if let font = cache[key] { return font }
            let font = CTFontCreateWithName((bold ? "Menlo-Bold" : "Menlo-Regular") as CFString, size, nil)
            cache[key] = font
            return font
        }
    }

    // MARK: Layout

    static let linkKey = NSAttributedString.Key("MatildeExportLink")
    static let strikeKey = NSAttributedString.Key("MatildeExportStrike")
    static let fontKey = NSAttributedString.Key(kCTFontAttributeName as String)
    static let colorKey = NSAttributedString.Key(kCTForegroundColorAttributeName as String)

    enum Palette {
        static let ink = CGColor(red: 0x3D / 255, green: 0x40 / 255, blue: 0x38 / 255, alpha: 1)
        static let muted = CGColor(red: 0x7A / 255, green: 0x7A / 255, blue: 0x6E / 255, alpha: 1)
        static let accent = CGColor(red: 0x7A / 255, green: 0x52 / 255, blue: 0x3B / 255, alpha: 1)
        static let rule = CGColor(red: 0xD6 / 255, green: 0xD2 / 255, blue: 0xC8 / 255, alpha: 1)
        static let codeGround = CGColor(red: 0xF3 / 255, green: 0xF1 / 255, blue: 0xEC / 255, alpha: 1)
    }

    /// A line set and measured but not drawn yet.
    struct SetLine {
        let line: CTLine
        let ascent: CGFloat
        let descent: CGFloat
        var height: CGFloat { ascent + descent }
    }

    final class Layout {
        let context: CGContext
        let size: CGSize
        let style: PDFStyleSheet
        let fonts: FontBook
        /// Side margins 1.25 inch, top and bottom 1 inch (as in the Word export).
        let left: CGFloat = 90
        let top: CGFloat = 72
        let bottom: CGFloat = 72
        var textWidth: CGFloat { size.width - 2 * left }
        var pageNumber = 0
        /// Distance of the next line's top from the top of the page.
        var y: CGFloat = 0
        var pageOpen = false
        var atPageTop = true

        init(context: CGContext, size: CGSize, style: PDFStyleSheet, fonts: FontBook) {
            self.context = context; self.size = size; self.style = style; self.fonts = fonts
        }

        var bodySize: CGFloat { CGFloat(style.bodySize) }
        var limit: CGFloat { size.height - bottom }

        func render(_ document: ExportDocument, image: (String) -> Data?) {
            newPage()
            if let title = document.title {
                let lines = set(attributed([ExportRun(title)], font: fonts.serif(CGFloat(style.titleSize), bold: true)), width: textWidth)
                draw(lines, x: left, lineSpacing: 4)
                y += document.goal == nil ? 0 : 6
            }
            if let goal = document.goal {
                let lines = set(attributed([ExportRun(goal)], font: fonts.serif(CGFloat(style.goalSize), italic: true), color: Palette.muted), width: textWidth)
                draw(lines, x: left, lineSpacing: CGFloat(style.lineSpacing))
            }
            if document.title != nil || document.goal != nil { y += CGFloat(style.gapAfterHeader()) }

            var previous: ExportBlock?
            for (index, block) in document.blocks.enumerated() {
                if let previous, !atPageTop { y += CGFloat(style.gap(after: previous, before: block)) }
                let next = index + 1 < document.blocks.count ? document.blocks[index + 1] : nil
                drawBlock(block, next: next, image: image)
                previous = block
            }
            finishPage()
        }

        // MARK: Pages

        func newPage() {
            if pageOpen { finishPage() }
            context.beginPDFPage(nil)
            context.textMatrix = .identity
            pageOpen = true
            pageNumber += 1
            y = top
            atPageTop = true
        }

        func finishPage() {
            guard pageOpen else { return }
            let font = fonts.serif(CGFloat(style.footerSize))
            let lines = set(attributed([ExportRun("\(pageNumber)")], font: font, color: Palette.muted), width: textWidth)
            if let line = lines.first {
                let width = CGFloat(CTLineGetTypographicBounds(line.line, nil, nil, nil))
                context.textPosition = CGPoint(x: (size.width - width) / 2, y: bottom / 2 - line.ascent / 2)
                CTLineDraw(line.line, context)
            }
            context.endPDFPage()
            pageOpen = false
        }

        /// Starts a new page unless `height` still fits on this one.
        func ensure(_ height: CGFloat) {
            if y + height > limit, !atPageTop { newPage() }
        }

        // MARK: Blocks

        func drawBlock(_ block: ExportBlock, next: ExportBlock?, image: (String) -> Data?) {
            switch block {
            case .heading(let level, let runs):
                let size = CGFloat(style.headingSize(level))
                let lines = set(attributed(runs, font: fonts.serif(size, bold: true)), width: textWidth)
                let spacing = min(CGFloat(style.lineSpacing), (size * 0.2).rounded())
                // Keep a heading with the first lines that follow it.
                let height = lines.reduce(0) { $0 + $1.height + spacing } + (next == nil ? 0 : 2 * (bodySize * 1.3 + CGFloat(style.lineSpacing)))
                ensure(height)
                draw(lines, x: left, lineSpacing: spacing)

            case .paragraph(let runs):
                draw(set(attributed(runs, font: fonts.serif(bodySize)), width: textWidth), x: left, lineSpacing: CGFloat(style.lineSpacing))

            case .quote(let runs):
                let inset: CGFloat = 18
                let lines = set(attributed(runs, font: fonts.serif(bodySize, italic: true), color: Palette.muted), width: textWidth - inset)
                draw(lines, x: left + inset, lineSpacing: CGFloat(style.lineSpacing)) { top, bottom in
                    self.context.setFillColor(Palette.accent)
                    self.context.fill(CGRect(x: self.left, y: self.size.height - bottom, width: 2, height: bottom - top))
                }

            case .listItem(let kind, let level, _, let runs):
                let textX = left + CGFloat(style.indent(level: level))
                var color = Palette.ink
                if case .task(true) = kind { color = Palette.muted }
                let lines = set(attributed(runs, font: fonts.serif(bodySize), color: color), width: left + textWidth - textX)
                var firstLine = true
                draw(lines, x: textX, lineSpacing: CGFloat(style.lineSpacing)) { _, _ in } onLine: { line, baseline in
                    guard firstLine else { return }
                    firstLine = false
                    self.drawMarker(kind, textX: textX, baseline: baseline, line: line)
                }

            case .code(let text, _):
                let padding: CGFloat = 8
                let font = fonts.mono(CGFloat(style.codeSize))
                let source = text.isEmpty ? " " : text
                var lines: [SetLine] = []
                for part in source.components(separatedBy: "\n") {
                    let string = NSAttributedString(string: part.isEmpty ? " " : part, attributes: [PDFRenderer.fontKey: font, PDFRenderer.colorKey: Palette.ink])
                    lines += set(string, width: textWidth - 2 * padding)
                }
                y += padding
                draw(lines, x: left + padding, lineSpacing: 2, padding: padding) { top, bottom in
                    self.context.setFillColor(Palette.codeGround)
                    self.context.fill(CGRect(x: self.left, y: self.size.height - bottom - padding, width: self.textWidth,
                                             height: bottom - top + 2 * padding))
                }
                y += padding

            case .divider:
                ensure(12)
                let width = textWidth * 0.3
                context.setStrokeColor(Palette.rule)
                context.setLineWidth(0.75)
                context.move(to: CGPoint(x: left + (textWidth - width) / 2, y: size.height - y - 6))
                context.addLine(to: CGPoint(x: left + (textWidth + width) / 2, y: size.height - y - 6))
                context.strokePath()
                y += 12
                atPageTop = false

            case .image(let alt, let source):
                if let data = image(source), let picture = Self.image(data) {
                    drawImage(picture)
                } else if !alt.isEmpty {
                    draw(set(attributed([ExportRun(alt)], font: fonts.serif(bodySize, italic: true), color: Palette.muted), width: textWidth),
                         x: left, lineSpacing: CGFloat(style.lineSpacing))
                }
            }
        }

        func drawMarker(_ kind: ExportListKind, textX: CGFloat, baseline: CGFloat, line: SetLine) {
            switch kind {
            case .bullet, .ordered:
                let marker: String
                if case .ordered(let number) = kind { marker = "\(number)." } else { marker = "•" }
                let set = self.set(attributed([ExportRun(marker)], font: fonts.serif(bodySize)), width: 200)
                guard let markerLine = set.first else { return }
                let width = CGFloat(CTLineGetTypographicBounds(markerLine.line, nil, nil, nil))
                context.textPosition = CGPoint(x: textX - 7 - width, y: size.height - baseline)
                CTLineDraw(markerLine.line, context)
            case .task(let checked):
                let side = (bodySize * 0.75).rounded()
                let box = CGRect(x: textX - 7 - side, y: size.height - baseline - 1, width: side, height: side)
                context.setStrokeColor(checked ? Palette.muted : Palette.ink)
                context.setLineWidth(0.9)
                context.addPath(CGPath(roundedRect: box, cornerWidth: 2, cornerHeight: 2, transform: nil))
                context.strokePath()
                if checked {
                    context.setLineWidth(1.2)
                    context.setLineCap(.round)
                    context.setLineJoin(.round)
                    context.move(to: CGPoint(x: box.minX + side * 0.22, y: box.minY + side * 0.52))
                    context.addLine(to: CGPoint(x: box.minX + side * 0.42, y: box.minY + side * 0.28))
                    context.addLine(to: CGPoint(x: box.minX + side * 0.8, y: box.minY + side * 0.76))
                    context.strokePath()
                }
            }
        }

        func drawImage(_ picture: CGImage) {
            let pixelWidth = CGFloat(picture.width), pixelHeight = CGFloat(picture.height)
            guard pixelWidth > 0, pixelHeight > 0 else { return }
            // Screenshots and photos are usually made at twice the point size.
            var width = min(textWidth, pixelWidth / 2)
            var height = width * pixelHeight / pixelWidth
            let maxHeight = limit - top
            if height > maxHeight { height = maxHeight; width = height * pixelWidth / pixelHeight }
            ensure(height)
            let rect = CGRect(x: left + (textWidth - width) / 2, y: size.height - y - height, width: width, height: height)
            context.interpolationQuality = .high
            context.draw(picture, in: rect)
            y += height
            atPageTop = false
        }

        static func image(_ data: Data) -> CGImage? {
            guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 3000
            ]
            return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
        }

        // MARK: Text

        func attributed(_ runs: [ExportRun], font: CTFont, color: CGColor = Palette.ink) -> NSAttributedString {
            let result = NSMutableAttributedString()
            let size = CTFontGetSize(font)
            let traits = CTFontGetSymbolicTraits(font)
            let baseBold = traits.contains(.traitBold) || isHeavy(font)
            let baseItalic = traits.contains(.traitItalic)
            for run in runs where !run.text.isEmpty {
                let runFont: CTFont
                if run.code {
                    runFont = fonts.mono((size * 0.88 * 2).rounded() / 2, bold: run.bold || baseBold)
                } else {
                    runFont = fonts.serif(size, bold: run.bold || baseBold, italic: run.italic != baseItalic)
                }
                var attributes: [NSAttributedString.Key: Any] = [PDFRenderer.fontKey: runFont, PDFRenderer.colorKey: color]
                if let link = run.link, URL(string: link) != nil {
                    attributes[PDFRenderer.linkKey] = link
                    attributes[PDFRenderer.colorKey] = Palette.accent
                }
                if run.strikethrough { attributes[PDFRenderer.strikeKey] = true }
                result.append(NSAttributedString(string: run.text, attributes: attributes))
            }
            if result.length == 0 {
                result.append(NSAttributedString(string: " ", attributes: [PDFRenderer.fontKey: font, PDFRenderer.colorKey: color]))
            }
            return result
        }

        private func isHeavy(_ font: CTFont) -> Bool {
            guard let axes = CTFontCopyVariation(font) as? [NSNumber: NSNumber] else { return false }
            return (axes[NSNumber(value: 0x77676874)]?.doubleValue ?? 400) >= 600
        }

        func set(_ string: NSAttributedString, width: CGFloat) -> [SetLine] {
            let typesetter = CTTypesetterCreateWithAttributedString(string as CFAttributedString)
            var lines: [SetLine] = []
            var start = 0
            let length = string.length
            while start < length {
                var count = CTTypesetterSuggestLineBreak(typesetter, start, Double(max(20, width)))
                if count <= 0 { count = 1 }
                let line = CTTypesetterCreateLine(typesetter, CFRange(location: start, length: count))
                var ascent: CGFloat = 0, descent: CGFloat = 0, leading: CGFloat = 0
                _ = CTLineGetTypographicBounds(line, &ascent, &descent, &leading)
                lines.append(SetLine(line: line, ascent: ascent.rounded(.up), descent: descent.rounded(.up)))
                start += count
            }
            return lines
        }

        /// Draws lines top to bottom from `y`, breaking pages between lines. `background` is
        /// called once per page fragment (with its top and bottom, from the page top) before the
        /// fragment's text is drawn; `onLine` after each line, with its baseline.
        func draw(_ lines: [SetLine], x: CGFloat, lineSpacing: CGFloat, padding: CGFloat = 0,
                  background: ((CGFloat, CGFloat) -> Void)? = nil, onLine: ((SetLine, CGFloat) -> Void)? = nil) {
            var index = 0
            while index < lines.count {
                if y + lines[index].height + padding > limit, !atPageTop {
                    newPage()
                    y += padding
                }
                // The lines that fit on this page.
                var end = index
                var bottom = y
                while end < lines.count {
                    let height = lines[end].height + (end > index ? lineSpacing : 0)
                    if bottom + height + padding > limit, end > index { break }
                    bottom += height
                    end += 1
                }
                background?(y, bottom)
                for position in index..<end {
                    if position > index { y += lineSpacing }
                    let line = lines[position]
                    let baseline = y + line.ascent
                    context.textPosition = CGPoint(x: x, y: size.height - baseline)
                    CTLineDraw(line.line, context)
                    decorate(line, x: x, baseline: baseline)
                    onLine?(line, baseline)
                    y += line.height
                }
                atPageTop = false
                index = end
            }
        }

        /// Links (clickable, underlined) and strikethrough, which CoreText leaves to the caller.
        func decorate(_ line: SetLine, x: CGFloat, baseline: CGFloat) {
            guard let runs = CTLineGetGlyphRuns(line.line) as? [CTRun] else { return }
            let pageBaseline = size.height - baseline
            for run in runs {
                let attributes = CTRunGetAttributes(run) as NSDictionary
                let link = attributes[PDFRenderer.linkKey.rawValue] as? String
                let strike = attributes[PDFRenderer.strikeKey.rawValue] as? Bool ?? false
                guard link != nil || strike else { continue }
                let range = CTRunGetStringRange(run)
                let start = CTLineGetOffsetForStringIndex(line.line, range.location, nil)
                let end = CTLineGetOffsetForStringIndex(line.line, range.location + range.length, nil)
                let font = attributes[PDFRenderer.fontKey.rawValue].map { $0 as! CTFont }
                let fontSize = font.map(CTFontGetSize) ?? bodySize
                if strike {
                    let middle = pageBaseline + (font.map(CTFontGetXHeight) ?? fontSize * 0.45) / 2
                    context.setStrokeColor(Palette.muted)
                    context.setLineWidth(max(0.6, fontSize / 18))
                    context.move(to: CGPoint(x: x + start, y: middle))
                    context.addLine(to: CGPoint(x: x + end, y: middle))
                    context.strokePath()
                }
                if let link, let url = URL(string: link) {
                    context.setStrokeColor(Palette.accent.copy(alpha: 0.5) ?? Palette.accent)
                    context.setLineWidth(0.6)
                    context.move(to: CGPoint(x: x + start, y: pageBaseline - 1.5))
                    context.addLine(to: CGPoint(x: x + end, y: pageBaseline - 1.5))
                    context.strokePath()
                    let rect = CGRect(x: x + start, y: pageBaseline - line.descent, width: end - start, height: line.height)
                    context.setURL(url as CFURL, for: rect)
                }
            }
        }
    }
}
#endif
