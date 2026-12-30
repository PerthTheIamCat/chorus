import CoreImage.CIFilterBuiltins
import SwiftUI

/// Settings › มือถือ: the switch, the QR code a phone scans to pair, and the
/// phones already paired.
struct RemotePairingView: View {
    @ObservedObject private var phones = Phones.shared
    @State private var link: String?
    @State private var qr: NSImage?
    @State private var copied = false
    @State private var removing: Phones.Device?

    var body: some View {
        Group {
            SettingsGroup(title: "การเชื่อมต่อ",
                          footer: "มือถือเป็นหน้าต่างของ Mac เครื่องนี้ agent ทำงานบน Mac เสมอ ต้องเปิด Chorus ไว้และ Mac ต้องไม่หลับ") {
                SettingsRow(title: "ให้มือถือเชื่อมต่อ", detail: "เฉพาะเครื่องที่จับคู่แล้ว และต่อ Wi-Fi เดียวกับ Mac ข้อมูลเข้ารหัส") {
                    Toggle("ให้มือถือเชื่อมต่อ", isOn: Binding(get: { phones.on }, set: { turn($0) }))
                        .labelsHidden().toggleStyle(.switch)
                }
                if let p = phones.problem {
                    Label(p, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.orange)
                }
                if phones.on && !phones.reachable && phones.problem == nil {
                    Label("Mac ยังไม่ได้ต่อ Wi-Fi หรือสาย LAN", systemImage: "wifi.slash").font(.caption).foregroundStyle(.orange)
                }
            }
            if phones.on {
                SettingsGroup(title: "จับคู่เครื่องใหม่") { pairing }
            }
            if phones.on || !phones.devices.isEmpty {
                SettingsGroup(title: "เครื่องที่จับคู่แล้ว") {
                    if phones.devices.isEmpty { SettingsRow(title: "ยังไม่มี") { EmptyView() } }
                    ForEach(phones.devices) { d in
                        SettingsRow(title: d.device_name, detail: "ใช้ล่าสุด \(Self.ago(d.last_seen_at))") {
                            Button("เลิกจับคู่") { removing = d }.controlSize(.small)
                        }
                    }
                }
            }
        }
        .task {
            // A phone pairs, or the network changes, while this page is open.
            while !Task.isCancelled {
                let before = phones.devices.count
                phones.refresh()
                if phones.devices.count > before { clear() }
                try? await Task.sleep(for: .seconds(2))
            }
        }
        .onDisappear(perform: clear)
        .confirmationDialog("เลิกจับคู่ \(removing?.device_name ?? "มือถือ")?",
                            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } })) {
            Button("เลิกจับคู่", role: .destructive) { if let d = removing { phones.remove(d) } }
        } message: {
            Text("เครื่องนี้จะดูหรือสั่งงานไม่ได้ทันที ถ้าจะใช้ใหม่ต้องจับคู่อีกครั้ง")
        }
    }

    @ViewBuilder private var pairing: some View {
        if let link, phones.reachable {
            HStack(spacing: 20) {
                if let qr {
                    Image(nsImage: qr).interpolation(.none).resizable().scaledToFit()
                        .padding(10).background(Color.white, in: RoundedRectangle(cornerRadius: 10))
                        .frame(width: 170, height: 170)
                        .accessibilityLabel("QR สำหรับจับคู่")
                }
                VStack(alignment: .leading, spacing: 8) {
                    Text("สแกนด้วยแอป Chorus บนมือถือ")
                    Text("ใช้ได้ 5 นาที และได้เครื่องเดียว").font(.caption).foregroundStyle(.secondary)
                    Button(copied ? "คัดลอกแล้ว" : "คัดลอกลิงก์แทนการสแกน") { copy(link) }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 6)
        } else {
            SettingsRow(title: "เปิดแอป Chorus บนมือถือ แล้วแตะชื่อ Mac เครื่องนี้",
                        detail: "มือถือต้องต่อ Wi-Fi เดียวกับ Mac จากนั้นกดอนุญาตบน Mac") { EmptyView() }
            SettingsRow(title: "หาไม่เจอ ใช้ QR แทน") {
                Button("สร้าง QR") { make() }.disabled(!phones.reachable)
            }
        }
    }

    private func turn(_ on: Bool) {
        phones.setOn(on)
        clear()
    }

    private func make() {
        link = phones.link()
        qr = link.flatMap(Self.generateQRCode)
    }

    private func clear() {
        link = nil
        qr = nil
    }

    private func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        copied = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { copied = false }
    }

    private static func ago(_ seconds: Double) -> String {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .short
        f.locale = Locale(identifier: "th")
        return f.localizedString(for: Date(timeIntervalSince1970: seconds), relativeTo: Date())
    }

    private static func generateQRCode(from string: String) -> NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.setValue(Data(string.utf8), forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")

        guard let ciImage = filter.outputImage else { return nil }

        // Scale up to crisp resolution
        let transform = CGAffineTransform(scaleX: 10, y: 10)
        let scaledCIImage = ciImage.transformed(by: transform)

        let rep = NSCIImageRep(ciImage: scaledCIImage)
        let nsImage = NSImage(size: rep.size)
        nsImage.addRepresentation(rep)
        return nsImage
    }
}
