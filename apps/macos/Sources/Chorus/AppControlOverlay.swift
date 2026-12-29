import AppKit
import CChorus
import Combine
import SwiftUI

// What the person sees while an agent works in another app: a pointer of the
// agent's own (the real one never moves) and a small bar with who is where, a
// stop button and any question. Both are non-activating panels, so answering
// does not bring Chorus in front of the app being worked on. Drawing only: what
// may be done is decided in chorus-core/src/app_control.rs.

struct AppControlStep: Decodable, Equatable {
    let event: String
    /// The agent runs outside Chorus: no turn of ours to stop.
    var outside: Bool?
    var agent: String?
    var app: String?
    var what: String?
    var x: Double?
    var y: Double?
}

@MainActor
final class AppControlOverlay: ObservableObject {
    static let shared = AppControlOverlay()

    @Published private(set) var step: AppControlStep?
    /// No step for a while, but the permission still stands.
    @Published private(set) var resting = false
    private var cursor: NSPanel?
    private var bar: NSPanel?
    private var hideCursor: DispatchWorkItem?
    private var watching: AnyCancellable?
    private let outside = OutsideAgents.shared
    private weak var engine: Engine?

    /// Room for the arrow and the agent's name.
    private static let cursorSize = NSSize(width: 150, height: 44)

    func start(engine: Engine) {
        guard self.engine == nil else { return }
        self.engine = engine
        let cb: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Void = { _, json in
            guard let json, let s = try? JSONDecoder().decode(AppControlStep.self, from: Data(String(cString: json).utf8)) else { return }
            DispatchQueue.main.async { AppControlOverlay.shared.take(s) }
        }
        chorus_set_app_control_callback(cb, nil)
        watching = engine.$pendingAsk.map { _ in () }
            .merge(with: outside.$ask.map { _ in () })
            .receive(on: RunLoop.main).sink { [weak self] in self?.refreshBar() }
        outside.start()
    }

    private func take(_ s: AppControlStep) {
        guard s.event == "act" else {
            // Another agent may be the one on show.
            guard step?.outside ?? false == s.outside ?? false else { return }
            step = nil
            hideCursor?.cancel()
            cursor?.orderOut(nil)
            refreshBar()
            return
        }
        step = s
        resting = false
        refreshBar()
        if let x = s.x, let y = s.y { point(at: x, y) }
        hideCursor?.cancel()
        let rest = DispatchWorkItem { [weak self] in
            self?.cursor?.orderOut(nil)
            self?.resting = true
        }
        hideCursor = rest
        DispatchQueue.main.asyncAfter(deadline: .now() + 6, execute: rest)
    }

    /// `codex@personal` reads "Codex (personal)", as in the thread.
    static func label(_ agent: String?) -> String {
        // A name the person typed for an agent outside Chorus stays as typed.
        if let agent, agent.contains(where: \.isUppercase) { return agent }
        let p = (agent ?? "agent").split(separator: "@", maxSplits: 1).map(String.init)
        let name = (p.first ?? "agent").capitalized
        return p.count > 1 ? "\(name) (\(p[1]))" : name
    }

    /// Accessibility counts from the top of the main screen, AppKit from its bottom.
    static func panelOrigin(x: Double, y: Double, mainHeight: Double, size: NSSize) -> NSPoint {
        NSPoint(x: x, y: mainHeight - y - size.height)
    }

    private func point(at x: Double, _ y: Double) {
        guard let main = NSScreen.screens.first else { return }
        let size = Self.cursorSize
        let to = NSRect(origin: Self.panelOrigin(x: x, y: y, mainHeight: main.frame.height, size: size), size: size)
        if let cursor, cursor.isVisible {
            let still = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
            NSAnimationContext.runAnimationGroup { c in
                c.duration = still ? 0 : 0.28
                cursor.animator().setFrame(to, display: true)
            }
        } else {
            let p = cursor ?? panel(AgentPointer(overlay: self), clickThrough: true)
            cursor = p
            p.setFrame(to, display: true)
            p.orderFrontRegardless()
        }
    }

