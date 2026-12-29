import Foundation

// Margin links: turning a decrypted reader note into a margin comment of the writer's draft.

extension MarginLinkComment {
    /// A margin comment for `draftID`, anchored to this note's quote in the current draft text.
    /// The comment keeps the reader's note id, so importing the same note twice is a no-op once
    /// the writer's comments are checked by id. When the passage is gone the comment is returned
    /// detached (zero length), matching `UserComment`'s rule for a removed passage.
    public func userComment(draftID: String, inDraft draftBody: String) -> UserComment? {
        guard let uuid = UUID(uuidString: id) else { return nil }
        let name = author.trimmingCharacters(in: .whitespacesAndNewlines)
        var comment = UserComment(id: uuid, draftID: draftID, text: body, location: 0, length: 0,
                                  quote: quote, prefix: prefix, suffix: suffix,
                                  created: createdDate, modified: createdDate,
                                  author: name.isEmpty ? "A reader" : name)
        if let range = CommentAnchor.relocate(comment, in: draftBody) {
            comment = CommentAnchor.refreshed(comment, range: range, in: draftBody)
        }
        return comment
    }
}

