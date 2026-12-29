import Foundation
#if canImport(CryptoKit)
import CryptoKit
#else
import Crypto
#endif

// Margin links (E2EE human feedback): a writer shares a note at a public URL whose fragment
// carries a random 256-bit link key. The server stores only ciphertext: the encrypted snapshot
// and the encrypted reader comments. Specified in docs/margin-links.md; the web reader in
// apps/web (src/lib/reader/crypto.ts) implements the same format with WebCrypto.
//
// Wire formats (v1):
//   envelope     = version(1)=0x01 | nonce(12) | ciphertext | tag(16)      (AES-256-GCM)
//   snapshot AAD = "matilde-share-v1:snapshot:" + shareId
//   comment AAD  = "matilde-share-v1:comment:" + shareId + ":" + commentId
//   comment key  = HKDF-SHA256(link key, salt = empty, info = "matilde-share-comment-v1")
//   share id     = base64url(random 16 bytes), 22 characters
//   link URL     = https://matilde.page/r/<shareId>#k=<base64url(link key)>
//
// Nothing in this module logs or prints key material or plaintext.

public enum MarginLinkCryptoConstants {
    public static let formatVersion: UInt8 = 1
    public static let linkKeySize = 32
    public static let shareIDBytes = 16
    public static let shareIDLength = 22
    public static let nonceSize = SyncCryptoConstants.nonceSize
    public static let tagSize = SyncCryptoConstants.tagSize
    public static let headerSize = 1 + nonceSize
    public static let commentKeyInfo = "matilde-share-comment-v1"
    public static let snapshotInfo = "matilde-share-v1:snapshot:"
    public static let commentInfo = "matilde-share-v1:comment:"
    public static let linkPrefix = "https://matilde.page/r/"
}

// MARK: - Base64url

extension Data {
    /// Unpadded base64url, as used in the URL fragment, the share id and the wire JSON.
    public var base64URLEncodedString: String {
        base64EncodedString().replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    public init?(base64URLEncoded text: String) {
        guard !text.contains(where: { !"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-".contains($0) }) else { return nil }
        var padded = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        let remainder = padded.count % 4
        if remainder == 1 { return nil }
        if remainder > 0 { padded += String(repeating: "=", count: 4 - remainder) }
        guard let data = Data(base64Encoded: padded) else { return nil }
        self = data
    }
}

// MARK: - Key, share id and link URL

/// The random 256-bit link key. It lives only in the link's URL fragment and on the writer's
/// devices; the server never sees it.
public struct MarginLinkKey: Equatable, Sendable {
    public let bytes: Data

    public init(bytes: Data) throws {
        guard bytes.count == MarginLinkCryptoConstants.linkKeySize else { throw SyncCryptoError.malformed }
        self.bytes = bytes
    }

    public static func generate() -> MarginLinkKey {
        MarginLinkKey(unchecked: SyncBytes.random(MarginLinkCryptoConstants.linkKeySize))
    }

    /// Decodes the `#k=` fragment value.
    public init?(base64url: String) {
        guard let bytes = Data(base64URLEncoded: base64url), bytes.count == MarginLinkCryptoConstants.linkKeySize else { return nil }
        self.bytes = bytes
    }

    private init(unchecked bytes: Data) { self.bytes = bytes }

    public var base64url: String { bytes.base64URLEncodedString }

    fileprivate var symmetricKey: SymmetricKey { SymmetricKey(data: bytes) }
}

extension MarginLinkKey: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "MarginLinkKey(<redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [:]) }
}

public enum MarginLinkID {
    /// A fresh opaque share id: 16 random bytes as 22 base64url characters.
    public static func generate() -> String {
        SyncBytes.random(MarginLinkCryptoConstants.shareIDBytes).base64URLEncodedString
    }

    /// Share ids appear in URLs and as associated data, so only the canonical form is accepted.
    public static func isValid(_ id: String) -> Bool {
        guard id.count == MarginLinkCryptoConstants.shareIDLength else { return false }
        guard let bytes = Data(base64URLEncoded: id), bytes.count == MarginLinkCryptoConstants.shareIDBytes else { return false }
        return bytes.base64URLEncodedString == id
    }

    public static func validate(_ id: String) throws {
        guard isValid(id) else { throw SyncCryptoError.invalidContext("share id must be 22 base64url characters") }
    }
}

