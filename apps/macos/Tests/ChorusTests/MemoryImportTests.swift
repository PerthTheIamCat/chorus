import CChorus
import XCTest
@testable import Chorus

final class MemoryImportTests: XCTestCase {
    func testPreviewSkipsDuplicatesAndKeepsOriginalWording() {
        let existing = [MemoryEntry(id: 1, text: "ใช้ภาษาไทย", archived: true)]
        let draft = MemoryDraft.parse("1. ใช้ภาษาไทย\n- สรุปสั้น ๆ\n• สรุปสั้น ๆ\n", existing: existing)
        XCTAssertEqual(draft.map(\.text), ["ใช้ภาษาไทย", "สรุปสั้น ๆ", "สรุปสั้น ๆ"])
        XCTAssertEqual(draft.map(\.selected), [false, true, false])
    }

    func testGlobalMemoryCanBeSavedBeforeOpeningAChat() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let path = folder.appendingPathComponent("personal-memory.db").path

        func request(_ action: String) throws -> MemoryReply {
            let pointer = path.withCString { path in
                action.withCString { chorus_memory_center(nil, path, $0) }
            }
            let reply = try XCTUnwrap(pointer)
            defer { chorus_string_free(reply) }
            return try JSONDecoder().decode(MemoryReply.self, from: Data(String(cString: reply).utf8))
        }

        let saved = try request(#"{"action":"save","texts":["ตอบภาษาไทย"]}"#)
        XCTAssertEqual(saved.ok, true)
        XCTAssertEqual(saved.added?.map(\.text), ["ตอบภาษาไทย"])
        XCTAssertEqual(try request(#"{"action":"list"}"#).entries?.map(\.text), ["ตอบภาษาไทย"])
    }

    func testPreviewDoesNotTruncateLongNotes() {
        let text = String(repeating: "ก", count: 141)
        let draft = MemoryDraft.parse(text, existing: [])
        XCTAssertEqual(draft.first?.text, text)
        XCTAssertEqual(draft.first?.valid, false)
        XCTAssertEqual(draft.first?.selected, false)
    }
}
