import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

// Margin links (E2EE human feedback): the client for the sync server's /v1/shares endpoints
// (server/PROTOCOL.md, "Margin links"). Uses the user's existing sync session; the server only
// ever receives ciphertext (see MarginLinkCrypto). Never logs keys, ciphertext or comments.

/// One margin link as the server lists it. Times are milliseconds since the Unix epoch.
public struct MarginLinkShare: Decodable, Equatable, Sendable, Identifiable {
    public let id: String
    public let draftID: String
    public let expiresAt: Double?
    public let createdAt: Double
    public let revokedAt: Double?
    /// True when the link has passed its expiry (the server still returns it to its owner so
    /// notes left on it can be read).
    public let expired: Bool

    enum CodingKeys: String, CodingKey { case id, draftID = "draftId", expiresAt, createdAt, revokedAt, expired }

    public init(id: String, draftID: String, expiresAt: Double? = nil, createdAt: Double, revokedAt: Double? = nil, expired: Bool = false) {
        self.id = id
        self.draftID = draftID
        self.expiresAt = expiresAt
        self.createdAt = createdAt
        self.revokedAt = revokedAt
        self.expired = expired
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(String.self, forKey: .id)
        draftID = try container.decode(String.self, forKey: .draftID)
        expiresAt = try container.decodeIfPresent(Double.self, forKey: .expiresAt)
        createdAt = try container.decode(Double.self, forKey: .createdAt)
        revokedAt = try container.decodeIfPresent(Double.self, forKey: .revokedAt)
        expired = try container.decodeIfPresent(Bool.self, forKey: .expired) ?? false
    }

    public var createdDate: Date { Date(timeIntervalSince1970: createdAt / 1000) }
    public var expiresDate: Date? { expiresAt.map { Date(timeIntervalSince1970: $0 / 1000) } }
    public var revokedDate: Date? { revokedAt.map { Date(timeIntervalSince1970: $0 / 1000) } }

    /// Active right now: not revoked and not past its expiry.
    public func isActive(now: Date = Date()) -> Bool {
        guard revokedAt == nil else { return false }
        guard let expiresAt else { return true }
        return expiresAt > now.timeIntervalSince1970 * 1000
    }
}

/// An encrypted reader comment as stored by the server.
public struct MarginLinkCommentRow: Equatable, Sendable, Identifiable {
    public let id: String
    public let ciphertext: Data
    public let createdAt: Double

    public init(id: String, ciphertext: Data, createdAt: Double) {
        self.id = id
        self.ciphertext = ciphertext
        self.createdAt = createdAt
    }
}

extension MarginLinkCommentRow: Decodable {
    private enum CodingKeys: String, CodingKey { case id, ciphertext, createdAt }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(String.self, forKey: .id)
        let encoded = try container.decode(String.self, forKey: .ciphertext)
        guard let data = Data(base64URLEncoded: encoded) else { throw SyncCryptoError.malformed }
        ciphertext = data
        createdAt = try container.decode(Double.self, forKey: .createdAt)
    }
}

/// Talks to the sync server's `/v1/shares` endpoints with the signed-in sync session.
public struct MarginLinkClient: Sendable {
    public let session: SyncSession

    public init(session: SyncSession) {
        self.session = session
    }

    private var http: SyncHTTP { session.http }

    private struct CommentList: Decodable { let comments: [MarginLinkCommentRow] }
    private struct ShareList: Decodable { let shares: [MarginLinkShare] }

    private struct CreateRequest: Encodable {
        let id: String
        let draftId: String
        let ciphertext: String
        let expiresAt: Double?

        enum CodingKeys: String, CodingKey { case id, draftId, ciphertext, expiresAt }

        func encode(to encoder: Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(id, forKey: .id)
            try container.encode(draftId, forKey: .draftId)
            try container.encode(ciphertext, forKey: .ciphertext)
            try container.encode(expiresAt, forKey: .expiresAt)
        }
    }

    /// Uploads an encrypted snapshot (`POST /v1/shares`). The share id comes from
    /// `MarginLinkID.generate()` and is bound into the ciphertext's associated data.
    public func create(id: String, draftID: String, ciphertext: Data, expiresAt: Date?) async throws -> MarginLinkShare {
        try MarginLinkID.validate(id)
        let body = try SyncHTTP.encode(CreateRequest(
            id: id, draftId: draftID, ciphertext: ciphertext.base64URLEncodedString,
            expiresAt: expiresAt.map { ($0.timeIntervalSince1970 * 1000).rounded() }
        ))
        let http = http
        return try SyncHTTP.decode(MarginLinkShare.self, try await session.send { http.request("POST", "shares", json: body, token: $0) })
    }

    /// The writer's links (`GET /v1/shares`), newest first. Includes links whose expiry has
    /// passed so their notes can still be read; revoked links are left out.
    public func list(draftID: String? = nil) async throws -> [MarginLinkShare] {
        var path = "shares"
        if let draftID, !draftID.isEmpty {
            let escaped = draftID.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_"))) ?? draftID
            path += "?draftId=\(escaped)"
        }
        let http = http
        let target = path
        return try SyncHTTP.decode(ShareList.self, try await session.send { http.request("GET", target, token: $0) }).shares
    }

    /// Revokes a link (`DELETE /v1/shares/:id`): the public link immediately stops opening.
    public func revoke(id: String) async throws {
        try MarginLinkID.validate(id)
        let http = http
        _ = try await session.send { http.request("DELETE", "shares/\(id)", token: $0) }
    }

    /// The encrypted reader comments on one of the writer's links (`GET /v1/shares/:id/comments`).
    public func comments(shareID: String) async throws -> [MarginLinkCommentRow] {
        try MarginLinkID.validate(shareID)
        let http = http
        return try SyncHTTP.decode(CommentList.self, try await session.send { http.request("GET", "shares/\(shareID)/comments", token: $0) }).comments
    }

    /// Fetches and decrypts the reader comments of one link. Rows that fail to decrypt (a
    /// different key, tampered bytes) are skipped.
    public func decryptedComments(shareID: String, key: MarginLinkKey) async throws -> [MarginLinkComment] {
        let rows = try await comments(shareID: shareID)
        return rows.compactMap { row in
            try? MarginLinkCrypto.openComment(row.ciphertext, shareID: shareID, commentID: row.id, key: key)
        }
    }
}

