import SwiftUI
import XCTest
@testable import Chorus

@MainActor
final class RichDisplayTests: XCTestCase {
    /// `CHORUS_SHOTS=<folder>` keeps what was drawn, to look at.
    private func keep(_ image: NSImage?, _ name: String) {
        guard let dir = ProcessInfo.processInfo.environment["CHORUS_SHOTS"], let image,
              let tiff = image.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) else { return }
        try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    func testDiagramsFormulasAndSVGBecomePictures() async throws {
        let r = RichRenderer()
        let flow = try await r.image(.mermaid, "flowchart LR\n  A[ลูกค้า] --> B{จ่าย?}", dark: false)
        XCTAssertGreaterThan(flow.size.width, 80)
        let math = try await r.image(.math, #"T = \sum_{i=1}^{n} p_i (1 - d)"#, dark: true)
        XCTAssertGreaterThan(math.size.width, 60)
        let svg = try await r.image(.svg, #"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40"><rect width="120" height="40" fill="red"/></svg>"#, dark: false)
        XCTAssertEqual(svg.size.width, 128, accuracy: 4)
        XCTAssertNotNil(r.cached(.mermaid, "flowchart LR\n  A[ลูกค้า] --> B{จ่าย?}", dark: false))
        keep(flow, "flow"); keep(math, "math"); keep(svg, "svg")
    }

    func testABrokenDiagramSaysSoAndTheNextOneStillDraws() async throws {
        let r = RichRenderer()
        do {
            _ = try await r.image(.mermaid, "flowchart LR\n A --> [", dark: false)
            XCTFail("must not draw")
        } catch { XCTAssertFalse(error.localizedDescription.isEmpty) }
        let ok = try await r.image(.mermaid, "flowchart LR\n A --> B", dark: false)
        XCTAssertGreaterThan(ok.size.width, 40)
    }

    func testFencesThatAreSeenNotRead() {
        XCTAssertEqual(RichBlock.of("mermaid", ""), .picture(.mermaid))
        XCTAssertEqual(RichBlock.of("xml", " <svg></svg>"), .picture(.svg))
        XCTAssertNil(RichBlock.of("html", "<b>x</b>"), "a snippet about a tag stays code")
        XCTAssertEqual(RichBlock.of("HTML", "<!doctype html><p>x"), .page)
        XCTAssertNil(RichBlock.of("rust", "fn main() {}"))
        XCTAssertEqual(RichBlock.rows("a,b\n\"x, y\",\"say \"\"hi\"\"\"\n", separator: ","), [["a", "b"], ["x, y", "say \"hi\""]])
        XCTAssertEqual(CodeText.fileName("python"), "a.py")
        XCTAssertEqual(CodeText.fileName("ts {1,2}"), "a.ts")
    }

    func testFormulaAndPictureBlocks() {
        XCTAssertEqual(MarkdownBody.blocks("ก่อน\n\n$$\na + b\n$$\n\nหลัง"), [.prose("ก่อน"), .code("math", "a + b"), .prose("หลัง")])
        XCTAssertEqual(MarkdownBody.blocks("$$x^2$$"), [.code("math", "x^2")])
        XCTAssertEqual(MarkdownBody.blocks("![ภาพ](out/a.png)"), [.image(alt: "ภาพ", target: "out/a.png")])
        XCTAssertEqual(MarkdownBody.blocks("ราคา $$ ไม่ปิด").count, 1)
    }

    /// Nothing generated may reach the network or the rest of the app.
    func testAGeneratedPageIsConfined() {
        let html = ArtifactPreviewSecurity.sandboxedHTML("<script>fetch('https://x')</script>")
        XCTAssertTrue(html.contains("connect-src 'none'"))
        XCTAssertTrue(html.contains("sandbox="))
        XCTAssertFalse(html.contains("https://cdn"))
    }

    // MARK: whose tool

    func testChorusToolsAreToldApart() {
        for call in ["other: mcp__chorus__chorus_ask_user", "execute: chorus: chorus_ask_user", "other: Tool: chorus/chorus_ask_user"] {
            XCTAssertEqual(ToolStep(id: 0, call: call).chorusTool, "chorus_ask_user", call)
        }
        XCTAssertEqual(ToolStep(id: 0, call: "other: mcp__github__list_issues").owner, .server("github"))
        XCTAssertEqual(ToolStep(id: 0, call: "other: mcp__github__list_issues").label, "list_issues")
        XCTAssertNil(ToolStep(id: 0, call: "execute: git log chorus: x").owner)
    }

    // MARK: the stage

    func testTheStageTurnsAroundTheLead() {
        var v = StageProjection()
        v.centre = CGPoint(x: 100, y: 100)
        XCTAssertEqual(v.point(0, 0), v.centre)
        let before = v.point(2, 0)
        v.yaw += .pi
        let after = v.point(2, 0)
        XCTAssertEqual(before.x + after.x, 200, accuracy: 0.01)
        XCTAssertLessThan(v.point(0, 0, 1).y, 100, "up is up")
    }

    func testEverySeatIsItsOwn() {
        for n in 1...14 {
            let s = StageProjection.seats(n)
            XCTAssertEqual(s.count, n)
            for i in s.indices { for j in s.indices where j > i { XCTAssertGreaterThan(hypot(s[i].x - s[j].x, s[i].y - s[j].y), 1.3) } }
        }
    }

    /// Through the window and SwiftUI, the way a real click arrives.
    func testTheStageAnswersClicksAndDrags() throws {
        final class Box { var picked: Int64? }
        let box = Box()
        let nodes = [StageNode(id: -1, name: "lead", note: "", provider: "claude", state: .running),
                     StageNode(id: 1, name: "one", note: "", provider: "codex", state: .running)]
        let root = OrchestraStage(nodes: nodes, picked: Binding(get: { box.picked }, set: { box.picked = $0 })) { _ in }
            .frame(width: 440, height: 320).help("x")
        let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 440, height: 320), styleMask: [.titled], backing: .buffered, defer: false)
        w.isReleasedWhenClosed = false
        w.alphaValue = 0
        w.orderFrontRegardless()
        w.contentView = NSHostingView(rootView: root)
        w.contentView?.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        func find(_ v: NSView) -> StageView? { (v as? StageView) ?? v.subviews.lazy.compactMap(find).first }
        let stage = try XCTUnwrap(find(try XCTUnwrap(w.contentView)))
        func send(_ t: NSEvent.EventType, _ p: CGPoint) throws {
            w.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(with: t, location: stage.convert(p, to: nil), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                          windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)))
        }
        let seat = StageProjection.seats(1)[0], at = stage.view.point(seat.x, seat.y, 0.2)
        try send(.leftMouseDown, at); try send(.leftMouseUp, at)
        XCTAssertEqual(box.picked, 1)
        let yaw = stage.view.yaw
        try send(.leftMouseDown, CGPoint(x: 60, y: 280)); try send(.leftMouseDragged, CGPoint(x: 160, y: 280)); try send(.leftMouseUp, CGPoint(x: 160, y: 280))
        XCTAssertNotEqual(stage.view.yaw, yaw)
        w.close()
    }

    func testStageShot() throws {
        let nodes = [StageNode(id: -1, name: "หัวหน้าทีม", note: "กำลังคุม", provider: "claude", state: .running),
                     StageNode(id: 1, name: "builder", note: "กำลังทำ", provider: "codex", state: .running, files: 3),
                     StageNode(id: 2, name: "reviewer", note: "รอ", provider: "claude", state: .waiting),
                     StageNode(id: 3, name: "tester", note: "เสร็จ", provider: "codex", state: .done, files: 5),
                     StageNode(id: 4, name: "designer", note: "ล้มเหลว", provider: "gemini", state: .failed, files: 1)]
        for dark in [false, true] {
            let v = StageView(frame: NSRect(x: 0, y: 0, width: 440, height: 320))
            let w = NSWindow(contentRect: v.frame, styleMask: .borderless, backing: .buffered, defer: false)
            w.isReleasedWhenClosed = false
            w.contentView = v
            v.show(nodes, picked: 1, still: true, dark: dark)
            v.layoutSubtreeIfNeeded()
            CATransaction.flush()
            let ctx = try XCTUnwrap(CGContext(data: nil, width: 880, height: 640, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            ctx.setFillColor(dark ? CGColor(red: 0.1, green: 0.11, blue: 0.145, alpha: 1) : .white)
            ctx.fill(CGRect(x: 0, y: 0, width: 880, height: 640))
            ctx.translateBy(x: 0, y: 640); ctx.scaleBy(x: 2, y: -2)
            v.layer?.render(in: ctx)
            keep(NSImage(cgImage: try XCTUnwrap(ctx.makeImage()), size: NSSize(width: 880, height: 640)), dark ? "stage-dark" : "stage")
        }
    }
}
