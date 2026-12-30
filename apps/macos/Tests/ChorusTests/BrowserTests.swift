import WebKit
import XCTest
@testable import Chorus

/// The browser an agent drives, with a real page in a real web view. Pages are
/// read from disk; what may be opened at all is tested in Rust.
@MainActor
final class BrowserTests: XCTestCase {
    private var dir: URL!
    private var browser: BrowserModel!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("chorus-browser-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        browser = BrowserModel()
    }

    override func tearDown() async throws {
        browser.closeAll()
        try? FileManager.default.removeItem(at: dir)
    }

    private func page(_ html: String, _ name: String = "index.html") throws -> String {
        let f = dir.appendingPathComponent(name)
        try Data("<!doctype html><meta charset=utf-8><title>ทดสอบ</title>\(html)".utf8).write(to: f)
        return f.path
    }

    @discardableResult
    private func open(_ html: String, _ name: String = "index.html") async throws -> [String: Any] {
        let r = await browser.perform(["op": "open", "file": try page(html, name), "root": dir.path, "agent": "codex", "what": "เปิดหน้า"])
        XCTAssertNil(r["error"], "\(r)")
        return r
    }

    /// The script Rust sends, from the repository.
    private static let source = try! String(contentsOf: URL(fileURLWithPath: #filePath)
        .appendingPathComponent("../../../../../crates/chorus-core/src/browser/page.js").standardizedFileURL, encoding: .utf8)

    private func page(_ c: [String: Any], accept: Bool = false, text: String? = nil) async -> [String: Any] {
        var req: [String: Any] = ["op": "script", "source": Self.source, "args": ["c": c], "world": "own", "accept": accept]
        if let text { req["dialog_text"] = text }
        last = await browser.perform(req)
        return last["value"] as? [String: Any] ?? [:]
    }
    private var last: [String: Any] = [:]

    private func look() async -> [String] { await page(["do": "look", "settle": 500])["lines"] as? [String] ?? [] }

    /// The number in front of the line that says `text`.
    private func ref(_ text: String) async throws -> Int {
        let lines = await look()
        let line = try XCTUnwrap(lines.first { $0.contains(text) }, "\(text) in \(lines)")
        return try XCTUnwrap(Int(line.dropFirst().prefix { $0.isNumber }))
    }

    private func js(_ s: String) async -> Any? { await browser.perform(["op": "script", "source": s, "args": [:], "world": "page"])["value"] }

    func testAnAgentReadsFillsAndClicks() async throws {
        let opened = try await open("""
        <h1>เข้าสู่ระบบ</h1><form onsubmit="document.body.append('สวัสดี '+this.name.value);return false">
        <label>ชื่อ <input name=name></label><input type=password aria-label="รหัส">
        <select aria-label="เมือง"><option>กรุงเทพ<option>เชียงใหม่</select><button>ส่ง</button></form>
        """)
        XCTAssertEqual(opened["title"] as? String, "ทดสอบ")
        let lines = await look()
        XCTAssertTrue(lines.contains("# เข้าสู่ระบบ"), "\(lines)")
        XCTAssertTrue(lines.contains { $0.contains("password field") && $0.contains("fill_secret") })
        _ = await page(["do": "type", "ref": try await ref("textbox"), "text": "สมชาย"])
        _ = await page(["do": "select", "ref": try await ref("เมือง"), "value": "เชียงใหม่"])
        _ = await page(["do": "click", "ref": try await ref("button \"ส่ง\"")])
        let after = await look()
        XCTAssertTrue(after.contains { $0.contains("สวัสดี สมชาย") }, "\(after)")
        XCTAssertTrue(after.contains { $0.contains("= \"เชียงใหม่\"") })
        let secret = await page(["do": "type", "ref": try await ref("password field"), "text": "x"])
        XCTAssertEqual(secret["password"] as? Bool, true, "a password is not typed as text")
    }

    func testPicturesAreInPagePixels() async throws {
        try await open("<body style='margin:0;background:#c00'><div style='height:3000px'></div><p>ท้ายหน้า")
        _ = await browser.perform(["op": "size", "width": 390.0, "height": 844.0])
        let shot = await browser.perform(["op": "shot"])
        XCTAssertEqual(shot["width"] as? Int, 390, "\(shot["error"] ?? "")")
        XCTAssertEqual(shot["height"] as? Int, 844)
        let part = await browser.perform(["op": "shot", "rect": [100.0, 100.0, 50.0, 40.0]])
        XCTAssertEqual(part["width"] as? Int, 66)
        let full = await browser.perform(["op": "shot", "full": true])
        XCTAssertEqual(full["width"] as? Int, 390)
        XCTAssertGreaterThan(full["height"] as? Int ?? 0, 3000)
        for s in [shot, full] {
            let data = try XCTUnwrap(Data(base64Encoded: s["jpeg"] as? String ?? ""))
            let color = try XCTUnwrap(NSBitmapImageRep(data: data)?.colorAt(x: 200, y: 60)?.usingColorSpace(.sRGB))
            XCTAssertGreaterThan(color.redComponent, 0.7)
            XCTAssertLessThan(color.greenComponent, 0.2)
        }
        let wide = await js("return innerWidth") as? Int
        XCTAssertEqual(wide, 390)
        let pdf = await browser.perform(["op": "pdf"])
        XCTAssertTrue((pdf["pdf"] as? String)?.hasPrefix("JVBER") == true)
    }

    /// The test's window is never in front, as when the person is in another app.
    func testPointingAtSomethingHoversIt() async throws {
        try await open("""
        <style>#tip{display:none}#b:hover+#tip{display:inline}</style><button id=b>ชี้</button><span id=tip>ลับ</span>
        <script>window.downs=0;onmousedown=()=>downs++</script>
        """)
        let button = await page(["do": "hover", "ref": try await ref("ชี้")])
        let at = try XCTUnwrap(button["at"] as? [String: Any])
        _ = await browser.perform(["op": "mouse", "events": [["type": "move", "x": at["x"]!, "y": at["y"]!]]])
        try await Task.sleep(for: .milliseconds(300))
        _ = await look()
        let tip = await js("return getComputedStyle(tip).display")
        XCTAssertEqual(tip as? String, "inline")
        let downs = await js("return downs")
        XCTAssertEqual(downs as? Int, 0)
    }

    func testAPageWiderThanThePanelStillLaysOutAtItsWidth() async throws {
        try await open("<button style='position:absolute;left:1500px;top:900px;width:60px;height:30px' onclick='window.hit=1'>ไกล</button>")
        _ = await browser.perform(["op": "size", "width": 1920.0, "height": 1080.0])
        let wide = await js("return innerWidth") as? Int
        XCTAssertEqual(Double(wide ?? 0), 1920, accuracy: 2)
        let shot = await browser.perform(["op": "shot"])
        XCTAssertEqual(Double(shot["width"] as? Int ?? 0), 1920, accuracy: 2)
        _ = await browser.perform(["op": "mouse", "events": [["type": "move", "x": 1530.0, "y": 915.0], ["type": "down", "x": 1530.0, "y": 915.0], ["type": "up", "x": 1530.0, "y": 915.0]]])
        try await Task.sleep(for: .milliseconds(200))
        let hit = await js("return window.hit ?? 0") as? Int
        XCTAssertEqual(hit, 1, "a real click lands where the page says")
    }

    func testDialogsAreAnsweredForTheAgentAndReported() async throws {
        try await open("<button onclick=\"document.title=confirm('ลบเลยไหม')?'ลบ':'ไม่ลบ'\">ลบ</button><button onclick=\"document.title=prompt('ชื่ออะไร')\">ถาม</button>")
        _ = await page(["do": "click", "ref": try await ref("button \"ลบ\"")])
        let asked = last
        do { let t = await js("return document.title") as? String; XCTAssertEqual(t, "ไม่ลบ") }
        XCTAssertTrue((asked["dialogs"] as? [String])?.first?.contains("ลบเลยไหม") == true)
        _ = await page(["do": "click", "ref": try await ref("button \"ลบ\"")], accept: true)
        do { let t = await js("return document.title") as? String; XCTAssertEqual(t, "ลบ") }
        _ = await page(["do": "click", "ref": try await ref("button \"ถาม\"")], text: "โต้ง")
        do { let t = await js("return document.title") as? String; XCTAssertEqual(t, "โต้ง") }
    }

    func testAPopupBecomesATabAndClosesAgain() async throws {
        _ = try page("<p>หน้าลูก", "child.html")
        try await open("<button onclick=\"window.open('child.html')\">เปิด</button>")
        _ = await page(["do": "click", "ref": try await ref("เปิด")])
        _ = await browser.perform(["op": "settle", "ms": 2000.0])
        XCTAssertEqual(browser.tabs.count, 2)
        let lines = await look()
        XCTAssertTrue(lines.contains("หน้าลูก"), "the agent is on the new tab: \(lines)")
        let tabs = await browser.perform(["op": "tabs"])["tabs"] as? [[String: Any]] ?? []
        XCTAssertEqual(tabs.map { $0["active"] as? Bool }, [false, true])
        _ = await browser.perform(["op": "close_tab", "tab": tabs[1]["id"]!])
        XCTAssertEqual(browser.tabs.count, 1)
    }

    func testConsoleErrorsAndFailedFilesAreKept() async throws {
        try await open("<script>console.log('มาแล้ว',{a:1});setTimeout(()=>{throw new Error('พัง')},0)</script><img src=nothing.png>")
        try await Task.sleep(for: .milliseconds(300))
        let logs = await browser.perform(["op": "logs"])["entries"] as? [[String: Any]] ?? []
        let text = logs.compactMap { $0["text"] as? String }.joined(separator: "\n")
        XCTAssertTrue(text.contains("มาแล้ว {\"a\":1}"), text)
        // WebKit hides the message of a script from disk; that it failed is still there.
        XCTAssertTrue(text.contains("Script error") || text.contains("พัง"), text)
        XCTAssertTrue(text.contains("nothing.png"), text)
        _ = await browser.perform(["op": "logs", "clear": true])
        let left = await browser.perform(["op": "logs"])["entries"] as? [Any]
        XCTAssertEqual(left?.count, 0)
    }

    func testAPageFromDiskStaysInItsFolder() {
        let root = URL(fileURLWithPath: "/tmp/shop")
        XCTAssertTrue(BrowserModel.allows(URL(fileURLWithPath: "/tmp/shop/a/b.html"), mainFrame: true, root: root))
        XCTAssertFalse(BrowserModel.allows(URL(fileURLWithPath: "/tmp/shop/.env"), mainFrame: true, root: root))
        XCTAssertFalse(BrowserModel.allows(URL(fileURLWithPath: "/tmp/shop/../x.html"), mainFrame: true, root: root))
        XCTAssertFalse(BrowserModel.allows(URL(fileURLWithPath: "/tmp/shopping/x.html"), mainFrame: true, root: root))
        XCTAssertFalse(BrowserModel.allows(URL(fileURLWithPath: "/tmp/shop/x.html"), mainFrame: true, root: nil))
        XCTAssertFalse(BrowserModel.allows(URL(string: "javascript:alert(1)"), mainFrame: true, root: root))
        XCTAssertFalse(BrowserModel.allows(URL(string: "data:text/html,x"), mainFrame: true, root: root))
        XCTAssertTrue(BrowserModel.allows(URL(string: "https://example.com"), mainFrame: true, root: nil))
    }

    func testDarkUploadAndScriptErrors() async throws {
        try await open("<input type=file aria-label=ไฟล์><div draggable=true>ลาก</div>")
        _ = await browser.perform(["op": "appearance", "mode": "dark"])
        let dark = await js("return matchMedia('(prefers-color-scheme: dark)').matches") as? Bool
        XCTAssertEqual(dark, true)
        _ = await page(["do": "upload", "ref": try await ref("file input"), "files": [["name": "a.txt", "type": "text/plain", "data": "aGk="]]])
        let lines = await look()
        XCTAssertTrue(lines.contains { $0.contains("= a.txt") }, "\(lines)")
        let bad = await browser.perform(["op": "script", "source": "return nope.x", "args": [:], "world": "page"])
        XCTAssertTrue((bad["error"] as? String)?.contains("nope") == true, "\(bad)")
        let none = await browser.perform(["op": "select_tab", "tab": 99])
        XCTAssertNotNil(none["error"])
    }

    func testWithoutAPageItSaysWhatToDo() async {
        let r = await browser.perform(["op": "script", "source": "return 1", "args": [:]])
        XCTAssertTrue((r["error"] as? String)?.contains("open") == true)
    }
}
