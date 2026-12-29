import XCTest
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import Matilde
import MatildeKit

/// Answers the margin-link client's requests from a handler instead of the network.
final class MarginLinkStubProtocol: URLProtocol, @unchecked Sendable {
    struct Reply { var status: Int; var body: Data }
    private static let lock = NSLock()
    nonisolated(unsafe) private static var handler: ((URLRequest) -> Reply)?
    nonisolated(unsafe) private(set) static var requests: [URLRequest] = []

    static func install(_ handler: @escaping (URLRequest) -> Reply) {
        lock.lock(); defer { lock.unlock() }
        self.handler = handler
        requests = []
    }

    static var seen: [URLRequest] { lock.lock(); defer { lock.unlock() }; return requests }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        Self.lock.lock()
        var stored = request
        if stored.httpBody == nil, let stream = request.httpBodyStream {
            stream.open()
            var data = Data()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while stream.hasBytesAvailable { let read = stream.read(&buffer, maxLength: buffer.count); if read <= 0 { break }; data.append(buffer, count: read) }
            stream.close()
            stored.httpBody = data
        }
        Self.requests.append(stored)
        let handler = Self.handler
        Self.lock.unlock()
        let reply = handler?(stored) ?? Reply(status: 500, body: Data())
        let response = HTTPURLResponse(url: request.url!, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: reply.body)
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}
}

/// Margin Links on the Mac side: creating a link keeps its key in the workspace database, the
/// link reloads with its URL, reader notes come back into the margin exactly once, and revoke
/// removes the link.
@MainActor
final class MarginLinkModelTests: XCTestCase {
    private var root: URL!

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("matilde-margin-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        if let root { try? FileManager.default.removeItem(at: root) }
    }

    private func session() -> SyncSession {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [MarginLinkStubProtocol.self]
        let http = SyncHTTP(server: .staging, session: URLSession(configuration: configuration), build: 119)
        let tokens = SyncTokens(accessToken: "access-1", accessExpiry: Date().addingTimeInterval(600),
                                refreshToken: "mrt1.a.b", sessionId: "1c2d3e4f-5a6b-4c7d-8e9f-a0b1c2d3e4f5",
                                userId: "0b6f1c2d-3e4a-4b5c-8d6e-7f8091a2b3c4")
        return SyncSession(http: http, store: MemorySyncTokenStore(tokens))
    }

    private func json(_ value: Any) -> Data { try! JSONSerialization.data(withJSONObject: value) }

    func testCreateKeepsTheKeyAndReloadsTheLinkWithItsURL() async throws {
        let workspace = try Workspace(root: root)
        let draft = try workspace.create(name: "Note", folder: "", goal: "Say it", text: "")
        let client = MarginLinkClient(session: session())
        var uploaded: [String: Any] = [:]
        MarginLinkStubProtocol.install { request in
            if request.httpMethod == "POST" {
                let body = try! JSONSerialization.jsonObject(with: request.httpBody ?? Data()) as! [String: Any]
                uploaded = body
                return .init(status: 201, body: self.json([
                    "id": body["id"]!, "draftId": body["draftId"]!, "expiresAt": body["expiresAt"] ?? NSNull(),
                    "createdAt": 1_766_966_400_000 as Double, "revokedAt": NSNull(), "expired": false,
                ]))
            }
            guard let id = uploaded["id"] as? String else {
                return .init(status: 200, body: self.json(["shares": []]))
            }
            return .init(status: 200, body: self.json(["shares": [[
                "id": id, "draftId": draft.id, "expiresAt": NSNull(),
                "createdAt": 1_766_966_400_000 as Double, "revokedAt": NSNull(), "expired": false,
            ]]]))
        }
        let model = MarginLinkModel()
        model.expiry = .month
        await model.load(client: client, draftID: draft.id, workspace: workspace)
        XCTAssertFalse(model.notSignedIn)
        XCTAssertTrue(model.links.isEmpty)

        let snapshot = MarginLinkSnapshot(title: "Note", goal: "Say it", body: "Some body text", createdAt: Date())
        await model.create(client: client, draftID: draft.id, workspace: workspace, snapshot: snapshot)
        XCTAssertNil(model.error)
        let url = try XCTUnwrap(model.createdURL)
        let parsed = try XCTUnwrap(MarginLinkURL.parse(url))
        XCTAssertEqual(uploaded["id"] as? String, parsed.id)
        XCTAssertEqual(uploaded["draftId"] as? String, draft.id)
        XCTAssertNotNil(uploaded["expiresAt"] as? Double)
        XCTAssertEqual(MarginLinkModel.expiryText(MarginLinkModel.Link(id: parsed.id, url: url, createdAt: Date(),
                                                                        expiresAt: Date().addingTimeInterval(30 * 24 * 3600), expired: false)),
                       "Expires " + Date().addingTimeInterval(30 * 24 * 3600).formatted(.relative(presentation: .named)))
        XCTAssertEqual(MarginLinkModel.expiryText(MarginLinkModel.Link(id: "x", url: nil, createdAt: Date(), expiresAt: nil, expired: false)), "Never expires")
        XCTAssertEqual(MarginLinkModel.expiryText(MarginLinkModel.Link(id: "x", url: nil, createdAt: Date(), expiresAt: Date().addingTimeInterval(-60), expired: true)), "Expired")

        // The link key lives in the workspace database (device-local), never in the Markdown.
        XCTAssertEqual(try workspace.state(MarginLinkModel.keyState(parsed.id)), parsed.key.base64url)
        XCTAssertEqual(model.links.map(\.url), [url])
        XCTAssertEqual(model.copied, "created")

        // The uploaded ciphertext decrypts to the snapshot with the link's key.
        let ciphertext = try XCTUnwrap(Data(base64URLEncoded: try XCTUnwrap(uploaded["ciphertext"] as? String)))
        let opened = try MarginLinkCrypto.openSnapshot(ciphertext, shareID: parsed.id, key: parsed.key)
        XCTAssertEqual(opened.title, "Note")
        XCTAssertEqual(opened.goal, "Say it")
        XCTAssertEqual(opened.body, "Some body text")

        // A fresh model finds the link and its key from the workspace again.
        let again = MarginLinkModel()
        await again.load(client: client, draftID: draft.id, workspace: workspace)
        XCTAssertEqual(again.links.map(\.url), [url])

        // Without a client (Sync off or signed out) the sheet says so and lists nothing.
        let signedOut = MarginLinkModel()
        await signedOut.load(client: nil, draftID: draft.id, workspace: workspace)
        XCTAssertTrue(signedOut.notSignedIn)
        XCTAssertTrue(signedOut.links.isEmpty)
    }

