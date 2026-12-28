import Foundation

/// DATA-04: a small, dependency-free Word (.docx) writer. Notes map onto Word's built-in styles
/// (Title, Subtitle, Heading 1–6, Quote, List Paragraph with real bullets and numbering, Hyperlink),
/// so the document opens with a proper outline and navigation in Word and Pages and restyles
/// with the reader's own templates.
public enum DocxWriter {
    /// Page size in twentieths of a point, chosen from the region (US Letter or A4).
    public struct PageSize: Equatable {
        public var width: Int
        public var height: Int
        public static let letter = PageSize(width: 12240, height: 15840)
        public static let a4 = PageSize(width: 11906, height: 16838)

        public static func forRegion(_ locale: Locale = .current) -> PageSize {
            let letterRegions: Set<String> = ["US", "CA", "MX", "PH", "CL", "CO", "VE", "PR", "GT", "CR", "PA", "DO", "SV", "NI", "HN", "BZ"]
            return letterRegions.contains(locale.region?.identifier ?? "") ? PageSize.letter : PageSize.a4
        }
    }

    /// Side margins: 1.25 inch, top and bottom 1 inch.
    static let sideMargin = 1800
    static let verticalMargin = 1440

    /// The .docx file. `image` returns the bytes of an image reference (relative to the note),
    /// or nil to leave it out.
    public static func data(_ document: ExportDocument, page: PageSize = .forRegion(), image: @escaping (String) -> Data? = { _ in nil },
                            date: Date = Date()) -> Data {
        var archive = ZipArchive()
        let body = Body(page: page, image: image)
        let documentXML = body.document(document)
        archive.add("[Content_Types].xml", contentTypes(media: body.media.map(\.name)))
        archive.add("_rels/.rels", rootRelationships)
        archive.add("docProps/core.xml", core(title: document.title ?? "", date: date))
        archive.add("docProps/app.xml", app)
        archive.add("word/document.xml", documentXML)
        archive.add("word/styles.xml", styles)
        archive.add("word/numbering.xml", body.numbering())
        archive.add("word/footer1.xml", footer)
        archive.add("word/_rels/document.xml.rels", body.relationships())
        for item in body.media { archive.add("word/media/\(item.name)", item.data) }
        return archive.data(date: date)
    }

    // MARK: Body

    /// Builds `document.xml` and collects the hyperlinks, images and numbered lists it needs.
    final class Body {
        let page: PageSize
        let image: (String) -> Data?
        private(set) var links: [String] = []
        private(set) var media: [(name: String, data: Data, id: String)] = []
        /// Ordered lists, each with its own restartable numbering instance: (numId, start).
        private(set) var orderedLists: [Int: (numId: Int, start: Int)] = [:]
        private var nextNumID = 2
        private var drawingID = 1

        init(page: PageSize, image: @escaping (String) -> Data?) {
            self.page = page
            self.image = image
        }

        var textWidthTwips: Int { page.width - 2 * DocxWriter.sideMargin }

        func document(_ document: ExportDocument) -> String {
            var xml = ""
            if let title = document.title { xml += paragraph(style: "Title", runs: [ExportRun(title)]) }
            if let goal = document.goal { xml += paragraph(style: "Subtitle", runs: [ExportRun(goal)]) }
            for block in document.blocks { xml += self.block(block) }
            if xml.isEmpty { xml = "<w:p/>" }
            let sectPr = """
            <w:sectPr><w:footerReference w:type="default" r:id="rIdFooter"/>\
            <w:pgSz w:w="\(page.width)" w:h="\(page.height)"/>\
            <w:pgMar w:top="\(DocxWriter.verticalMargin)" w:right="\(DocxWriter.sideMargin)" w:bottom="\(DocxWriter.verticalMargin)" \
            w:left="\(DocxWriter.sideMargin)" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>
            """
            return """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="\(ns.w)" xmlns:r="\(ns.r)" xmlns:wp="\(ns.wp)" xmlns:a="\(ns.a)" xmlns:pic="\(ns.pic)">\
            <w:body>\(xml)\(sectPr)</w:body></w:document>
            """
        }

