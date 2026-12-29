import SwiftUI
import AppKit
import MatildeKit

// Margin Links (E2EE human feedback): share the open draft at a public reader link whose
// fragment carries a random 256-bit key. The sync server only stores ciphertext; reader notes
// are decrypted on this Mac with the link's key and added to the draft's right-margin comments.

@MainActor
final class MarginLinkModel: ObservableObject {
    enum Expiry: String, CaseIterable, Identifiable {
        case week, month, never

        var id: String { rawValue }

        var title: String {
            switch self {
            case .week: "7 days"
            case .month: "30 days"
            case .never: "Never"
            }
        }

        var interval: TimeInterval? {
            switch self {
            case .week: 7 * 24 * 3600
            case .month: 30 * 24 * 3600
            case .never: nil
            }
        }
    }

    struct Link: Identifiable, Equatable {
        let id: String
        /// The reader URL, or nil when this Mac doesn't hold the link's key (created on another device).
        let url: String?
        let createdAt: Date
        let expiresAt: Date?
        let expired: Bool
    }

    @Published var expiry: Expiry = .week
    @Published private(set) var links: [Link] = []
    @Published private(set) var loading = false
    @Published private(set) var creating = false
    @Published private(set) var checking = false
    @Published private(set) var revoking: Set<String> = []
    /// The link just created, shown with a Copy button (and already on the clipboard).
    @Published private(set) var createdURL: String?
    /// The link whose Copy button should read "Copied" for a moment ("created" for the new link).
    @Published private(set) var copied: String?
    @Published private(set) var status: String?
    @Published private(set) var error: String?
    @Published private(set) var notSignedIn = false

    private var keys: [String: MarginLinkKey] = [:]
    private var draftID: String?
    private var copyTask: Task<Void, Never>?

    /// Link keys live in the workspace database, one state row per link (never in Markdown, never synced).
    static func keyState(_ id: String) -> String { "marginLink.key.\(id)" }

    func reset() {
        copyTask?.cancel(); copyTask = nil
        keys = [:] ; draftID = nil
        links = []; createdURL = nil; copied = nil; status = nil; error = nil; notSignedIn = false
        loading = false; creating = false; checking = false; revoking = []
    }

    // MARK: Loading

    /// Loads the links of one draft. `client == nil` means Sync is off or signed out.
    func load(client: MarginLinkClient?, draftID: String?, workspace: Workspace?) async {
        guard let draftID else {
            links = []
            return
        }
        if self.draftID != draftID {
            copyTask?.cancel(); copyTask = nil
            self.draftID = draftID
            keys = [:]
            links = []; createdURL = nil; copied = nil; status = nil; error = nil
        }
        guard let client else {
            notSignedIn = true
            links = []
            return
        }
        notSignedIn = false
        loading = true
        defer { loading = false }
        do {
            let shares = try await client.list(draftID: draftID)
            guard self.draftID == draftID else { return }
            links = shares.map { share in
                let url = key(for: share.id, workspace: workspace).map { MarginLinkURL(id: share.id, key: $0).string }
                return Link(id: share.id, url: url, createdAt: share.createdDate, expiresAt: share.expiresDate, expired: share.expired)
            }
        } catch {
            if self.draftID == draftID { self.error = Self.message(for: error) }
        }
    }

    // MARK: Creating, copying, revoking

    /// Encrypts the snapshot with a fresh key, uploads the ciphertext and puts the link on the clipboard.
    func create(client: MarginLinkClient?, draftID: String?, workspace: Workspace?, snapshot: MarginLinkSnapshot) async {
        guard let draftID else { return }
        guard let client else { notSignedIn = true; return }
        guard !creating else { return }
        creating = true
        error = nil; status = nil; createdURL = nil; copied = nil
        defer { creating = false }
        let shareID = MarginLinkID.generate()
        let key = MarginLinkKey.generate()
        let envelope: Data
        do { envelope = try MarginLinkCrypto.sealSnapshot(snapshot, shareID: shareID, key: key) }
        catch {
            self.error = "The note couldn’t be encrypted."
            return
        }
        let expiresAt = expiry.interval.map { Date().addingTimeInterval($0) }
        do {
            _ = try await client.create(id: shareID, draftID: draftID, ciphertext: envelope, expiresAt: expiresAt)
            keys[shareID] = key
            try? workspace?.setState(Self.keyState(shareID), key.base64url)
            let url = MarginLinkURL(id: shareID, key: key).string
            createdURL = url
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(url, forType: .string)
            markCopied("created")
            status = "Link copied to the clipboard"
            await load(client: client, draftID: draftID, workspace: workspace)
        } catch {
            self.error = Self.message(for: error)
        }
    }