/// The public reader link: the share id in the path, the link key in the fragment.
public struct MarginLinkURL: Equatable, Sendable {
    public let id: String
    public let key: MarginLinkKey

    public init(id: String, key: MarginLinkKey) {
        self.id = id
        self.key = key
    }

    public var string: String { "\(MarginLinkCryptoConstants.linkPrefix)\(id)#k=\(key.base64url)" }
    public var url: URL { URL(string: string)! }

    /// Reads a reader link (or just its fragment into an existing share id).
    public static func parse(_ string: String) -> MarginLinkURL? {
        guard let url = URL(string: string.trimmingCharacters(in: .whitespacesAndNewlines)) else { return nil }
        return parse(url)
    }

    public static func parse(_ url: URL) -> MarginLinkURL? {
        guard url.scheme?.lowercased() == "https", url.host?.lowercased() == "matilde.page" else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        guard parts.count == 2, parts[0] == "r", MarginLinkID.isValid(parts[1]) else { return nil }
        guard let fragment = url.fragment, fragment.hasPrefix("k=") else { return nil }
        guard let key = MarginLinkKey(base64url: String(fragment.dropFirst(2))) else { return nil }
        return MarginLinkURL(id: parts[1], key: key)
    }
}

// MARK: - Snapshot and comments

/// The encrypted snapshot of a note: canonical JSON `{version, title, goal?, body, createdAt}`.
public struct MarginLinkSnapshot: Codable, Equatable, Sendable {
    public static let currentVersion = 1

    public var version: Int
    public var title: String
    public var goal: String?
    public var body: String
    /// Milliseconds since the Unix epoch.
    public var createdAt: Int64

    public init(version: Int = MarginLinkSnapshot.currentVersion, title: String, goal: String?, body: String, createdAt: Int64) {
        self.version = version
        self.title = title
        self.goal = goal
        self.body = body
        self.createdAt = createdAt
    }

    public init(title: String, goal: String?, body: String, createdAt: Date = Date()) {
        self.init(version: Self.currentVersion, title: title, goal: goal?.isEmpty == true ? nil : goal, body: body,
                  createdAt: Int64((createdAt.timeIntervalSince1970 * 1000).rounded()))
    }

    public var createdDate: Date { Date(timeIntervalSince1970: Double(createdAt) / 1000) }

    /// Deterministic JSON: sorted keys, unescaped slashes, no whitespace.
    public func canonicalJSON() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(self)
    }

    public static func decode(_ json: Data) throws -> MarginLinkSnapshot {
        try JSONDecoder().decode(MarginLinkSnapshot.self, from: json)
    }
}

/// A reader's margin note on a passage. Anchors use the same quote and context fields as
/// `UserComment` (UTF-16 context of up to 40 units on each side, taken from the snapshot body).
public struct MarginLinkComment: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var author: String
    public var body: String
    public var quote: String
    public var prefix: String
    public var suffix: String
    /// Milliseconds since the Unix epoch.
    public var createdAt: Int64

    public init(id: String, author: String, body: String, quote: String, prefix: String, suffix: String, createdAt: Int64) {
        self.id = id
        self.author = author
        self.body = body
        self.quote = quote
        self.prefix = prefix
        self.suffix = suffix
        self.createdAt = createdAt
    }

    public var createdDate: Date { Date(timeIntervalSince1970: Double(createdAt) / 1000) }

    public func canonicalJSON() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(self)
    }

    public static func decode(_ json: Data) throws -> MarginLinkComment {
        try JSONDecoder().decode(MarginLinkComment.self, from: json)
    }
}

// MARK: - Encryption

public enum MarginLinkCrypto {
    public static let version = MarginLinkCryptoConstants.formatVersion

    // MARK: Associated data

    public static func snapshotAssociatedData(shareID: String) throws -> Data {
        try MarginLinkID.validate(shareID)
        return Data((MarginLinkCryptoConstants.snapshotInfo + shareID).utf8)
    }

    public static func commentAssociatedData(shareID: String, commentID: String) throws -> Data {
        try MarginLinkID.validate(shareID)
        try validateCommentID(commentID)
        return Data((MarginLinkCryptoConstants.commentInfo + shareID + ":" + commentID).utf8)
    }

    public static func validateCommentID(_ id: String) throws {
        guard id.count == 36, id == id.lowercased(), UUID(uuidString: id) != nil else {
            throw SyncCryptoError.invalidContext("comment id must be a lowercase UUID")
        }
    }