        func block(_ block: ExportBlock) -> String {
            switch block {
            case .heading(let level, let runs):
                return paragraph(style: "Heading\(min(6, max(1, level)))", runs: runs)
            case .paragraph(let runs):
                return paragraph(style: nil, runs: runs)
            case .quote(let runs):
                return paragraph(style: "Quote", runs: runs)
            case .listItem(let kind, let level, let list, let runs):
                switch kind {
                case .bullet:
                    return paragraph(style: "ListParagraph", runs: runs, numbering: (1, level))
                case .ordered(let number):
                    if orderedLists[list] == nil { orderedLists[list] = (nextNumID, number); nextNumID += 1 }
                    return paragraph(style: "ListParagraph", runs: runs, numbering: (orderedLists[list]!.numId, level))
                case .task(let checked):
                    // A checkbox glyph with a hanging indent, like a list without a bullet.
                    let indent = 720 * (level + 1)
                    let properties = "<w:ind w:left=\"\(indent)\" w:hanging=\"360\"/>"
                    return paragraph(style: "ListParagraph", runs: [ExportRun(checked ? "☑\t" : "☐\t")] + runs,
                                     extraProperties: properties, muted: checked)
                }
            case .code(let text, _):
                let lines = text.components(separatedBy: "\n")
                let runs = lines.enumerated().map { index, line in
                    (index > 0 ? "<w:r><w:br/></w:r>" : "") + "<w:r>\(textXML(line))</w:r>"
                }.joined()
                return "<w:p><w:pPr><w:pStyle w:val=\"CodeBlock\"/></w:pPr>\(runs)</w:p>"
            case .divider:
                return "<w:p><w:pPr><w:pStyle w:val=\"Divider\"/></w:pPr></w:p>"
            case .image(let alt, let source):
                guard let data = image(source), let size = ImageSize.read(data) else {
                    return alt.isEmpty ? "" : paragraph(style: nil, runs: [ExportRun(alt, italic: true)])
                }
                return drawing(data: data, size: size, alt: alt)
            }
        }

        func paragraph(style: String?, runs: [ExportRun], numbering: (Int, Int)? = nil, extraProperties: String = "", muted: Bool = false) -> String {
            var properties = ""
            if let style { properties += "<w:pStyle w:val=\"\(style)\"/>" }
            if let (numID, level) = numbering {
                properties += "<w:numPr><w:ilvl w:val=\"\(level)\"/><w:numId w:val=\"\(numID)\"/></w:numPr>"
            }
            properties += extraProperties
            // Done checklist items are muted, as in the editor.
            let content = runs.map { run($0, color: muted ? DocxWriter.muted : nil) }.joined()
            return "<w:p>" + (properties.isEmpty ? "" : "<w:pPr>\(properties)</w:pPr>") + content + "</w:p>"
        }

        func run(_ run: ExportRun, color: String? = nil) -> String {
            var properties = ""
            if run.link != nil { properties += "<w:rStyle w:val=\"Hyperlink\"/>" }
            else if run.code { properties += "<w:rStyle w:val=\"InlineCode\"/>" }
            if run.bold { properties += "<w:b/>" }
            if run.italic { properties += "<w:i/>" }
            if run.strikethrough { properties += "<w:strike/>" }
            if let color, run.link == nil { properties += "<w:color w:val=\"\(color)\"/>" }
            let xml = "<w:r>" + (properties.isEmpty ? "" : "<w:rPr>\(properties)</w:rPr>") + textXML(run.text) + "</w:r>"
            guard let link = run.link else { return xml }
            return "<w:hyperlink r:id=\"\(linkID(link))\" w:history=\"1\">\(xml)</w:hyperlink>"
        }

        private func linkID(_ link: String) -> String {
            if let index = links.firstIndex(of: link) { return "rIdLink\(index + 1)" }
            links.append(link)
            return "rIdLink\(links.count)"
        }

        private func drawing(data: Data, size: ImageSize, alt: String) -> String {
            let id = "rIdImage\(media.count + 1)"
            let name = "image\(media.count + 1).\(size.format)"
            media.append((name: name, data: data, id: id))
            // 96 pixels per inch (9525 EMU per pixel), scaled down to the text width and 8 inches high.
            let maxWidth = Double(textWidthTwips) * 635
            let maxHeight = 8.0 * 914400
            var width = Double(size.width) * 9525, height = Double(size.height) * 9525
            let scale = min(1, maxWidth / width, maxHeight / height)
            width *= scale; height *= scale
            let cx = Int(width), cy = Int(height)
            let number = drawingID
            drawingID += 1
            return """
            <w:p><w:pPr><w:pStyle w:val="Picture"/></w:pPr><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">\
            <wp:extent cx="\(cx)" cy="\(cy)"/><wp:docPr id="\(number)" name="Picture \(number)" descr="\(escape(alt))"/>\
            <wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr>\
            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic>\
            <pic:nvPicPr><pic:cNvPr id="\(number)" name="\(name)"/><pic:cNvPicPr/></pic:nvPicPr>\
            <pic:blipFill><a:blip r:embed="\(id)"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="\(cx)" cy="\(cy)"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>\
            </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
            """
        }

