import XCTest
@testable import Chorus

final class MetricsStripTests: XCTestCase {
    private var all: MetricsToggles {
        var t = MetricsToggles()
        t.tokPerS = true; t.ttft = true; t.cache = true; t.cost = true; t.context = true; t.limit = true
        return t
    }

    /// Out of the box: what is running out and what it costs, nothing else.
    func testOnlyCostAndQuotaShowByDefault() {
        let m = SessionMetrics(tok_per_s: 42.4, cache_hit_pct: 87.0, cost_usd: 0.25, context_pct: 80.0, limit_pct: 18.0, limit_window: "5h")
        XCTAssertEqual(MetricsChips.make(m, .init()).map(\.label), ["$0.25", "5h 18%"])
    }

    func testDecodesTheFFIShapeWithNulls() throws {
        let json = #"{"tok_per_s":42.4,"tok_per_s_estimated":true,"cache_hit_pct":null,"cost_usd":null,"context_pct":25.0,"limit_pct":46.0,"limit_window":"5h"}"#
        let m = try JSONDecoder().decode(SessionMetrics.self, from: Data(json.utf8))
        XCTAssertEqual(m.tok_per_s, 42.4)
        XCTAssertNil(m.cache_hit_pct)
        XCTAssertNil(m.cost_usd)
    }

    /// No number, no chip: nothing the provider did not report is drawn.
    func testMissingNumbersDrawNothing() {
        XCTAssertTrue(MetricsChips.make(nil, .init()).isEmpty)
        XCTAssertTrue(MetricsChips.make(SessionMetrics(), .init()).isEmpty)
    }

    func testEstimatesAreLabelledAndTogglesHideChips() {
        let m = SessionMetrics(tok_per_s: 42.4, tok_per_s_estimated: true, cache_hit_pct: 87.0,
                               cost_usd: 0.0125, context_pct: 80.0, limit_pct: 18.0, limit_window: "5h")
        let chips = MetricsChips.make(m, all)
        XCTAssertEqual(chips.map(\.label), ["≈42 tok/s", "cache 87%", "$0.01", "บริบท 80%", "5h 18%"])
        XCTAssertEqual(chips.map(\.warn), [false, false, false, true, false])
        var t = all
        t.tokPerS = false
        t.cost = false
        XCTAssertEqual(MetricsChips.make(m, t).map(\.label), ["cache 87%", "บริบท 80%", "5h 18%"])
    }

    func testCostRoundsByMagnitude() {
        let big = SessionMetrics(cost_usd: 3.456)
        XCTAssertEqual(MetricsChips.make(big, .init()).first?.label, "$3.46")
    }

    func testTtftAndSubscriptionDecodeAndDraw() throws {
        let json = #"{"tok_per_s":null,"tok_per_s_estimated":false,"ttft_ms":900,"cache_hit_pct":75.0,"cost_usd":null,"subscription":true,"context_pct":null,"limit_pct":30.0,"limit_window":"5h"}"#
        let m = try JSONDecoder().decode(SessionMetrics.self, from: Data(json.utf8))
        XCTAssertEqual(m.ttft_ms, 900)
        XCTAssertEqual(m.subscription, true)
        // A subscription: the limit chip, no price chip (Rust already dropped the cost).
        XCTAssertEqual(MetricsChips.make(m, all).map(\.label), ["รอ 0.9 วิ", "cache 75%", "5h 30%"])
        var t = all
        t.ttft = false
        XCTAssertEqual(MetricsChips.make(m, t).map(\.label), ["cache 75%", "5h 30%"])
    }

    func testCostFollowsTheChosenCurrency() {
        let m = SessionMetrics(cost_usd: 2.0)
        var t = all
        t.currency = "thb"
        t.thbRate = 36
        XCTAssertEqual(MetricsChips.make(m, t).first?.label, "฿72.00")
        t.thbRate = nil
        XCTAssertEqual(MetricsChips.make(m, t).first?.label, "$2.00")
    }
}