    func testCheckForNotesBringsReaderNotesIntoTheMarginOnce() async throws {
        let workspace = try Workspace(root: root)
        let draft = try workspace.create(name: "Note", folder: "", goal: "", text: "")
        let text = "Before this sentence there is some text. A long sentence follows it here. After words continue."
        try workspace.save(draft, text: text)
        let key = MarginLinkKey.generate()
        let shareID = MarginLinkID.generate()
        let commentID = UUID().uuidString.lowercased()
        let at = (text as NSString).range(of: "A long sentence")
        let context = CommentAnchor.context(of: at, in: text)
        let note = MarginLinkComment(id: commentID, author: "Anna", body: "Maybe cut this.", quote: context.quote,
                                     prefix: context.prefix, suffix: context.suffix, createdAt: 1_766_966_500_000)
        let ciphertext = try MarginLinkCrypto.sealComment(note, shareID: shareID, key: key)
        let shareRow: [String: Any] = ["id": shareID, "draftId": draft.id, "expiresAt": NSNull(),
                                       "createdAt": 1_766_966_400_000 as Double, "revokedAt": NSNull(), "expired": false]
        MarginLinkStubProtocol.install { request in
            if (request.url?.path ?? "").hasSuffix("/comments") {
                return .init(status: 200, body: self.json(["comments": [[
                    "id": commentID, "ciphertext": ciphertext.base64URLEncodedString, "createdAt": 1_766_966_500_000 as Double,
                ]]]))
            }
            return .init(status: 200, body: self.json(["shares": [shareRow]]))
        }
        try workspace.setState(MarginLinkModel.keyState(shareID), key.base64url)
        let store = UserCommentStore()
        store.bind(workspace: workspace, draftID: draft.id, body: text)
        let model = MarginLinkModel()
        let client = MarginLinkClient(session: session())
        await model.load(client: client, draftID: draft.id, workspace: workspace)
        XCTAssertEqual(model.links.count, 1)

        let added = await model.checkForNotes(client: client, draftID: draft.id, workspace: workspace, body: text, comments: store)
        XCTAssertEqual(added, 1)
        XCTAssertEqual(store.comments.count, 1)
        let comment = try XCTUnwrap(store.comments.first)
        XCTAssertEqual(comment.id, UUID(uuidString: commentID))
        XCTAssertEqual(comment.author, "Anna")
        XCTAssertEqual(comment.text, "Maybe cut this.")
        XCTAssertEqual(comment.range, at)
        XCTAssertEqual(model.status, "1 new note in the margin")

        // Checking again adds nothing: notes are matched by id.
        let again = await model.checkForNotes(client: client, draftID: draft.id, workspace: workspace, body: text, comments: store)
        XCTAssertEqual(again, 0)
        XCTAssertEqual(store.comments.count, 1)
        XCTAssertEqual(model.status, "No new notes yet")

        // The note is kept in the workspace database for the draft.
        XCTAssertEqual(try workspace.userComments(draftID: draft.id).map(\.id), [UUID(uuidString: commentID)])
    }

    func testRevokeRemovesTheLink() async throws {
        let workspace = try Workspace(root: root)
        let draft = try workspace.create(name: "Note", folder: "", goal: "", text: "Body")
        let shareID = MarginLinkID.generate()
        MarginLinkStubProtocol.install { request in
            if request.httpMethod == "DELETE" {
                return .init(status: 200, body: self.json(["ok": true, "id": shareID, "revokedAt": 1_766_966_500_000 as Double]))
            }
            return .init(status: 200, body: self.json(["shares": [[
                "id": shareID, "draftId": draft.id, "expiresAt": NSNull(),
                "createdAt": 1_766_966_400_000 as Double, "revokedAt": NSNull(), "expired": false,
            ]]]))
        }
        let model = MarginLinkModel()
        let client = MarginLinkClient(session: session())
        await model.load(client: client, draftID: draft.id, workspace: workspace)
        let link = try XCTUnwrap(model.links.first)
        // Created on another device: this Mac has no key for it, so there is no URL to copy.
        XCTAssertNil(link.url)
        await model.revoke(link, client: client, draftID: draft.id, workspace: workspace)
        XCTAssertTrue(model.links.isEmpty)
        XCTAssertEqual(model.status, "Link revoked")
        XCTAssertEqual(MarginLinkStubProtocol.seen.last?.httpMethod, "DELETE")
    }
}