        func relationships() -> String {
            var xml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">\
            <Relationship Id="rIdStyles" Type="\(ns.rel)/styles" Target="styles.xml"/>\
            <Relationship Id="rIdNumbering" Type="\(ns.rel)/numbering" Target="numbering.xml"/>\
            <Relationship Id="rIdFooter" Type="\(ns.rel)/footer" Target="footer1.xml"/>
            """
            for (index, link) in links.enumerated() {
                xml += "<Relationship Id=\"rIdLink\(index + 1)\" Type=\"\(ns.rel)/hyperlink\" Target=\"\(escape(link))\" TargetMode=\"External\"/>"
            }
            for item in media {
                xml += "<Relationship Id=\"\(item.id)\" Type=\"\(ns.rel)/image\" Target=\"media/\(item.name)\"/>"
            }
            return xml + "</Relationships>"
        }

        func numbering() -> String {
            let bullets = ["•", "◦", "▪", "•", "◦", "▪"]
            let formats = ["decimal", "lowerLetter", "lowerRoman", "decimal", "lowerLetter", "lowerRoman"]
            func level(_ index: Int, format: String, text: String) -> String {
                """
                <w:lvl w:ilvl="\(index)"><w:start w:val="1"/><w:numFmt w:val="\(format)"/><w:lvlText w:val="\(text)"/>\
                <w:lvlJc w:val="left"/><w:pPr><w:ind w:left="\(720 * (index + 1))" w:hanging="360"/></w:pPr></w:lvl>
                """
            }
            var xml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:numbering xmlns:w="\(ns.w)">\
            <w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>
            """
            xml += (0..<6).map { level($0, format: "bullet", text: bullets[$0]) }.joined()
            xml += "</w:abstractNum><w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"hybridMultilevel\"/>"
            xml += (0..<6).map { level($0, format: formats[$0], text: "%\($0 + 1).") }.joined()
            xml += "</w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>"
            for list in orderedLists.values.sorted(by: { $0.numId < $1.numId }) {
                xml += "<w:num w:numId=\"\(list.numId)\"><w:abstractNumId w:val=\"1\"/>"
                xml += (0..<6).map { "<w:lvlOverride w:ilvl=\"\($0)\"><w:startOverride w:val=\"\($0 == 0 ? list.start : 1)\"/></w:lvlOverride>" }.joined()
                xml += "</w:num>"
            }
            return xml + "</w:numbering>"
        }
    }

    // MARK: Text

    /// `<w:t>` runs for text, with tabs as `<w:tab/>`; characters XML can't hold are dropped.
    static func textXML(_ text: String) -> String {
        text.components(separatedBy: "\t").map { "<w:t xml:space=\"preserve\">\(escape($0))</w:t>" }.joined(separator: "<w:tab/>")
    }

    static func escape(_ text: String) -> String {
        var result = ""
        result.reserveCapacity(text.count)
        for scalar in text.unicodeScalars {
            switch scalar {
            case "&": result += "&amp;"
            case "<": result += "&lt;"
            case ">": result += "&gt;"
            case "\"": result += "&quot;"
            default:
                let value = scalar.value
                if value == 0x9 || value == 0xA || value == 0xD || (value >= 0x20 && value != 0xFFFE && value != 0xFFFF) {
                    result.unicodeScalars.append(scalar)
                }
            }
        }
        return result
    }

    // MARK: Package parts

    enum ns {
        static let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
        static let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
        static let wp = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
        static let a = "http://schemas.openxmlformats.org/drawingml/2006/main"
        static let pic = "http://schemas.openxmlformats.org/drawingml/2006/picture"
        static let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    }

