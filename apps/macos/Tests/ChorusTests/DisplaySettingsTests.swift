import XCTest
@testable import Chorus

final class DisplaySettingsTests: XCTestCase {
    func testMoneyFollowsTheChosenCurrency() {
        XCTAssertNil(Money.rate(""))
        XCTAssertNil(Money.rate("0"))
        XCTAssertNil(Money.rate("abc"))
        XCTAssertEqual(Money.rate(" 36.5 "), 36.5)
        XCTAssertEqual(Money.format(usd: 2, currency: "usd", thbRate: 36), "$2.000")
        XCTAssertEqual(Money.format(usd: 2, currency: "thb", thbRate: 36), "฿72.0")
        // Baht without a rate cannot be shown: USD, never a made-up rate.
        XCTAssertEqual(Money.format(usd: 2, currency: "thb", thbRate: nil), "$2.000")
        // "auto" is the older behaviour: baht once a rate exists.
        XCTAssertEqual(Money.resolve("auto", thbRate: 36), "thb")
        XCTAssertEqual(Money.resolve("auto", thbRate: nil), "usd")
        XCTAssertEqual(Money.format(usd: 0.0125, currency: "usd", thbRate: nil, usdDecimals: 4), "$0.0125")
    }

    func testThemeMapsToSchemes() {
        XCTAssertNil(AppTheme.system.scheme)
        XCTAssertEqual(AppTheme.light.scheme, .light)
        XCTAssertEqual(AppTheme.dark.scheme, .dark)
    }

    /// Settings search finds a page by what is on it, not only by its title.
    func testSettingsSearchMatchesWhatIsOnThePage() {
        func hits(_ q: String) -> [SettingsSection] { SettingsSection.allCases.filter { $0.matches(q) } }
        XCTAssertEqual(hits("ธีม"), [.general])
        XCTAssertEqual(hits("Spotlight"), [.safety])
        XCTAssertEqual(hits(" ").count, SettingsSection.allCases.count)
        XCTAssertTrue(hits("zzzz").isEmpty)
        // Every page is reachable.
        XCTAssertEqual(Set(SettingsSection.shown), Set(SettingsSection.allCases))
    }

    /// Someone types the heading they saw: every one written in the pages must
    /// lead somewhere.
    func testEveryHeadingInSettingsCanBeSearched() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../Sources/Chorus").standardized
        var headings: [String] = []
        for file in ["Settings.swift", "AskingSettings.swift", "DisplaySettings.swift", "CatalogView.swift"] {
            let text = try String(contentsOf: sources.appendingPathComponent(file), encoding: .utf8)
            headings += text.matches(of: #/SettingsGroup\(title: "([^"\\]+)"/#).map { String($0.1) }
        }
        XCTAssertGreaterThan(headings.count, 20)
        let lost = headings.filter { h in !SettingsSection.shown.contains { $0.matches(h) } }
        XCTAssertEqual(lost, [])
    }
}
