import Network
import XCTest
@testable import MacMischerRemote

final class FaderLawTests: XCTestCase {
    func testMatchesTheRustLaw() {
        XCTAssertEqual(FaderLaw.db(0.75), 0, accuracy: 1e-9)
        XCTAssertEqual(FaderLaw.db(1), 10, accuracy: 1e-9)
        XCTAssertEqual(FaderLaw.db(0.5), -10, accuracy: 1e-9)
        XCTAssertEqual(FaderLaw.db(0.25), -30, accuracy: 1e-9)
        XCTAssertEqual(FaderLaw.db(0.0625), -60, accuracy: 1e-9)
        XCTAssertEqual(FaderLaw.db(0), -.infinity)
        XCTAssertEqual(FaderLaw.db(FaderLaw.unity), 0, accuracy: 0.03, "767/1023 is the mixer's 0 dB step")
    }

    func testLabelsLikeTheWebPage() {
        XCTAssertEqual(FaderLaw.label(0), "-∞")
        XCTAssertEqual(FaderLaw.label(1), "+10.0")
        XCTAssertEqual(FaderLaw.label(0.5), "-10.0")
        XCTAssertEqual(FaderLaw.label(server: "-inf"), "-∞")
        XCTAssertEqual(FaderLaw.label(server: "3.0"), "+3.0")
        XCTAssertEqual(FaderLaw.label(server: "0.0"), "0.0")
        XCTAssertEqual(FaderLaw.label(server: "-12.5"), "-12.5")
    }
}

final class ThrottleTests: XCTestCase {
    func testFirstGoesOutThenLatestAfterTheInterval() {
        var t = Throttle()
        let t0 = Date(timeIntervalSince1970: 1000)
        XCTAssertEqual(t.offer(0.1, now: t0), 0.1)
        XCTAssertNil(t.offer(0.2, now: t0.addingTimeInterval(0.01)))
        XCTAssertNil(t.offer(0.3, now: t0.addingTimeInterval(0.02)))
        XCTAssertEqual(t.wait(now: t0.addingTimeInterval(0.02)), 1.0 / 30 - 0.02, accuracy: 1e-6) // Date is a Double: ~1e-7 s resolution here
        XCTAssertEqual(t.flush(now: t0.addingTimeInterval(0.034)), 0.3, "only the latest")
        XCTAssertNil(t.flush(now: t0.addingTimeInterval(0.05)))
        XCTAssertEqual(t.offer(0.4, now: t0.addingTimeInterval(0.1)), 0.4)
    }
}

final class MeterTests: XCTestCase {
    func testScaleColoursAndPeakHold() {
        XCTAssertEqual(PeakHold.fraction(-60), 0)
        XCTAssertEqual(PeakHold.fraction(-30), 0.5)
        XCTAssertEqual(PeakHold.fraction(6), 1)
        XCTAssertEqual(MeterLevel(db: -20), .normal)
        XCTAssertEqual(MeterLevel(db: -10), .high)
        XCTAssertEqual(MeterLevel(db: -2), .clip)

        var p = PeakHold()
        let t0 = Date(timeIntervalSince1970: 1000)
        p.feed(-6, now: t0)
        p.feed(-30, now: t0.addingTimeInterval(0.5))
        XCTAssertEqual(p.shown(now: t0.addingTimeInterval(0.5)), 0.9, accuracy: 1e-9, "held")
        XCTAssertEqual(p.shown(now: t0.addingTimeInterval(1.2)), 0, "expired")
        p.feed(-30, now: t0.addingTimeInterval(1.2))
        XCTAssertEqual(p.shown(now: t0.addingTimeInterval(1.2)), 0.5, accuracy: 1e-9, "a lower level takes over after the hold")
    }

    func testGlideRisesOverOneUpdateAndFallsSteadily() {
        let t0 = Date(timeIntervalSince1970: 1000)
        func at(_ s: Double) -> Date { t0.addingTimeInterval(s) }
        var g = MeterGlide()
        g.feed(-20, now: t0)                                   // from the floor (-90)
        XCTAssertEqual(g.value(at: t0), -90, accuracy: 1e-3, "no jump")
        XCTAssertEqual(g.value(at: at(0.05)), -55, accuracy: 1e-3, "halfway after half the attack")
        XCTAssertEqual(g.value(at: at(0.1)), -20, accuracy: 1e-3, "there after one update interval")
        XCTAssertEqual(g.value(at: at(0.3)), -20, accuracy: 1e-3, "and stays")

        g.feed(-40, now: at(0.3))                              // falls at 36 dB/s
        XCTAssertEqual(g.value(at: at(0.4)), -23.6, accuracy: 1e-3)
        XCTAssertEqual(g.value(at: at(1.0)), -40, accuracy: 1e-3, "stops at the new value")

        g.feed(-60, now: at(1.0))
        g.feed(-10, now: at(1.1))                              // rises again from mid-fall (-43.6)
        XCTAssertEqual(g.value(at: at(1.1)), -43.6, accuracy: 1e-3, "continues from where the bar is")
        XCTAssertEqual(g.value(at: at(1.2)), -10, accuracy: 1e-3)
    }