    func markCopied(_ id: String) {
        copied = id
        copyTask?.cancel()
        copyTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(1.8))
            guard !Task.isCancelled else { return }
            if self?.copied == id { self?.copied = nil }
        }
    }

    /// Revokes a link: its public URL stops opening at once. The link's key stays on this Mac so
    /// notes already left on it can still be read.
    func revoke(_ link: Link, client: MarginLinkClient?, draftID: String?, workspace: Workspace?) async {
        guard let client else { notSignedIn = true; return }
        guard !revoking.contains(link.id) else { return }
        revoking.insert(link.id)
        error = nil; status = nil
        defer { revoking.remove(link.id) }
        do {
            try await client.revoke(id: link.id)
            links.removeAll { $0.id == link.id }
            if copied == link.id { copied = nil }
            if createdURL == link.url { createdURL = nil }
            status = "Link revoked"
        } catch {
            self.error = Self.message(for: error)
        }
    }

    // MARK: Reader notes

    /// Fetches and decrypts reader notes on this draft's links and adds the new ones to the
    /// draft's margin comments (matched by note id, so checking again adds nothing twice).
    @discardableResult
    func checkForNotes(client: MarginLinkClient?, draftID: String?, workspace: Workspace?, body: String,
                       comments: UserCommentStore) async -> Int? {
        guard let draftID else { return nil }
        guard let client else { notSignedIn = true; return nil }
        guard !checking else { return nil }
        checking = true
        error = nil; status = nil
        defer { checking = false }
        var incoming: [UserComment] = []
        var failed = false
        for link in links {
            // A link created on another device has no key here; its notes can't be read here.
            guard let key = key(for: link.id, workspace: workspace) else { continue }
            do {
                let rows = try await client.comments(shareID: link.id)
                for row in rows {
                    guard let comment = try? MarginLinkCrypto.openComment(row.ciphertext, shareID: link.id, commentID: row.id, key: key),
                          let mapped = comment.userComment(draftID: draftID, inDraft: body) else { continue }
                    incoming.append(mapped)
                }
            } catch {
                failed = true
            }
        }
        let added = comments.importComments(incoming)
        if added > 0 {
            status = added == 1 ? "1 new note in the margin" : "\(added) new notes in the margin"
        } else if failed {
            self.error = "Couldn’t check for notes. Check your connection and try again."
        } else {
            status = "No new notes yet"
        }
        return added
    }

    // MARK: Helpers

    private func key(for shareID: String, workspace: Workspace?) -> MarginLinkKey? {
        if let cached = keys[shareID] { return cached }
        guard let workspace, let stored = (try? workspace.state(Self.keyState(shareID))) ?? nil,
              let key = MarginLinkKey(base64url: stored) else { return nil }
        keys[shareID] = key
        return key
    }

    static func expiryText(_ link: Link, now: Date = Date()) -> String {
        if link.expired { return "Expired" }
        guard let expiresAt = link.expiresAt else { return "Never expires" }
        guard expiresAt > now else { return "Expired" }
        return "Expires " + expiresAt.formatted(.relative(presentation: .named))
    }

    static func message(for error: Error) -> String {
        if let server = error as? SyncServerError {
            switch server.code {
            case "rate_limited", "too_many_shares":
                return "You’ve made a lot of links in a short while. Revoke an old one or try again later."
            case "upgrade_required":
                return "Update Matilde to share links."
            case "not_found":
                return "That link no longer exists."
            default:
                return server.isTransient ? "The server is busy right now. Try again in a moment." : "Something went wrong. Try again."
            }
        }
        if error is SyncSessionError { return "Sign in on this Mac to share links." }
        if error is URLError { return "You’re offline. Check your connection and try again." }
        return "Something went wrong. Try again."
    }
}

