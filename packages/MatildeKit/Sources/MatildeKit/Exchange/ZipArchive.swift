import Foundation

/// A minimal ZIP writer (stored entries, no compression) for Word documents and multi-note
/// exports. Dependency-free; file names are UTF-8.
public struct ZipArchive {
    public struct Entry: Equatable {
        public var path: String
        public var data: Data
        public init(path: String, data: Data) { self.path = path; self.data = data }
    }

    public private(set) var entries: [Entry] = []

    public init(_ entries: [Entry] = []) { self.entries = entries }

    public mutating func add(_ path: String, _ data: Data) { entries.append(Entry(path: path, data: data)) }
    public mutating func add(_ path: String, _ text: String) { add(path, Data(text.utf8)) }

    /// The archive's bytes. `date` is written as every entry's modification time.
    public func data(date: Date = Date()) -> Data {
        let (dosTime, dosDate) = Self.dos(date)
        var output = Data()
        var central = Data()
        for entry in entries {
            let name = Data(entry.path.utf8)
            let crc = CRC32.checksum(entry.data)
            let offset = UInt32(truncatingIfNeeded: output.count)
            let size = UInt32(truncatingIfNeeded: entry.data.count)
            // Local file header.
            output.append(le32(0x04034b50))
            output.append(le16(20)); output.append(le16(0x0800)); output.append(le16(0))
            output.append(le16(dosTime)); output.append(le16(dosDate))
            output.append(le32(crc)); output.append(le32(size)); output.append(le32(size))
            output.append(le16(UInt16(name.count))); output.append(le16(0))
            output.append(name)
            output.append(entry.data)
            // Central directory record.
            central.append(le32(0x02014b50))
            central.append(le16(20)); central.append(le16(20)); central.append(le16(0x0800)); central.append(le16(0))
            central.append(le16(dosTime)); central.append(le16(dosDate))
            central.append(le32(crc)); central.append(le32(size)); central.append(le32(size))
            central.append(le16(UInt16(name.count))); central.append(le16(0)); central.append(le16(0))
            central.append(le16(0)); central.append(le16(0)); central.append(le32(0))
            central.append(le32(offset))
            central.append(name)
        }
        let centralOffset = UInt32(truncatingIfNeeded: output.count)
        output.append(central)
        output.append(le32(0x06054b50))
        output.append(le16(0)); output.append(le16(0))
        output.append(le16(UInt16(truncatingIfNeeded: entries.count))); output.append(le16(UInt16(truncatingIfNeeded: entries.count)))
        output.append(le32(UInt32(truncatingIfNeeded: central.count))); output.append(le32(centralOffset))
        output.append(le16(0))
        return output
    }

    /// Reads the entries of a stored (uncompressed) archive, as written by `data()`. Returns nil
    /// for anything else. Used by tests and for reading back exports.
    public static func storedEntries(_ data: Data) -> [Entry]? {
        let bytes = [UInt8](data)
        var entries: [Entry] = []
        var index = 0
        func u16(_ at: Int) -> Int { Int(bytes[at]) | Int(bytes[at + 1]) << 8 }
        func u32(_ at: Int) -> Int { u16(at) | u16(at + 2) << 16 }
        while index + 30 <= bytes.count, u32(index) == 0x04034b50 {
            guard u16(index + 8) == 0 else { return nil }
            let size = u32(index + 18), nameLength = u16(index + 26), extra = u16(index + 28)
            let nameStart = index + 30, dataStart = nameStart + nameLength + extra
            guard dataStart + size <= bytes.count,
                  let name = String(bytes: bytes[nameStart..<(nameStart + nameLength)], encoding: .utf8) else { return nil }
            let content = Data(bytes[dataStart..<(dataStart + size)])
            guard CRC32.checksum(content) == UInt32(u32(index + 14)) else { return nil }
            entries.append(Entry(path: name, data: content))
            index = dataStart + size
        }
        return entries
    }

    private static func dos(_ date: Date) -> (UInt16, UInt16) {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone.current
        let parts = calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: date)
        let year = max(1980, min(2107, parts.year ?? 1980))
        let hour: Int = parts.hour ?? 0, minute: Int = parts.minute ?? 0, second: Int = parts.second ?? 0
        let month: Int = parts.month ?? 1, dayOfMonth: Int = parts.day ?? 1
        let time = UInt16((hour << 11) | (minute << 5) | (second / 2))
        let day = UInt16(((year - 1980) << 9) | (month << 5) | dayOfMonth)
        return (time, day)
    }

    private func le16(_ value: UInt16) -> Data { Data([UInt8(value & 0xFF), UInt8(value >> 8)]) }
    private func le32(_ value: UInt32) -> Data {
        Data([UInt8(value & 0xFF), UInt8((value >> 8) & 0xFF), UInt8((value >> 16) & 0xFF), UInt8(value >> 24)])
    }
}

enum CRC32 {
    private static let table: [UInt32] = (0..<256).map { index in
        var value = UInt32(index)
        for _ in 0..<8 { value = value & 1 == 1 ? 0xEDB88320 ^ (value >> 1) : value >> 1 }
        return value
    }

    static func checksum(_ data: Data) -> UInt32 {
        var crc: UInt32 = 0xFFFFFFFF
        for byte in data { crc = table[Int((crc ^ UInt32(byte)) & 0xFF)] ^ (crc >> 8) }
        return crc ^ 0xFFFFFFFF
    }
}