    @MainActor
    func testMetersFeedTheGlidesAndClearWithThePage() {
        let model = AppModel()
        model.feedMeters(["1": -12], now: Date(timeIntervalSince1970: 1000))
        XCTAssertEqual(model.glides["1"]?.value(at: Date(timeIntervalSince1970: 1001)) ?? 0, -12, accuracy: 1e-6)
        model.closePage()
        XCTAssertTrue(model.glides.isEmpty)
    }
}

@MainActor
final class StripControlTests: XCTestCase {
    private var model: AppModel!
    private var sent: [ClientMessage] = []

    override func setUp() async throws {
        model = AppModel()
        sent = []
        model.sendHook = { [unowned self] in sent.append($0) }
        let ep = NWEndpoint.service(name: "T", type: "_macmischer._tcp", domain: "local.", interface: nil)
        let s = Server(name: "T", txt: ["id": "t"], endpoint: ep)
        model.handle(.pages([PageInfo(name: "P")]), from: s)
        model.open(page: 0)
        model.handle(.page(Page(index: 0, name: "P", bus: nil, max: 0.85, meters: true,
                                strips: [StripInfo(id: "1", name: "Kick", color: "#e84a4a", stereo: false)])), from: s)
        model.handle(.state(state(0.5, muted: false)), from: s)
        sent = []
    }

    private func state(_ v: Double, muted: Bool) -> PageState {
        PageState(connected: true, strips: ["1": StripState(value: v, db: "-10.0", muted: muted)])
    }

    private var server: Server {
        Server(name: "T", txt: ["id": "t"], endpoint: .service(name: "T", type: "_macmischer._tcp", domain: "local.", interface: nil))
    }

    func testDragIsCappedThrottledAndIgnoresTheServerMeanwhile() {
        let t0 = Date(timeIntervalSince1970: 1000)
        model.beginDrag("1")
        model.drag("1", to: 0.6, now: t0)
        model.drag("1", to: 0.95, now: t0.addingTimeInterval(0.01)) // above the 0.85 cap, and too soon
        XCTAssertEqual(sent, [.level(strip: "1", value: 0.6)])
        XCTAssertEqual(model.level(of: "1"), 0.85, "clamped to the cap")
        XCTAssertEqual(model.dbLabel(of: "1"), FaderLaw.label(0.85))
        model.handle(.state(state(0.2, muted: false)), from: server)
        XCTAssertEqual(model.level(of: "1"), 0.85, "a touched fader is never overwritten")
        model.endDrag("1", now: t0.addingTimeInterval(0.02))
        XCTAssertEqual(sent.last, .level(strip: "1", value: 0.85), "the final value always goes out")
    }

    func testAfterReleaseTheLocalValueHoldsUntilConfirmedOrExpired() {
        let t0 = Date.now
        model.beginDrag("1")
        model.drag("1", to: 0.7, now: t0)
        model.endDrag("1", now: t0)
        model.handle(.state(state(0.5, muted: false)), from: server) // stale
        XCTAssertEqual(model.level(of: "1", now: t0.addingTimeInterval(0.1)), 0.7, "no jump back")
        XCTAssertEqual(model.level(of: "1", now: t0.addingTimeInterval(1.5)), 0.5, "the server wins after the hold")
        model.beginDrag("1")
        model.drag("1", to: 0.4, now: t0.addingTimeInterval(2))
        model.endDrag("1", now: t0.addingTimeInterval(2))
        model.handle(.state(state(0.4003, muted: false)), from: server)
        XCTAssertNil(model.settling["1"], "confirmed (within quantisation): hold released")
    }

    func testDoubleTapGoesToUnityOrTheCap() {
        model.resetLevel("1")
        XCTAssertEqual(sent, [.level(strip: "1", value: FaderLaw.unity)], "cap 0.85 is above unity")
        model.handle(.page(Page(index: 0, name: "P", bus: nil, max: 0.6, meters: true, strips: [])), from: server)
        model.resetLevel("1")
        XCTAssertEqual(sent.last, .level(strip: "1", value: 0.6), "cap below unity")
    }

    func testMuteIsOptimisticAndAbsolute() {
        model.toggleMute("1")
        XCTAssertEqual(sent, [.mute(strip: "1", muted: true)])
        XCTAssertTrue(model.muted("1"))
        model.handle(.state(state(0.5, muted: false)), from: server) // stale
        XCTAssertTrue(model.muted("1"), "kept until the server agrees")
        model.handle(.state(state(0.5, muted: true)), from: server)
        XCTAssertNil(model.muteOverride["1"])
        model.toggleMute("1")
        XCTAssertEqual(sent.last, .mute(strip: "1", muted: false))
    }

    func testDisconnectedStateDisablesControlsAndMetersFeedPeaks() {
        XCTAssertTrue(model.controlsEnabled)
        model.handle(.state(PageState(connected: false, strips: [:])), from: server)
        XCTAssertFalse(model.controlsEnabled)
        model.handle(.meters(["1": -6]), from: server)
        XCTAssertEqual(model.meters["1"], -6)
        XCTAssertEqual(model.peak(of: "1"), 0.9, accuracy: 1e-9)
    }
}