    static func contentTypes(media: [String]) -> String {
        let extensions = Set(media.map { ($0 as NSString).pathExtension })
        let defaults = extensions.sorted().map { ext in
            "<Default Extension=\"\(ext)\" ContentType=\"image/\(ext == "jpg" ? "jpeg" : ext)\"/>"
        }.joined()
        let main = "application/vnd.openxmlformats-officedocument.wordprocessingml"
        return """
        <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">\
        <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>\
        <Default Extension="xml" ContentType="application/xml"/>\(defaults)\
        <Override PartName="/word/document.xml" ContentType="\(main).document.main+xml"/>\
        <Override PartName="/word/styles.xml" ContentType="\(main).styles+xml"/>\
        <Override PartName="/word/numbering.xml" ContentType="\(main).numbering+xml"/>\
        <Override PartName="/word/footer1.xml" ContentType="\(main).footer+xml"/>\
        <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>\
        <Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>\
        </Types>
        """
    }

    static let rootRelationships = """
    <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
    <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">\
    <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>\
    <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>\
    <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/>\
    </Relationships>
    """

    static func core(title: String, date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        let stamp = formatter.string(from: date)
        return """
        <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" \
        xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" \
        xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>\(escape(title))</dc:title>\
        <dcterms:created xsi:type="dcterms:W3CDTF">\(stamp)</dcterms:created>\
        <dcterms:modified xsi:type="dcterms:W3CDTF">\(stamp)</dcterms:modified></cp:coreProperties>
        """
    }

    static let app = """
    <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
    <Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Matilde</Application></Properties>
    """

    static let footer = """
    <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
    <w:ftr xmlns:w="\(ns.w)"><w:p><w:pPr><w:pStyle w:val="Footer"/><w:jc w:val="center"/></w:pPr>\
    <w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>\
    <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:ftr>
    """

    /// Colours from the editor's paper palette: olive-gray ink, muted gray, brown accent.
    static let ink = "3D4038", muted = "7A7A6E", accent = "7A523B"
    static let serif = "Georgia", mono = "Menlo"