    private func refreshBar() {
        guard let engine else { return }
        guard step != nil || outside.ask != nil || engine.pendingAsk?.kind == "computer" else {
            bar?.orderOut(nil)
            return
        }
        let p = bar ?? panel(AppControlBar(overlay: self).environmentObject(engine), clickThrough: false)
        bar = p
        // The question makes it taller: size after SwiftUI has the new content.
        DispatchQueue.main.async {
            guard let view = p.contentView, let screen = NSScreen.main ?? NSScreen.screens.first else { return }
            view.layoutSubtreeIfNeeded()
            let size = view.fittingSize
            let area = screen.visibleFrame
            p.setFrame(NSRect(x: area.midX - size.width / 2, y: area.maxY - size.height - 10,
                              width: size.width, height: size.height), display: true)
            p.orderFrontRegardless()
        }
    }

    private func panel(_ content: some View, clickThrough: Bool) -> NSPanel {
        let p = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        p.level = .statusBar
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        p.backgroundColor = .clear
        p.isOpaque = false
        p.hasShadow = !clickThrough
        p.hidesOnDeactivate = false
        p.isReleasedWhenClosed = false
        p.ignoresMouseEvents = clickThrough
        p.contentView = FirstClickHost(rootView: AnyView(content.chorusAppearance()))
        return p
    }
}

/// Buttons in a window that is not active answer the first click.
private final class FirstClickHost: NSHostingView<AnyView> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

private struct AgentPointer: View {
    @ObservedObject var overlay: AppControlOverlay

    var body: some View {
        HStack(alignment: .top, spacing: 2) {
            Image(systemName: "cursorarrow")
                .font(.system(size: 20, weight: .bold))
                .foregroundStyle(Palette.accent)
                .shadow(color: .black.opacity(0.35), radius: 1.5, y: 1)
            Text(AppControlOverlay.label(overlay.step?.agent))
                .font(.system(size: 11, weight: .semibold)).foregroundStyle(.white).lineLimit(1)
                .padding(.horizontal, 7).padding(.vertical, 3)
                .background(Palette.accentButton, in: Capsule())
                .padding(.top, 14)
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .accessibilityHidden(true)
    }
}

private struct AppControlBar: View {
    @ObservedObject var overlay: AppControlOverlay
    @EnvironmentObject private var engine: Engine
    @ObservedObject private var outside = OutsideAgents.shared

    var body: some View {
        let own = engine.pendingAsk.flatMap { $0.kind == "computer" ? $0 : nil }
        let ask = outside.ask ?? own
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "cursorarrow.click").foregroundStyle(Palette.accent)
                Text(line(ask)).font(.system(size: 12.5, weight: .medium)).foregroundStyle(Palette.text).lineLimit(1)
                Spacer(minLength: 12)
                Button {
                    if outside.ask != nil || (own == nil && overlay.step?.outside == true) { outside.stop() } else { engine.cancel() }
                } label: {
                    HStack(spacing: 5) { Image(systemName: "stop.fill").font(.system(size: 9)); Text("หยุด") }
                }
                .buttonStyle(SecondaryButtonStyle())
                .help(outside.ask != nil || overlay.step?.outside == true ? "ถอนสิทธิ์ agent นอก Chorus ทันที" : "หยุดเทิร์นนี้ทันที")
            }
            if let ask {
                Text(ask.detail).font(Typo.small).foregroundStyle(Palette.text2)
                    .lineLimit(4).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button("อนุญาต") { answer(true) }.buttonStyle(PrimaryButtonStyle())
                    Button("ปฏิเสธ") { answer(false) }.buttonStyle(QuietButtonStyle())
                }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .frame(width: 440)
        .background(Palette.elevated, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.line2))
    }

    private func answer(_ yes: Bool) {
        if outside.ask != nil { outside.answer(yes) } else { engine.answerPermission(yes ? .once : .deny) }
    }

    private func line(_ ask: Engine.PermissionAsk?) -> String {
        if let ask { return "\(AppControlOverlay.label(ask.agent))\(outside.ask != nil ? " (นอก Chorus)" : "") ขอใช้แอปในเครื่อง" }
        guard let s = overlay.step else { return "" }
        if overlay.resting { return "\(AppControlOverlay.label(s.agent)) ยังใช้ \(s.app ?? "แอป") ได้อยู่" }
        return "\(AppControlOverlay.label(s.agent)) กำลังทำงานใน \(s.app ?? "แอป") · \(s.what ?? "")"
    }
}
