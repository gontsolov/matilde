import SwiftUI
import UniformTypeIdentifiers
import MatildeKit

/// Opens a note by id: makes its editor model once and keeps it while the note is shown.
struct NoteScreen: View {
    let draftID: Draft.ID
    @Environment(NoteLibrary.self) private var library
    @State private var model: NoteEditorModel?

    var body: some View {
        Group {
            if let model {
                NoteEditorView(model: model)
            } else {
                Paper.background.ignoresSafeArea()
            }
        }
        .onAppear {
            guard model == nil, let draft = library.draft(id: draftID) else { return }
            model = NoteEditorModel(library: library, draft: draft)
        }
        .id(draftID)
    }
}

/// IOS-05: an open note. Title and goal on top, the writing below; autosaves while typing.
struct NoteEditorView: View {
    @Bindable var model: NoteEditorModel
    @ObservedObject private var review: WritingReviewModel
    @Environment(NoteLibrary.self) private var library
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @Environment(WritingSessionController.self) private var sessions

    init(model: NoteEditorModel) {
        self.model = model
        review = model.review
    }

    var body: some View {
        // The text view runs under the navigation bar, the home indicator and the keyboard
        // (frame edge to edge); its insets keep the text clear of them and the bars' soft scroll
        // edge fades the text out underneath instead of a hard cut (`NoteUITextView`).
        NoteTextView(model: model, highlights: highlights)
            .ignoresSafeArea(.container, edges: .vertical)
            .ignoresSafeArea(.keyboard)
            .scrollEdgeEffectStyle(.soft, for: .vertical)
            .background(Paper.background.ignoresSafeArea())
            .navigationBarTitleDisplayMode(.inline)
        .toolbar { toolbar }
        .sheet(item: $model.sheet) { sheet in
            switch sheet {
            case .comments: CommentsSheet(model: model, review: review)
            case .comment(let comment): CommentSheet(model: model, comment: comment)
            case .thread(let runID, let commentID): ThreadSheet(model: model, review: review, runID: runID, commentID: commentID)
            }
        }
        .onChange(of: model.sheet) { _, sheet in
            if sheet != nil { model.revealSheetPassage() }
        }
        .alert("Ask Matilde", isPresented: Binding(get: { review.error != nil && model.sheet == nil }, set: { if !$0 { review.error = nil } })) {
            Button("OK", role: .cancel) { review.error = nil }
        } message: {
            Text(review.error ?? "")
        }
        .onAppear {
            let open = model
            library.flushOpenNote = { [weak open] in open?.flush() }
        }
        .onDisappear {
            model.flush()
            library.flushOpenNote = nil
        }
        .onChange(of: scenePhase) { _, phase in if phase != .active { model.flush() } }
        .onChange(of: library.remoteRevision) { _, _ in model.remoteChanged() }
        .onChange(of: model.gone) { _, gone in if gone { dismiss() } }
        .modifier(WritingSessionHost(model: model))
    }

    private var highlights: [TextHighlight] {
        _ = review.history
        // A writing session (UI-32) sets comments aside; an open comment sheet still shows its passage.
        if sessions.isActive && model.sheet == nil { return [] }
        let comments = model.comments.comments.filter(\.attached).map { TextHighlight(kind: .comment, range: $0.range) }
        let threads = model.threads.map { TextHighlight(kind: $0.comment.isUnread ? .unreadThread : .thread, range: $0.comment.range) }
        let focus = model.sheetPassage.map { [TextHighlight(kind: .focus, range: $0)] } ?? []
        return comments + threads + focus
    }

    private var unreadCount: Int { model.threads.filter { $0.comment.isUnread }.count }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            CollapsedTitle(model: model)
        }
        .sharedBackgroundVisibility(.hidden)
        ToolbarItem(placement: .topBarTrailing) {
            SessionToolbarButton()
        }
        ToolbarItem(placement: .topBarTrailing) {
            if review.isRunning {
                ProgressView().accessibilityLabel("Matilde is reading")
            }
        }
        ToolbarItem(placement: .topBarTrailing) {
            Button {
                model.flush()
                model.sheet = .comments
            } label: {
                Label("Comments", systemImage: unreadCount > 0 ? "text.bubble.fill" : "text.bubble")
            }
        }
        ToolbarItem(placement: .topBarTrailing) {
            NoteMoreMenu(model: model, review: review) {
                library.trash(model.draft)
                dismiss()
            }
        }
    }
}

/// The note's "More" menu. Its own view (PERF-01): it reads the whole text (sharing, whether
/// there is anything to review), so typing re-renders only this menu, not the editor screen.
private struct NoteMoreMenu: View {
    @Bindable var model: NoteEditorModel
    @ObservedObject var review: WritingReviewModel
    let delete: () -> Void