    static let styles: String = {
        func heading(_ level: Int, size: Int, before: Int, after: Int) -> String {
            """
            <w:style w:type="paragraph" w:styleId="Heading\(level)"><w:name w:val="heading \(level)"/><w:basedOn w:val="Normal"/>\
            <w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/>\
            <w:spacing w:before="\(before)" w:after="\(after)" w:line="276" w:lineRule="auto"/><w:outlineLvl w:val="\(level - 1)"/></w:pPr>\
            <w:rPr><w:b/><w:bCs/><w:sz w:val="\(size)"/><w:szCs w:val="\(size)"/></w:rPr></w:style>
            """
        }
        return """
        <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <w:styles xmlns:w="\(ns.w)">\
        <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="\(serif)" w:hAnsi="\(serif)" w:eastAsia="\(serif)" w:cs="\(serif)"/>\
        <w:color w:val="\(ink)"/><w:sz w:val="23"/><w:szCs w:val="23"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault>\
        <w:pPrDefault><w:pPr><w:spacing w:after="180" w:line="348" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>\
        <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>\
        <w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Subtitle"/>\
        <w:uiPriority w:val="10"/><w:qFormat/><w:pPr><w:spacing w:after="120" w:line="264" w:lineRule="auto"/></w:pPr>\
        <w:rPr><w:b/><w:bCs/><w:sz w:val="44"/><w:szCs w:val="44"/></w:rPr></w:style>\
        <w:style w:type="paragraph" w:styleId="Subtitle"><w:name w:val="Subtitle"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>\
        <w:uiPriority w:val="11"/><w:qFormat/><w:pPr><w:spacing w:after="480"/></w:pPr>\
        <w:rPr><w:i/><w:iCs/><w:color w:val="\(muted)"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:style>\
        \(heading(1, size: 33, before: 480, after: 140))\(heading(2, size: 29, before: 400, after: 120))\
        \(heading(3, size: 26, before: 320, after: 100))\(heading(4, size: 23, before: 280, after: 80))\
        \(heading(5, size: 23, before: 280, after: 80))\(heading(6, size: 23, before: 280, after: 80))\
        <w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>\
        <w:uiPriority w:val="29"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val="single" w:sz="12" w:space="12" w:color="\(accent)"/></w:pBdr>\
        <w:spacing w:after="60"/><w:ind w:left="360" w:right="360"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val="\(muted)"/></w:rPr></w:style>\
        <w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/>\
        <w:uiPriority w:val="34"/><w:qFormat/><w:pPr><w:spacing w:after="60"/><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style>\
        <w:style w:type="paragraph" w:customStyle="1" w:styleId="CodeBlock"><w:name w:val="Code Block"/><w:basedOn w:val="Normal"/>\
        <w:next w:val="Normal"/><w:qFormat/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F3F1EC"/>\
        <w:spacing w:after="180" w:line="264" w:lineRule="auto"/><w:ind w:left="120" w:right="120"/></w:pPr>\
        <w:rPr><w:rFonts w:ascii="\(mono)" w:hAnsi="\(mono)" w:cs="\(mono)"/><w:sz w:val="19"/><w:szCs w:val="19"/></w:rPr></w:style>\
        <w:style w:type="paragraph" w:customStyle="1" w:styleId="Divider"><w:name w:val="Divider"/><w:basedOn w:val="Normal"/>\
        <w:next w:val="Normal"/><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="4" w:space="1" w:color="D6D2C8"/></w:pBdr>\
        <w:spacing w:before="240" w:after="360"/><w:ind w:left="3000" w:right="3000"/></w:pPr></w:style>\
        <w:style w:type="paragraph" w:customStyle="1" w:styleId="Picture"><w:name w:val="Picture"/><w:basedOn w:val="Normal"/>\
        <w:pPr><w:spacing w:before="120" w:after="240"/><w:jc w:val="center"/></w:pPr></w:style>\
        <w:style w:type="paragraph" w:styleId="Footer"><w:name w:val="footer"/><w:basedOn w:val="Normal"/>\
        <w:rPr><w:color w:val="\(muted)"/><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr></w:style>\
        <w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:uiPriority w:val="99"/>\
        <w:rPr><w:color w:val="\(accent)"/><w:u w:val="single"/></w:rPr></w:style>\
        <w:style w:type="character" w:customStyle="1" w:styleId="InlineCode"><w:name w:val="Inline Code"/>\
        <w:rPr><w:rFonts w:ascii="\(mono)" w:hAnsi="\(mono)" w:cs="\(mono)"/><w:sz w:val="20"/><w:szCs w:val="20"/>\
        <w:shd w:val="clear" w:color="auto" w:fill="F3F1EC"/></w:rPr></w:style>\
        </w:styles>
        """
    }()
}

/// Pixel size and format of a PNG, JPEG or GIF, read from its header.
public struct ImageSize: Equatable {
    public var width: Int
    public var height: Int
    /// File extension: png, jpeg or gif.
    public var format: String

    public static func read(_ data: Data) -> ImageSize? {
        let bytes = [UInt8](data.prefix(512 * 1024))
        func u16be(_ at: Int) -> Int { Int(bytes[at]) << 8 | Int(bytes[at + 1]) }
        if bytes.count >= 24, bytes.starts(with: [0x89, 0x50, 0x4E, 0x47]) {
            let width = u16be(16) << 16 | u16be(18), height = u16be(20) << 16 | u16be(22)
            return width > 0 && height > 0 ? ImageSize(width: width, height: height, format: "png") : nil
        }
        if bytes.count >= 10, bytes.starts(with: Array("GIF".utf8)) {
            let width = Int(bytes[6]) | Int(bytes[7]) << 8, height = Int(bytes[8]) | Int(bytes[9]) << 8
            return width > 0 && height > 0 ? ImageSize(width: width, height: height, format: "gif") : nil
        }
        if bytes.count >= 4, bytes[0] == 0xFF, bytes[1] == 0xD8 {
            var index = 2
            while index + 9 < bytes.count {
                guard bytes[index] == 0xFF else { index += 1; continue }
                let marker = bytes[index + 1]
                if marker == 0xD8 || marker == 0x01 || (0xD0...0xD7).contains(marker) || marker == 0xFF { index += marker == 0xFF ? 1 : 2; continue }
                let length = u16be(index + 2)
                if (0xC0...0xCF).contains(marker), marker != 0xC4, marker != 0xC8, marker != 0xCC {
                    let height = u16be(index + 5), width = u16be(index + 7)
                    return width > 0 && height > 0 ? ImageSize(width: width, height: height, format: "jpeg") : nil
                }
                index += 2 + length
            }
        }
        return nil
    }
}
