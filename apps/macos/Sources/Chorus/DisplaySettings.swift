import AppKit
import SwiftUI

// Settings › การแสดงผล: how much of a turn is drawn, which numbers show, the
// currency, the theme and the accent colour. These are presentation choices
// only — every number they affect was computed in Rust (CLAUDE.md 2.3).

enum DisplayKey {
    static let currency = "chorus.display.currency" // "auto" | "usd" | "thb"
    static let theme = "chorus.display.theme"       // "system" | "light" | "dark"
}

enum AppTheme: String, CaseIterable, Identifiable {
    case system, light, dark
    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: "ตามระบบ"
        case .light: "สว่าง"
        case .dark: "มืด"
        }
    }

    /// nil = follow macOS.
    var scheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}

/// Money in the person's currency. USD is always the source; baht needs a
/// rate the person typed (Chorus never fetches one).
enum Money {
    /// The rate as a number, or nil when empty / not positive.
    static func rate(_ raw: String) -> Double? {
        guard let r = Double(raw.trimmingCharacters(in: .whitespaces)), r > 0 else { return nil }
        return r
    }

    /// "usd" or "thb". "auto" keeps the older behaviour: baht once a rate is set.
    static func resolve(_ currency: String, thbRate: Double?) -> String {
        switch currency {
        case "usd": return "usd"
        case "thb": return thbRate == nil ? "usd" : "thb"
        default: return thbRate == nil ? "usd" : "thb"
        }
    }

    static func format(usd: Double, currency: String, thbRate: Double?,
                       usdDecimals: Int = 3, thbDecimals: Int = 1) -> String {
        if resolve(currency, thbRate: thbRate) == "thb", let r = thbRate {
            return String(format: "฿%.\(thbDecimals)f", usd * r)
        }
        return String(format: "$%.\(usdDecimals)f", usd)
    }
}

/// Applies the chosen theme to the whole window.
struct AppearanceModifier: ViewModifier {
    @AppStorage(DisplayKey.theme) private var theme = AppTheme.system.rawValue

    func body(content: Content) -> some View {
        content.preferredColorScheme(AppTheme(rawValue: theme)?.scheme)
    }
}

extension View {
    func chorusAppearance() -> some View { modifier(AppearanceModifier()) }
}

/// Settings › ทั่วไป: how things look, and which numbers sit under the composer.
struct DisplaySettingsView: View {
    @AppStorage(DisplayKey.currency) private var currency = "auto"
    @AppStorage(DisplayKey.theme) private var theme = AppTheme.system.rawValue
    @AppStorage(SettingsKey.thbRate) private var thbRate = ""
    @AppStorage("chorus.thinkingOpen") private var thinkingOpen = false
    @AppStorage(MetricsKey.tokPerS) private var showTokPerS = MetricsToggles().tokPerS
    @AppStorage(MetricsKey.ttft) private var showTtft = MetricsToggles().ttft
    @AppStorage(MetricsKey.cache) private var showCache = MetricsToggles().cache
    @AppStorage(MetricsKey.cost) private var showCost = MetricsToggles().cost
    @AppStorage(MetricsKey.context) private var showContext = MetricsToggles().context
    @AppStorage(MetricsKey.limit) private var showLimit = MetricsToggles().limit

    private var rate: Double? { Money.rate(thbRate) }

    var body: some View {
        SettingsGroup(title: "หน้าตา") {
            SettingsRow(title: "ธีม") {
                Picker("ธีม", selection: $theme) {
                    ForEach(AppTheme.allCases) { Text($0.label).tag($0.rawValue) }
                }
                .pickerStyle(.segmented).labelsHidden().fixedSize()
            }
            toggle("กางความคิดของ agent ไว้เลย", "ปิดไว้ก็กดเปิดดูทีละอันได้", $thinkingOpen)
        }
        SettingsGroup(title: "ตัวเลขใต้ช่องพิมพ์", footer: "ตัวเลขที่ agent ไม่ได้รายงานจะไม่ขึ้น") {
            toggle("โควตาที่ใช้ไป", "อันที่ใกล้เต็มกว่า ระหว่าง 5 ชั่วโมงกับรายสัปดาห์", $showLimit)
            toggle("ค่าใช้จ่าย", "เฉพาะบัญชีที่จ่ายตามการใช้จริง", $showCost)
            toggle("ความยาวบทสนทนา", "ใช้ไปกี่ % ของที่ agent จำได้ในครั้งเดียว", $showContext)
            toggle("เวลารอคำแรก", nil, $showTtft)
            toggle("ความเร็วในการตอบ", "ประมาณจากข้อความที่ส่งออกมา (tok/s)", $showTokPerS)
            toggle("ส่วนที่ใช้ซ้ำได้ (cache)", nil, $showCache)
        }
        SettingsGroup(title: "สกุลเงิน") {
            SettingsRow(title: "แสดงราคาเป็น",
                        detail: currency == "thb" && rate == nil ? "ใส่อัตราก่อน ระหว่างนี้แสดงเป็น USD" : nil) {
                Picker("แสดงราคาเป็น", selection: Binding(get: { Money.resolve(currency, thbRate: rate) },
                                                          set: { currency = $0 })) {
                    Text("USD").tag("usd")
                    Text("บาท").tag("thb")
                }
                .pickerStyle(.segmented).labelsHidden().fixedSize()
            }
            SettingsRow(title: "อัตราบาท", detail: "ใส่เอง Chorus ไม่ดึงอัตราจากเน็ต") {
                HStack(spacing: 6) {
                    Text("1 USD =").foregroundStyle(.secondary)
                    TextField("อัตราบาทต่อ 1 USD", text: $thbRate, prompt: Text("ยังไม่ตั้ง"))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .multilineTextAlignment(.trailing)
                        .frame(width: 80)
                    Text("บาท").foregroundStyle(.secondary)
                }
            }
        }
    }

    private func toggle(_ title: String, _ detail: String?, _ on: Binding<Bool>) -> some View {
        SettingsRow(title: title, detail: detail) {
            Toggle(title, isOn: on).labelsHidden().toggleStyle(.switch)
        }
    }
}