    var body: some View {
        Menu {
            Button("Ask Matilde to Review", systemImage: "sparkles") { model.reviewNote() }
                .disabled(review.isRunning || model.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            ShareLink(item: model.markdownForSharing, subject: Text(model.title), preview: SharePreview(model.title.isEmpty ? "Untitled" : model.title)) {
                Label("Share Text", systemImage: "square.and.arrow.up")
            }
            ShareLink(item: MarkdownExport(name: model.title, text: model.markdownForSharing),
                      preview: SharePreview(model.title.isEmpty ? "Untitled" : model.title)) {
                Label("Export Markdown File", systemImage: "doc.text")
            }
            ShareLink(item: PDFExport(title: model.title, goal: model.goal, text: model.text,
                                      root: model.library.workspace?.root, folder: model.draft.folder),
                      preview: SharePreview(model.title.isEmpty ? "Untitled" : model.title)) {
                Label("Export PDF", systemImage: "doc.richtext")
            }
            Divider()
            Button("Delete Note", systemImage: "trash", role: .destructive, action: delete)
        } label: {
            Label("More", systemImage: "ellipsis")
        }
    }
}

/// The title and goal above the text. Lives inside the text view (`NoteUITextView.header`), so
/// it scrolls away with the writing; reports its height and where the title ends.
struct NoteHeader: View {
    @Bindable var model: NoteEditorModel
    let onMeasure: (_ height: CGFloat, _ titleBottom: CGFloat) -> Void
    @State private var titleBottom: CGFloat = 60

    private static let goalFont = MarkdownStyle.bodyFont(17)

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            TextField("Untitled", text: $model.title, axis: .vertical)
                .font(Font(MarkdownStyle.bodyFont(31, bold: true)))
                .foregroundStyle(Paper.ink)
                .submitLabel(.next)
                .onSubmit { model.textView?.becomeFirstResponder() }
                .onGeometryChange(for: CGFloat.self) { $0.frame(in: .named("header")).maxY } action: { bottom in
                    titleBottom = bottom
                }
            // The flag sits centred on the goal's first line; wrapped lines hang under the text.
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "flag")
                    .font(.system(size: 14, weight: .regular))
                    .foregroundStyle(Paper.muted)
                    .frame(width: 16, height: Self.goalFont.lineHeight)
                    .accessibilityHidden(true)
                TextField("What is this writing for?", text: $model.goal, axis: .vertical)
                    .font(Font(Self.goalFont))
                    .foregroundStyle(Paper.muted)
                    .lineLimit(1...5)
            }
        }
        .padding(.horizontal, 22)
        .padding(.top, 8)
        .coordinateSpace(.named("header"))
        .fixedSize(horizontal: false, vertical: true)
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
            onMeasure(height, titleBottom)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .onChange(of: titleBottom) { _, bottom in onMeasure(0, bottom) }
    }
}

/// The small title in the navigation bar: fades and settles in as the big title scrolls away;
/// tap to go back to the top.
private struct CollapsedTitle: View {
    let model: NoteEditorModel

    var body: some View {
        let progress = model.titleProgress
        Button { model.scrollToTop() } label: {
            Text(model.title.isEmpty ? "Untitled" : model.title)
                .font(Font(MarkdownStyle.bodyFont(17, bold: true)))
                .foregroundStyle(Paper.ink)
                .lineLimit(1)
                .frame(maxWidth: 220)
        }
        .buttonStyle(.plain)
        .opacity(progress)
        .scaleEffect(0.9 + 0.1 * progress)
        .offset(y: 6 * (1 - progress))
        .allowsHitTesting(progress > 0.5)
        .accessibilityHidden(progress < 0.5)
        .accessibilityHint("Scrolls to the top of the note")
        .animation(.smooth(duration: 0.18), value: progress)
    }
}

/// The note as a `.md` file for the share sheet, written only when a destination asks for it.
nonisolated struct MarkdownExport: Transferable {
    let name: String
    let text: String

    static let markdown = UTType(importedAs: "net.daringfireball.markdown", conformingTo: .plainText)

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(exportedContentType: markdown) { export in
            SentTransferredFile(try export.write())
        }
    }

    /// `<title>.md` in a fresh temporary folder.
    func write() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("Export-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let file = folder.appendingPathComponent(Self.fileName(for: name))
        try text.write(to: file, atomically: true, encoding: .utf8)
        return file
    }

    static func fileName(for title: String) -> String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let safe = (trimmed.isEmpty ? "Untitled" : trimmed)
            .replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
        return safe + ".md"
    }
}

/// DATA-04: the note as a PDF for the share sheet, set like the Mac's PDF export (the shared
/// `PDFRenderer`) and made only when a destination asks for it.
nonisolated struct PDFExport: Transferable {
    let title: String
    let goal: String
    let text: String
    /// The workspace and the note's folder in it, for the images the note shows.
    let root: URL?
    let folder: String

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(exportedContentType: .pdf) { export in
            SentTransferredFile(try export.write())
        }
    }

    /// `<title>.pdf` in a fresh temporary folder.
    func write() throws -> URL {
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let document = ExportDocument(title: name, goal: goal, markdown: text, options: ExportOptions.stored())
        let fonts = PDFFonts(regular: Bundle.main.url(forResource: "Newsreader", withExtension: "ttf"),
                             italic: Bundle.main.url(forResource: "Newsreader-Italic", withExtension: "ttf"))
        let root = root, folder = folder
        let data = PDFRenderer.data(document, fonts: fonts) { reference in
            root.flatMap { NoteExport.imageData(reference, root: $0, folder: folder) }
        }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("Export-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appendingPathComponent(NoteExport.fileName(name, format: .pdf))
        try data.write(to: file, options: .atomic)
        return file
    }
}
