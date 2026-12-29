import XCTest
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import MatildeKit

/// Margin links: link keys, snapshot and comment encryption, and the /v1/shares client.
/// The fixed vectors are shared with the web reader's tests (apps/web/test/reader.test.ts).
final class MarginLinkTests: XCTestCase {
    // Shared cross-implementation vector: key = bytes 1...32, nonce = 0xa0...0xab,
    // share id = bytes 0x10...0x1f. Computed with WebCrypto (see apps/web/test/reader.test.ts).
    private let vectorKey = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA"
    private let vectorShareID = "EBESExQVFhcYGRobHB0eHw"
    private let vectorNonce = Data((0..<12).map { UInt8(0xa0 + $0) })
    private let vectorCommentKeyHex = "5af2f801cf14c6819c5a414ca5ebb9ce36153978c917c8f7369cf56b0ce3216a"
    private let vectorSnapshotJSON = #"{"body":"A line — with ünicode / and **bold**.","createdAt":1766966400000,"goal":"A quiet test","title":"Test Note","version":1}"#
    private let vectorSnapshotEnvelope = "AaChoqOkpaanqKmqq8LzXwmZzHg-XU-CB5jrRaS1VyQ5LwEU7AeYaZM7LbdRVPG26I681BQHXKL2ylJkDTeUXOav6Zu0PIHnsbYUPVmbdJXdmB14weqgdsQu-JywrPM0cVq3cge8m6NOx7Mw0nD8Ln81iCzFwat0VCcDj7LBnDYDtPLw87KEOsWDKFz3wLw7Wkr-ollvW4TNRahE-yCs3w"
    private let vectorCommentID = "3f1d2c4a-5b6e-4a7c-8d9e-0f1a2b3c4d5e"
    private let vectorCommentJSON = #"{"author":"Anna","body":"Lovely.","createdAt":1766966500000,"id":"3f1d2c4a-5b6e-4a7c-8d9e-0f1a2b3c4d5e","prefix":"Start. ","quote":"bold","suffix":" End."}"#
    private let vectorCommentEnvelope = "AaChoqOkpaanqKmqqxNMnKJxE0D07ZTmnHGf8IavWfcqMy4_zjOZuQj9rHfurjjk8-JCnmeK5Vh8_CSLOthE_dfQhjvBYNw1LQQtm4qnntoikghst-blv9i-sZdQJ_s6GdkY3NA8HEuu4cmGTP698NEo45qrfJVZkNqfVbvtopaVKki_En1dtqt99Q-_q8Y_rLqaFbQQXUKMGLj7HMeD4tGdh3QIwG1DT4DyCV8BFp6HFhqKuZ6_kw"

    private func vectorKeyValue() throws -> MarginLinkKey { try XCTUnwrap(MarginLinkKey(base64url: vectorKey)) }

    // MARK: Keys, ids and URLs

    func testLinkKeyRoundTrip() throws {
        let key = MarginLinkKey.generate()
        XCTAssertEqual(key.bytes.count, 32)
        XCTAssertEqual(key.base64url.count, 43)
        XCTAssertFalse(key.base64url.contains("="))
        XCTAssertEqual(MarginLinkKey(base64url: key.base64url), key)
        XCTAssertNil(MarginLinkKey(base64url: "short"))
        XCTAssertNil(MarginLinkKey(base64url: String(repeating: "!", count: 43)))
        XCTAssertThrowsError(try MarginLinkKey(bytes: Data([1, 2, 3]))) { error in
            XCTAssertEqual(error as? SyncCryptoError, .malformed)
        }
        // The key never prints its bytes.
        XCTAssertFalse(String(describing: key).contains(key.base64url))
    }

    func testShareIDFormat() {
        let id = MarginLinkID.generate()
        XCTAssertEqual(id.count, 22)
        XCTAssertTrue(MarginLinkID.isValid(id))
        XCTAssertFalse(MarginLinkID.isValid(id + "A"))
        XCTAssertFalse(MarginLinkID.isValid("short"))
        XCTAssertTrue(MarginLinkID.isValid(String(repeating: "A", count: 22))) // 16 zero bytes
        XCTAssertFalse(MarginLinkID.isValid(String(repeating: "A", count: 21) + "B")) // non-zero trailing bits
        XCTAssertFalse(MarginLinkID.isValid("EBESExQVFhcYGRobHB0eH!"))
        XCTAssertTrue(MarginLinkID.isValid(vectorShareID))
    }