/// The Share for Feedback sheet: create a link, see this draft's links, copy or revoke them, and
/// bring reader notes into the margin.
struct MarginLinkSheet: View {
    @ObservedObject var model: AppModel
    @ObservedObject var links: MarginLinkModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openSettings) private var openSettings
    @State private var confirmRevoke: MarginLinkModel.Link?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                Text("Share for Feedback")
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(Color(Paper.ink))
                    .accessibilityAddTraits(.isHeader)
                Text("Anyone with the link can read this note and leave a note in the margin. The key is in the link itself, after the #, and never reaches the server.")
                    .font(.system(size: 13))
                    .foregroundStyle(Color(Paper.muted))
                    .fixedSize(horizontal: false, vertical: true)
            }

            if links.notSignedIn {
                signedOut
            } else {
                form
            }

            Divider().overlay(Color(Paper.muted).opacity(0.18)).padding(.top, 20)

            HStack(spacing: 12) {
                Spacer()
                Button("Done") { dismiss() }
                    .buttonStyle(MacPrimaryButtonStyle())
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.top, 16)
        }
        .padding(.horizontal, 26)
        .padding(.top, 28)
        .padding(.bottom, 20)
        .frame(width: 500)
        .fixedSize(horizontal: false, vertical: true)
        .background(Color(Paper.background))
        .task(id: model.active?.id) { await reload() }
        .confirmationDialog("Revoke this link?", isPresented: Binding(get: { confirmRevoke != nil }, set: { if !$0 { confirmRevoke = nil } }),
                            presenting: confirmRevoke) { link in
            Button("Revoke Link", role: .destructive) { Task { await revoke(link) } }
            Button("Cancel", role: .cancel) { confirmRevoke = nil }
        } message: { _ in
            Text("Anyone with the link won’t be able to read this note anymore. Notes already left on it stay with you.")
        }
    }

    // MARK: Signed out

    private var signedOut: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Sharing uses Sync")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(Color(Paper.ink))
            Text("Turn on Sync and sign in on this Mac, then create a link for this note.")
                .font(.system(size: 13))
                .foregroundStyle(Color(Paper.muted))
                .fixedSize(horizontal: false, vertical: true)
            Button("Open Sync Settings…") {
                dismiss()
                UserDefaults.standard.set(SettingsTab.sync.rawValue, forKey: SettingsTab.storageKey)
                DispatchQueue.main.async { openSettings() }
            }
            .buttonStyle(MacOutlineButtonStyle())
        }
        .padding(.top, 18)
    }

    // MARK: Form

    private var form: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .center, spacing: 10) {
                Picker("Link expires", selection: $links.expiry) {
                    ForEach(MarginLinkModel.Expiry.allCases) { option in Text(option.title).tag(option) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 230)
                .accessibilityLabel("Link expires")
                Spacer()
                Button(action: create) {
                    HStack(spacing: 6) {
                        if links.creating { ProgressView().controlSize(.mini).tint(Color(MacBrand.buttonInk)) }
                        Text(links.creating ? "Creating…" : "Create Link")
                    }
                }
                .buttonStyle(MacPrimaryButtonStyle())
                .disabled(links.creating || model.active == nil)
            }

            if let url = links.createdURL {
                createdCard(url)
            }

            if let error = links.error {
                Label { Text(error) } icon: { MatildeIcon.alert.image(size: 15).iconBaseline() }
                    .font(.callout)
                    .foregroundStyle(Color(nsColor: .systemRed))
                    .fixedSize(horizontal: false, vertical: true)
            }

            Divider().overlay(Color(Paper.muted).opacity(0.18))

            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Links for this note")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Color(Paper.muted))
                    Spacer()
                    if links.loading { ProgressView().controlSize(.mini) }
                }
                if links.links.isEmpty && !links.loading {
                    Text("No links yet.")
                        .font(.system(size: 13))
                        .foregroundStyle(Color(Paper.muted))
                } else {
                    ForEach(links.links) { link in linkRow(link) }
                }
            }

            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Button(action: { Task { await checkForNotes() } }) {
                    HStack(spacing: 6) {
                        if links.checking { ProgressView().controlSize(.mini) }
                        Text(links.checking ? "Checking…" : "Check for Notes")
                    }
                }
                .buttonStyle(MacOutlineButtonStyle())
                .disabled(links.checking || links.links.isEmpty || links.creating)
                if let status = links.status {
                    Text(status)
                        .font(.system(size: 12.5))
                        .foregroundStyle(Color(Paper.muted))
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(.top, 18)
    }

    private func createdCard(_ url: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Link ready")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Color(Paper.muted))
            HStack(spacing: 8) {
                Text(url)
                    .font(.system(size: 12.5, design: .monospaced))
                    .foregroundStyle(Color(Paper.ink))
                    .textSelection(.enabled)
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button {
                    copy(url, id: "created")
                } label: {
                    Label { Text(links.copied == "created" ? "Copied" : "Copy") } icon: { (links.copied == "created" ? MatildeIcon.check : .copy).image(size: 13) }
                }
                .buttonStyle(MacOutlineButtonStyle())
            }
            .padding(10)
            .background(Color(Paper.sidebar), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color(Paper.muted).opacity(0.22)))
            if let link = links.links.first(where: { $0.url == url }) {
                Text(MarginLinkModel.expiryText(link))
                    .font(.system(size: 12))
                    .foregroundStyle(Color(Paper.muted))
            }
        }
    }

    private func linkRow(_ link: MarginLinkModel.Link) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(MarginLinkModel.expiryText(link))
                    .font(.system(size: 13))
                    .foregroundStyle(Color(link.expired ? Paper.muted : Paper.ink))
                Text("Created " + link.createdAt.formatted(date: .abbreviated, time: .omitted))
                    .font(.system(size: 11.5))
                    .foregroundStyle(Color(Paper.muted))
            }
            Spacer(minLength: 8)
            Button {
                if let url = link.url { copy(url, id: link.id) }
            } label: {
                Text(links.copied == link.id ? "Copied" : "Copy Link")
                    .font(.system(size: 12, weight: .medium))
            }
            .buttonStyle(MacOutlineButtonStyle())
            .disabled(link.url == nil || link.expired)
            .help(link.url == nil ? "This link was created on another device; its key is not on this Mac."
                  : link.expired ? "This link has expired." : "Copy link")
            Button {
                confirmRevoke = link
            } label: {
                Text(links.revoking.contains(link.id) ? "Revoking…" : "Revoke")
                    .font(.system(size: 12, weight: .medium))
            }
            .buttonStyle(MacQuietButtonStyle())
            .disabled(links.revoking.contains(link.id))
        }
        .padding(.vertical, 2)
    }

    // MARK: Actions

    private func client() async -> MarginLinkClient? { await SyncCenter.shared.shareClient() }

    private func reload() async {
        guard let active = model.active else { return }
        let client = await client()
        await links.load(client: client, draftID: active.id, workspace: model.workspace)
    }

    private func create() {
        guard let active = model.active, !links.creating else { return }
        do { try model.flush() } catch { model.error = error.localizedDescription; return }
        let title = model.headerTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        let goal = model.headerGoal.trimmingCharacters(in: .whitespacesAndNewlines)
        let snapshot = MarginLinkSnapshot(title: title.isEmpty ? active.title : title,
                                          goal: goal.isEmpty ? nil : goal,
                                          body: model.text, createdAt: Date())
        Task { @MainActor in
            let client = await client()
            await links.create(client: client, draftID: active.id, workspace: model.workspace, snapshot: snapshot)
        }
    }

    private func revoke(_ link: MarginLinkModel.Link) async {
        confirmRevoke = nil
        let client = await client()
        await links.revoke(link, client: client, draftID: model.active?.id, workspace: model.workspace)
    }

    private func checkForNotes() async {
        guard let active = model.active else { return }
        let client = await client()
        await links.checkForNotes(client: client, draftID: active.id, workspace: model.workspace, body: model.text, comments: model.comments)
    }

    private func copy(_ url: String, id: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(url, forType: .string)
        links.markCopied(id)
    }
}