    // MARK: Comment key

    /// HKDF-SHA256 from the link key: comments never reuse the snapshot's AES key.
    public static func commentKey(from key: MarginLinkKey) -> SymmetricKey {
        SyncAEAD.deriveKey(key.symmetricKey, salt: Data(), info: MarginLinkCryptoConstants.commentKeyInfo)
    }

    // MARK: Envelope

    static func seal(_ plaintext: Data, key: SymmetricKey, nonce: Data, aad: Data) throws -> Data {
        guard nonce.count == MarginLinkCryptoConstants.nonceSize else { throw SyncCryptoError.malformed }
        var out = Data([version])
        out.append(nonce)
        out.append(try SyncAEAD.seal(plaintext, key: key, nonce: nonce, aad: aad))
        return out
    }

    static func open(_ envelope: Data, key: SymmetricKey, aad: Data) throws -> Data {
        guard envelope.count >= MarginLinkCryptoConstants.headerSize + MarginLinkCryptoConstants.tagSize else { throw SyncCryptoError.malformed }
        let version = envelope[envelope.startIndex]
        guard version == MarginLinkCryptoConstants.formatVersion else { throw SyncCryptoError.unsupportedVersion(version) }
        let nonce = SyncBytes.slice(envelope, 1, MarginLinkCryptoConstants.nonceSize)
        let body = SyncBytes.slice(envelope, MarginLinkCryptoConstants.headerSize, envelope.count - MarginLinkCryptoConstants.headerSize)
        return try SyncAEAD.open(body, key: key, nonce: nonce, aad: aad)
    }

    // MARK: Snapshot

    public static func sealSnapshot(_ snapshot: MarginLinkSnapshot, shareID: String, key: MarginLinkKey) throws -> Data {
        try sealSnapshot(json: snapshot.canonicalJSON(), shareID: shareID, key: key, nonce: SyncBytes.random(MarginLinkCryptoConstants.nonceSize))
    }

    /// Deterministic variant for tests and cross-implementation vectors. Never reuse a nonce.
    public static func sealSnapshot(json: Data, shareID: String, key: MarginLinkKey, nonce: Data) throws -> Data {
        try seal(json, key: key.symmetricKey, nonce: nonce, aad: snapshotAssociatedData(shareID: shareID))
    }

    public static func openSnapshotJSON(_ envelope: Data, shareID: String, key: MarginLinkKey) throws -> Data {
        try open(envelope, key: key.symmetricKey, aad: snapshotAssociatedData(shareID: shareID))
    }

    public static func openSnapshot(_ envelope: Data, shareID: String, key: MarginLinkKey) throws -> MarginLinkSnapshot {
        let snapshot = try MarginLinkSnapshot.decode(openSnapshotJSON(envelope, shareID: shareID, key: key))
        guard snapshot.version == MarginLinkSnapshot.currentVersion else { throw SyncCryptoError.unsupportedVersion(UInt8(clamping: snapshot.version)) }
        return snapshot
    }

    // MARK: Comments

    public static func sealComment(_ comment: MarginLinkComment, shareID: String, key: MarginLinkKey) throws -> Data {
        try sealComment(json: comment.canonicalJSON(), shareID: shareID, commentID: comment.id, key: key,
                        nonce: SyncBytes.random(MarginLinkCryptoConstants.nonceSize))
    }

    /// Deterministic variant for tests and cross-implementation vectors. Never reuse a nonce.
    public static func sealComment(json: Data, shareID: String, commentID: String, key: MarginLinkKey, nonce: Data) throws -> Data {
        try seal(json, key: commentKey(from: key), nonce: nonce, aad: commentAssociatedData(shareID: shareID, commentID: commentID))
    }

    public static func openCommentJSON(_ envelope: Data, shareID: String, commentID: String, key: MarginLinkKey) throws -> Data {
        try open(envelope, key: commentKey(from: key), aad: commentAssociatedData(shareID: shareID, commentID: commentID))
    }

    public static func openComment(_ envelope: Data, shareID: String, commentID: String, key: MarginLinkKey) throws -> MarginLinkComment {
        let comment = try MarginLinkComment.decode(openCommentJSON(envelope, shareID: shareID, commentID: commentID, key: key))
        guard comment.id == commentID else { throw SyncCryptoError.invalidContext("comment id mismatch") }
        return comment
    }
}