    func testURLFormattingAndParsing() throws {
        let key = try vectorKeyValue()
        let link = MarginLinkURL(id: vectorShareID, key: key)
        XCTAssertEqual(link.string, "https://matilde.page/r/\(vectorShareID)#k=\(vectorKey)")
        XCTAssertEqual(link.url.absoluteString, link.string)
        XCTAssertEqual(MarginLinkURL.parse(link.string), link)
        XCTAssertEqual(MarginLinkURL.parse(link.url), link)

        // Wrong host, scheme, path or missing key are not reader links.
        XCTAssertNil(MarginLinkURL.parse("http://matilde.page/r/\(vectorShareID)#k=\(vectorKey)"))
        XCTAssertNil(MarginLinkURL.parse("https://example.com/r/\(vectorShareID)#k=\(vectorKey)"))
        XCTAssertNil(MarginLinkURL.parse("https://matilde.page/r/\(vectorShareID)"))
        XCTAssertNil(MarginLinkURL.parse("https://matilde.page/r/\(vectorShareID)#k=notakey"))
        XCTAssertNil(MarginLinkURL.parse("https://matilde.page/p/\(vectorShareID)#k=\(vectorKey)"))
    }

    // MARK: Snapshot

    func testSnapshotRoundTrip() throws {
        let key = MarginLinkKey.generate()
        let shareID = MarginLinkID.generate()
        let snapshot = MarginLinkSnapshot(title: "A note — with ünicode", goal: "Say the true thing",
                                          body: "# Heading\n\nSome / text with **bold** and a [link](https://example.com).\n\n- one\n- two",
                                          createdAt: Date(timeIntervalSince1970: 1_766_966_400))
        let envelope = try MarginLinkCrypto.sealSnapshot(snapshot, shareID: shareID, key: key)
        let jsonSize = try snapshot.canonicalJSON().count
        XCTAssertEqual(envelope.count, 1 + 12 + jsonSize + 16)
        XCTAssertEqual(envelope.first, MarginLinkCrypto.version)
        XCTAssertEqual(try MarginLinkCrypto.openSnapshot(envelope, shareID: shareID, key: key), snapshot)
    }

