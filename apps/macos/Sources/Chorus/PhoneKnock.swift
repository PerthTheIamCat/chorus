import SwiftUI

/// "iPad wants to connect", over whatever is on screen: the person holds the
/// phone, and Chorus may be behind another window or have none open.
@MainActor
final class PhoneKnock {
    private var panel: NSPanel?
    private var shown: String?

    func show(_ knock: Phones.Knock?, answer: @escaping (Bool) -> Void) {
        guard knock?.id != shown else { return }
        shown = knock?.id
        panel?.orderOut(nil)
        panel = nil
        guard let knock, let screen = NSScreen.main ?? NSScreen.screens.first else { return }
        let view = FirstClickHost(rootView: AnyView(PhoneKnockCard(knock: knock, answer: answer).chorusAppearance()))
        let size = view.fittingSize
        let area = screen.visibleFrame
        let p = NSPanel(contentRect: NSRect(x: area.midX - size.width / 2, y: area.maxY - size.height - 60, width: size.width, height: size.height),
                        styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.level = .statusBar
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        p.backgroundColor = .clear
        p.isOpaque = false
        p.hasShadow = true
        p.hidesOnDeactivate = false
        p.isReleasedWhenClosed = false
        p.contentView = view
        p.orderFrontRegardless()
        panel = p
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested,
                             userInfo: [.announcement: "\(knock.name) ขอเชื่อมกับ Mac เครื่องนี้", .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }
}

private struct PhoneKnockCard: View {
    let knock: Phones.Knock
    let answer: (Bool) -> Void

    var body: some View {
        VStack(spacing: 14) {
            Image(systemName: "ipad.and.iphone").font(.system(size: 30)).foregroundStyle(Palette.accent).accessibilityHidden(true)
            // The phone chose this name: shown as text, never as markup.
            Text(verbatim: "“\(knock.name)” ขอเชื่อมกับ Mac เครื่องนี้")
                .font(.headline).multilineTextAlignment(.center).lineLimit(2)
            Text(verbatim: "\(knock.code.prefix(3)) \(knock.code.suffix(3))")
                .font(.system(size: 34, weight: .semibold, design: .rounded)).monospacedDigit()
                .accessibilityLabel(knock.code.map(String.init).joined(separator: " "))
            Text("อนุญาตเมื่อเป็นเครื่องของคุณและเลขตรงกันเท่านั้น เครื่องนี้จะอ่านแชตและสั่ง agent ได้")
                .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 10) {
                Button { answer(false) } label: { Text("ไม่อนุญาต").frame(maxWidth: .infinity) }
                Button { answer(true) } label: { Text("อนุญาต").frame(maxWidth: .infinity) }
                    .buttonStyle(.borderedProminent).tint(Palette.accent)
            }
            .controlSize(.large)
        }
        .padding(22).frame(width: 340)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18))
        .overlay(RoundedRectangle(cornerRadius: 18).strokeBorder(.separator))
    }
}