    func testSnapshotCanonicalJSONMatchesWebReader() throws {
        let snapshot = MarginLinkSnapshot(version: 1, title: "Test Note", goal: "A quiet test",
                                          body: "A line — with ünicode / and **bold**.", createdAt: 1_766_966_400_000)
        XCTAssertEqual(try String(data: snapshot.canonicalJSON(), encoding: .utf8), vectorSnapshotJSON)
        // Optional goal is omitted, not null.
        let bare = MarginLinkSnapshot(title: "T", goal: nil, body: "", createdAt: 1)
        XCTAssertEqual(try String(data: bare.canonicalJSON(), encoding: .utf8), #"{"body":"","createdAt":1,"title":"T","version":1}"#)
    }

    func testSnapshotMatchesSharedVector() throws {
        let key = try vectorKeyValue()
        let json = Data(vectorSnapshotJSON.utf8)
        let envelope = try MarginLinkCrypto.sealSnapshot(json: json, shareID: vectorShareID, key: key, nonce: vectorNonce)
        XCTAssertEqual(envelope.base64URLEncodedString, vectorSnapshotEnvelope)
        let opened = try MarginLinkCrypto.openSnapshot(envelope, shareID: vectorShareID, key: key)
        XCTAssertEqual(opened.title, "Test Note")
        XCTAssertEqual(opened.goal, "A quiet test")
        XCTAssertEqual(opened.body, snapshotBody)
        XCTAssertEqual(opened.createdAt, 1_766_966_400_000)
    }

    private let snapshotBody = "A line — with ünicode / and **bold**."

    // MARK: Comments

    func testCommentKeyDerivationMatchesSharedVector() throws {
        let key = try vectorKeyValue()
        let commentKey = MarginLinkCrypto.commentKey(from: key)
        XCTAssertEqual(commentKey.syncBytes.map { String(format: "%02x", $0) }.joined(), vectorCommentKeyHex)
        // The comment key is derived, never the snapshot's own key.
        XCTAssertNotEqual(commentKey.syncBytes, key.bytes)
        XCTAssertEqual(MarginLinkCrypto.commentKey(from: key).syncBytes, commentKey.syncBytes)
    }

    func testCommentRoundTrip() throws {
        let key = MarginLinkKey.generate()
        let shareID = MarginLinkID.generate()
        let comment = MarginLinkComment(id: UUID().uuidString.lowercased(), author: "Anna",
                                       body: "This sentence could be shorter.", quote: "a long sentence",
                                       prefix: "Before. ", suffix: " After.", createdAt: 1_766_966_500_000)
        let envelope = try MarginLinkCrypto.sealComment(comment, shareID: shareID, key: key)
        XCTAssertEqual(envelope.first, MarginLinkCrypto.version)
        XCTAssertEqual(try MarginLinkCrypto.openComment(envelope, shareID: shareID, commentID: comment.id, key: key), comment)
    }

    func testCommentMatchesSharedVector() throws {
        let key = try vectorKeyValue()
        let json = Data(vectorCommentJSON.utf8)
        let envelope = try MarginLinkCrypto.sealComment(json: json, shareID: vectorShareID, commentID: vectorCommentID,
                                                        key: key, nonce: vectorNonce)
        XCTAssertEqual(envelope.base64URLEncodedString, vectorCommentEnvelope)
        let opened = try MarginLinkCrypto.openComment(envelope, shareID: vectorShareID, commentID: vectorCommentID, key: key)
        XCTAssertEqual(opened.author, "Anna")
        XCTAssertEqual(opened.body, "Lovely.")
        XCTAssertEqual(opened.quote, "bold")
    }

    // MARK: Reader notes as margin comments

    func testReaderNoteBecomesAnAnchoredMarginComment() throws {
        let body = "Before this sentence there is some text. A long sentence follows it here. After words continue."
        let at = (body as NSString).range(of: "A long sentence")
        let context = CommentAnchor.context(of: at, in: body)
        let id = UUID().uuidString.lowercased()
        let comment = MarginLinkComment(id: id, author: "  Anna  ", body: "Maybe shorten this.",
                                       quote: context.quote, prefix: context.prefix, suffix: context.suffix,
                                       createdAt: 1_766_966_500_000)
        let user = try XCTUnwrap(comment.userComment(draftID: "draft-1", inDraft: body))
        XCTAssertEqual(user.id, UUID(uuidString: id))
        XCTAssertEqual(user.draftID, "draft-1")
        XCTAssertEqual(user.text, "Maybe shorten this.")
        XCTAssertEqual(user.author, "Anna")
        XCTAssertEqual(user.range, at)
        XCTAssertEqual(user.quote, "A long sentence")
        XCTAssertEqual(user.created, Date(timeIntervalSince1970: 1_766_966_500))
        XCTAssertTrue(user.attached)

        // Edited before the passage: the anchor follows it by quote and context.
        let edited = "A new opening line. " + body
        let moved = try XCTUnwrap(comment.userComment(draftID: "draft-1", inDraft: edited))
        XCTAssertEqual(moved.range, (edited as NSString).range(of: "A long sentence"))

        // The passage is gone: the note stays detached (hidden) rather than landing elsewhere.
        let gone = try XCTUnwrap(comment.userComment(draftID: "draft-1", inDraft: "Something else entirely."))
        XCTAssertEqual(gone.length, 0)
        XCTAssertFalse(gone.attached)

        // A blank name falls back to "A reader"; an id that is not a UUID is refused.
        let anonymous = MarginLinkComment(id: UUID().uuidString.lowercased(), author: "  ", body: "Hi", quote: "",
                                          prefix: "", suffix: "", createdAt: 0)
        XCTAssertEqual(anonymous.userComment(draftID: "d", inDraft: "text")?.author, "A reader")
        XCTAssertNil(MarginLinkComment(id: "not-a-uuid", author: "A", body: "b", quote: "x", prefix: "", suffix: "", createdAt: 0)
            .userComment(draftID: "d", inDraft: "x"))
    }

    // MARK: Tamper detection

    func testTamperedSnapshotFails() throws {
        let key = MarginLinkKey.generate()
        let shareID = MarginLinkID.generate()
        let snapshot = MarginLinkSnapshot(title: "T", goal: nil, body: "body", createdAt: 1)
        let envelope = try MarginLinkCrypto.sealSnapshot(snapshot, shareID: shareID, key: key)

        for index in [1, 5, 20, envelope.count - 1] {
            var tampered = envelope
            tampered[index] ^= 0x01
            XCTAssertThrowsError(try MarginLinkCrypto.openSnapshot(tampered, shareID: shareID, key: key), "byte \(index)")
            { error in XCTAssertEqual(error as? SyncCryptoError, .authenticationFailed) }
        }
        // Truncated or empty is malformed; a wrong version is rejected before decryption.
        XCTAssertThrowsError(try MarginLinkCrypto.openSnapshot(envelope.prefix(12), shareID: shareID, key: key)) { error in
            XCTAssertEqual(error as? SyncCryptoError, .malformed)
        }
        var wrongVersion = envelope
        wrongVersion[0] = 2
        XCTAssertThrowsError(try MarginLinkCrypto.openSnapshot(wrongVersion, shareID: shareID, key: key)) { error in
            XCTAssertEqual(error as? SyncCryptoError, .unsupportedVersion(2))
        }
    }

    func testWrongKeyOrContextFails() throws {
        let key = MarginLinkKey.generate()
        let otherKey = MarginLinkKey.generate()
        let shareID = MarginLinkID.generate()
        let otherShare = MarginLinkID.generate()
        let snapshot = MarginLinkSnapshot(title: "T", goal: nil, body: "body", createdAt: 1)
        let envelope = try MarginLinkCrypto.sealSnapshot(snapshot, shareID: shareID, key: key)
        XCTAssertThrowsError(try MarginLinkCrypto.openSnapshot(envelope, shareID: shareID, key: otherKey)) { error in
            XCTAssertEqual(error as? SyncCryptoError, .authenticationFailed)
        }
        // Ciphertext moved to another share id fails: the id is bound into the associated data.
        XCTAssertThrowsError(try MarginLinkCrypto.openSnapshot(envelope, shareID: otherShare, key: key)) { error in
            XCTAssertEqual(error as? SyncCryptoError, .authenticationFailed)
        }

        let comment = MarginLinkComment(id: UUID().uuidString.lowercased(), author: "A", body: "b", quote: "q",
                                       prefix: "", suffix: "", createdAt: 2)
        let otherComment = UUID().uuidString.lowercased()
        let sealed = try MarginLinkCrypto.sealComment(comment, shareID: shareID, key: key)
        XCTAssertThrowsError(try MarginLinkCrypto.openComment(sealed, shareID: shareID, commentID: otherComment, key: key)) { error in
            XCTAssertEqual(error as? SyncCryptoError, .authenticationFailed)
        }
        XCTAssertThrowsError(try MarginLinkCrypto.openComment(sealed, shareID: shareID, commentID: comment.id, key: otherKey)) { error in
            XCTAssertEqual(error as? SyncCryptoError, .authenticationFailed)
        }
        // A comment moved to another share fails too: the share id is in its associated data.
        XCTAssertThrowsError(try MarginLinkCrypto.openComment(sealed, shareID: otherShare, commentID: comment.id, key: key)) { error in
            XCTAssertEqual(error as? SyncCryptoError, .authenticationFailed)
        }
    }

    // MARK: Client

    private let userId = "0b6f1c2d-3e4a-4b5c-8d6e-7f8091a2b3c4"
    private let sessionId = "1c2d3e4f-5a6b-4c7d-8e9f-a0b1c2d3e4f5"

    private func session() -> SyncSession {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [SyncStubProtocol.self]
        let http = SyncHTTP(server: .staging, session: URLSession(configuration: configuration), build: 119)
        let tokens = SyncTokens(accessToken: "access-1", accessExpiry: Date().addingTimeInterval(600),
                                refreshToken: "mrt1.a.b", sessionId: sessionId, userId: userId)
        return SyncSession(http: http, store: MemorySyncTokenStore(tokens))
    }

    private func json(_ value: Any) -> Data { try! JSONSerialization.data(withJSONObject: value) }

    func testCreateUploadsCiphertextWithBearer() async throws {
        let shareID = vectorShareID
        let draftID = "11111111-2222-4333-8444-555555555555"
        let created: [String: Any] = ["id": shareID, "draftId": draftID, "expiresAt": 1_800_000_000_000 as Double,
                                      "createdAt": 1_766_966_400_000 as Double, "revokedAt": NSNull(), "expired": false]
        SyncStubProtocol.install { _ in .init(status: 201, body: self.json(created)) }
        let client = MarginLinkClient(session: session())
        let envelope = Data([1, 2, 3, 4])
        let share = try await client.create(id: shareID, draftID: draftID, ciphertext: envelope,
                                            expiresAt: Date(timeIntervalSince1970: 1_800_000_000))
        XCTAssertEqual(share.id, shareID)
        XCTAssertEqual(share.draftID, draftID)
        XCTAssertEqual(share.expiresAt, 1_800_000_000_000)
        XCTAssertFalse(share.expired)
        XCTAssertTrue(share.isActive(now: Date(timeIntervalSince1970: 1_766_966_500)))
        XCTAssertFalse(share.isActive(now: Date(timeIntervalSince1970: 1_800_000_001)))

        let request = try XCTUnwrap(SyncStubProtocol.seen.first)
        XCTAssertEqual(request.httpMethod, "POST")
        XCTAssertEqual(request.url?.absoluteString, "https://sync-staging.matilde.page/v1/shares")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer access-1")
        XCTAssertEqual(request.value(forHTTPHeaderField: "X-Matilde-Build"), "119")
        let body = try XCTUnwrap(request.httpBody)
        let decoded = try XCTUnwrap(try JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(decoded["id"] as? String, shareID)
        XCTAssertEqual(decoded["draftId"] as? String, draftID)
        XCTAssertEqual(decoded["ciphertext"] as? String, envelope.base64URLEncodedString)
        XCTAssertEqual(decoded["expiresAt"] as? Double, 1_800_000_000_000)

        // Invalid share ids never reach the network.
        SyncStubProtocol.install { _ in .init(status: 500, body: Data()) }
        do { _ = try await client.create(id: "bad", draftID: draftID, ciphertext: envelope, expiresAt: nil); XCTFail() }
        catch { XCTAssertEqual(error as? SyncCryptoError, .invalidContext("share id must be 22 base64url characters")) }
        XCTAssertTrue(SyncStubProtocol.seen.isEmpty)
    }

    func testListFiltersByDraftAndDecodesExpiry() async throws {
        let draftID = "11111111-2222-4333-8444-555555555555"
        let shares: [String: Any] = ["shares": [
            ["id": vectorShareID, "draftId": draftID, "expiresAt": NSNull(), "createdAt": 1_766_966_400_000 as Double, "revokedAt": NSNull(), "expired": false],
            ["id": "AQIDBAUGBwgJCgsMDQ4PEA", "draftId": draftID, "expiresAt": 1_000 as Double, "createdAt": 500 as Double, "revokedAt": NSNull(), "expired": true],
        ]]
        SyncStubProtocol.install { _ in .init(status: 200, body: self.json(shares)) }
        let client = MarginLinkClient(session: session())
        let listed = try await client.list(draftID: draftID)
        XCTAssertEqual(listed.map(\.id), [vectorShareID, "AQIDBAUGBwgJCgsMDQ4PEA"])
        XCTAssertNil(listed[0].expiresAt)
        XCTAssertFalse(listed[0].expired)
        XCTAssertTrue(listed[1].expired)
        XCTAssertEqual(listed[1].expiresDate, Date(timeIntervalSince1970: 1))
        let request = try XCTUnwrap(SyncStubProtocol.seen.first)
        XCTAssertEqual(request.httpMethod, "GET")
        XCTAssertEqual(request.url?.absoluteString, "https://sync-staging.matilde.page/v1/shares?draftId=\(draftID)")
    }

    func testRevokeCallsDelete() async throws {
        SyncStubProtocol.install { _ in .init(status: 200, body: self.json(["ok": true, "id": self.vectorShareID])) }
        let client = MarginLinkClient(session: session())
        try await client.revoke(id: vectorShareID)
        let request = try XCTUnwrap(SyncStubProtocol.seen.first)
        XCTAssertEqual(request.httpMethod, "DELETE")
        XCTAssertEqual(request.url?.absoluteString, "https://sync-staging.matilde.page/v1/shares/\(vectorShareID)")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer access-1")
    }

    func testFetchAndDecryptComments() async throws {
        let key = try vectorKeyValue()
        let shareID = vectorShareID
        // Sealed locally with the shared vector; the server only holds the envelope.
        let envelope = try XCTUnwrap(Data(base64URLEncoded: vectorCommentEnvelope))
        let rows: [String: Any] = ["comments": [
            ["id": vectorCommentID, "ciphertext": envelope.base64URLEncodedString, "createdAt": 1_766_966_500_000 as Double],
            ["id": "00000000-0000-4000-8000-000000000000", "ciphertext": Data([1, 2, 3]).base64URLEncodedString, "createdAt": 1_766_966_600_000 as Double],
        ]]
        SyncStubProtocol.install { _ in .init(status: 200, body: self.json(rows)) }
        let client = MarginLinkClient(session: session())
        let comments = try await client.decryptedComments(shareID: shareID, key: key)
        // The unreadable row is skipped, not fatal; the readable one decrypts to the reader's note.
        XCTAssertEqual(comments.count, 1)
        XCTAssertEqual(comments[0].id, vectorCommentID)
        XCTAssertEqual(comments[0].author, "Anna")
        XCTAssertEqual(comments[0].body, "Lovely.")
        XCTAssertEqual(comments[0].quote, "bold")
        XCTAssertEqual(comments[0].prefix, "Start. ")
        XCTAssertEqual(comments[0].suffix, " End.")
        let request = try XCTUnwrap(SyncStubProtocol.seen.first)
        XCTAssertEqual(request.url?.absoluteString, "https://sync-staging.matilde.page/v1/shares/\(shareID)/comments")
        XCTAssertEqual(request.httpMethod, "GET")
    }
}

