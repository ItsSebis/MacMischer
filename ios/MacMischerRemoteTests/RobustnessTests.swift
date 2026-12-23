import Network
import XCTest
@testable import MacMischerRemote

final class BackoffTests: XCTestCase {
    func testDoublesUpToFourSecondsAndResets() {
        var b = Backoff()
        XCTAssertEqual((0 ..< 6).map { _ in b.next() }, [0.5, 1, 2, 4, 4, 4])
        b.reset()
        XCTAssertEqual(b.next(), 0.5)
    }
}

final class SubnetTests: XCTestCase {
    func testSmallNetworksAreScannedWhole() {
        let n = IPv4Net("10.5.7.11", "255.255.255.0")!
        let (hosts, narrowed) = n.hosts()
        XCTAssertFalse(narrowed)
        XCTAssertEqual(hosts.count, 254)
        XCTAssertEqual(IPv4Net.text(hosts.first!), "10.5.7.1")
        XCTAssertEqual(IPv4Net.text(hosts.last!), "10.5.7.254")
        XCTAssertTrue(hosts.contains(n.address), "our own address too: in the Simulator that is the Mac")
        XCTAssertEqual(n.scannedRange, "10.5.7.0/24")

        let small = IPv4Net("192.168.1.70", "255.255.255.192")!
        XCTAssertEqual(small.hosts().hosts.count, 62)
        XCTAssertEqual(small.scannedRange, "192.168.1.64/26")
    }

    func testLargeNetworksScanOnlyOurOwn24() {
        for mask in ["255.255.252.0", "255.255.0.0"] {
            let n = IPv4Net("172.16.9.40", mask)!
            let (hosts, narrowed) = n.hosts()
            XCTAssertTrue(narrowed, mask)
            XCTAssertEqual(hosts.count, 254, mask)
            XCTAssertEqual(n.scannedRange, "172.16.9.0/24", mask)
        }
    }

    func testDegenerateAndBadInput() {
        XCTAssertEqual(IPv4Net("10.0.0.1", "255.255.255.254")!.hosts().hosts, [])
        XCTAssertNil(IPv4Net("10.0.0", "255.255.255.0"))
        XCTAssertNil(IPv4Net("10.0.0.300", "255.255.255.0"))
    }

    func testApiInfoBecomesAServer() {
        let json = #"{"app":"macmischer","id":"0000mockmixer000","mixer":"MOCK-XR18","name":"MacMischer mock","pin":false,"v":1}"#
        let s = SubnetScanner.server(from: Data(json.utf8), host: "10.5.7.11", port: 8019)
        XCTAssertEqual(s?.id, "0000mockmixer000")
        XCTAssertEqual(s?.name, "MacMischer mock")
        XCTAssertEqual(s?.mixer, "MOCK-XR18")
        XCTAssertEqual(s?.pin, false)
        XCTAssertEqual(s?.endpoint, .hostPort(host: "10.5.7.11", port: 8019))
        XCTAssertNil(SubnetScanner.server(from: Data(#"{"app":"other","id":"x","name":"n","mixer":"","pin":false}"#.utf8), host: "1.2.3.4", port: 1))
        XCTAssertNil(SubnetScanner.server(from: Data("<html>".utf8), host: "1.2.3.4", port: 1))
    }
}

final class KnownServersTests: XCTestCase {
    func testRememberMovesToFrontKeepsPageAndSurvivesASave() throws {
        let d = try XCTUnwrap(UserDefaults(suiteName: "test-\(UUID().uuidString)"))
        var k = KnownServers()
        k.remember(id: "a", name: "Studio", host: "10.0.0.5", port: 8018)
        k.setLastPage(2, for: "a")
        k.remember(id: "b", name: "Church", host: "192.168.1.9", port: 8018)
        k.remember(id: "a", name: "Studio", host: "172.20.1.4", port: 8018) // the Mac moved networks
        XCTAssertEqual(k.all.map(\.id), ["a", "b"])
        XCTAssertEqual(k.lastUsed?.host, "172.20.1.4")
        XCTAssertEqual(k.lastUsed?.lastPage, 2, "the last page survives a new address")
        k.save(to: d)
        XCTAssertEqual(KnownServers.load(from: d), k)
        k.forget("a")
        XCTAssertEqual(k.all.map(\.id), ["b"])
    }

    func testKeepsTheTenMostRecent() {
        var k = KnownServers()
        for i in 0 ..< 12 { k.remember(id: "\(i)", name: "\(i)", host: "10.0.0.\(i)", port: 8018) }
        XCTAssertEqual(k.all.count, 10)
        XCTAssertEqual(k.all.first?.id, "11")
        XCTAssertFalse(k.all.contains { $0.id == "0" })
    }

    func testListOrderKnownFirstThenByName() {
        let bonjour = [svc("Zeta", id: "z"), svc("Alpha", id: "a")]
        let scanned = [Server(id: "a", name: "Alpha", mixer: "", pin: false, endpoint: .hostPort(host: "10.0.0.2", port: 8018)),
                       Server(id: "m", name: "Mid", mixer: "", pin: false, endpoint: .hostPort(host: "10.0.0.3", port: 8018))]
        var k = KnownServers()
        k.remember(id: "gone", name: "Old Mac", host: "10.9.9.9", port: 8018)
        k.remember(id: "z", name: "Zeta", host: "10.0.0.1", port: 8018)
        let list = ServerList.merge(bonjour: bonjour, scanned: scanned, known: k.all)
        XCTAssertEqual(list.map(\.id), ["z", "gone", "a", "m"])
        XCTAssertEqual(list.map(\.online), [true, false, true, true])
        XCTAssertEqual(list.map(\.known), [true, true, false, false])
        XCTAssertEqual(list[0].server.endpoint, bonjour[0].endpoint, "online: the live endpoint, not the remembered one")
        XCTAssertEqual(list[2].server.endpoint, bonjour[1].endpoint, "Bonjour wins over the scan")
    }

    private func svc(_ name: String, id: String) -> Server {
        Server(name: name, txt: ["id": id], endpoint: .service(name: name, type: "_macmischer._tcp", domain: "local.", interface: nil))
    }
}

@MainActor
final class ReconnectTests: XCTestCase {
    private var model: AppModel!
    private var links: [Server] = []
    private var sent: [ClientMessage] = []
    private let s = Server(name: "Studio", txt: ["id": "studio-\(UUID().uuidString)"],
                           endpoint: .service(name: "Studio", type: "_macmischer._tcp", domain: "local.", interface: nil))

    override func setUp() async throws {
        model = AppModel(defaults: UserDefaults(suiteName: "test-\(UUID().uuidString)")!)
        links = []
        sent = []
        model.linkHook = { [unowned self] in links.append($0) }
        model.sendHook = { [unowned self] in sent.append($0) }
    }

    /// Connect, get pages, open page 0 with one strip.
    private func connectAndOpen() {
        model.connect(s)
        model.linkedAddress = ("10.0.0.5", 8018)
        model.handle(.hello(Hello(name: "XR18", pin: false, v: 1, id: s.id)), from: s)
        model.handle(.pages([PageInfo(name: "Band"), PageInfo(name: "Monitor")]), from: s)
        model.open(page: 1)
        model.handle(.page(Page(index: 1, name: "Monitor", bus: nil, max: 1, meters: false,
                                strips: [StripInfo(id: "1", name: "Kick", color: "#e84a4a", stereo: false)])), from: s)
        model.handle(.state(PageState(connected: true, strips: ["1": StripState(value: 0.5, db: "-10.0", muted: false)])), from: s)
        model.handle(.meters(["1": -12]), from: s)
        sent = []
    }

    func testALostLinkKeepsThePageRetriesAndReopensIt() async throws {
        connectAndOpen()
        XCTAssertEqual(links.count, 1)
        XCTAssertTrue(model.controlsEnabled)
        model.beginDrag("1")

        model.handle(.closed("MacMischer stopped answering."), from: s)
        XCTAssertTrue(model.reconnecting)
        XCTAssertEqual(model.phase, .connected(s), "stays on the page")
        XCTAssertNotNil(model.page, "the last page stays on screen")
        XCTAssertFalse(model.controlsEnabled, "dimmed while reconnecting")
        XCTAssertTrue(model.dragging.isEmpty, "a finger on a dead link reaches nothing")
        XCTAssertTrue(model.meters.isEmpty, "no frozen meters")
        XCTAssertNil(model.message, "no alert for a drop")

        try await Task.sleep(for: .seconds(0.8)) // first backoff step is 0.5 s
        XCTAssertEqual(links.count, 2, "retried")

        model.handle(.closed("refused"), from: s) // still away: next step is 1 s
        try await Task.sleep(for: .seconds(0.7))
        XCTAssertEqual(links.count, 2, "backing off")
        try await Task.sleep(for: .seconds(0.6))
        XCTAssertEqual(links.count, 3)

        model.handle(.hello(Hello(name: "XR18", pin: false, v: 1, id: s.id)), from: s)
        model.handle(.pages([PageInfo(name: "Band"), PageInfo(name: "Monitor")]), from: s)
        XCTAssertFalse(model.reconnecting)
        XCTAssertEqual(sent, [.open(page: 1)], "the page that was open is reopened")
    }

    func testTheFirstAttemptFailingIsReported() {
        model.connect(s)
        model.handle(.closed("Connection refused"), from: s)
        XCTAssertEqual(model.phase, .idle)
        XCTAssertFalse(model.reconnecting)
        XCTAssertEqual(model.message, "Cannot reach Studio: Connection refused")
    }

    func testDisconnectStopsRetrying() async throws {
        connectAndOpen()
        model.handle(.closed(nil), from: s)
        model.disconnect()
        try await Task.sleep(for: .seconds(0.8))
        XCTAssertEqual(links.count, 1)
        XCTAssertEqual(model.phase, .idle)
        XCTAssertFalse(model.reconnecting)
    }

    func testBackgroundLetsGoAndForegroundReconnectsAtOnce() async throws {
        connectAndOpen()
        model.scene(active: false)
        XCTAssertTrue(model.reconnecting)
        try await Task.sleep(for: .seconds(0.8))
        XCTAssertEqual(links.count, 1, "no retries in the background")
        model.scene(active: true)
        XCTAssertEqual(links.count, 2, "straight away on return")
    }

    private func monitorPage(_ index: Int, strip: String) -> Page {
        Page(index: index, name: "P\(index)", bus: nil, max: 1, meters: false,
             strips: [StripInfo(id: strip, name: strip, color: "#e84a4a", stereo: false)])
    }

    private func state(_ strip: String, _ value: Double) -> PageState {
        PageState(connected: true, strips: [strip: StripState(value: value, db: "-10.0", muted: false)])
    }

    /// Back to the list, then quickly into another page: SwiftUI reports the old page's
    /// disappearance only after the new one appeared.
    func testALateDisappearDoesNotCloseTheNewPage() {
        connectAndOpen()                       // page 1 open
        model.open(page: 0)                    // new page appears first
        model.leavePage(1)                     // then the old one's onDisappear
        XCTAssertEqual(sent, [.open(page: 0)])
        model.handle(.page(monitorPage(0, strip: "5")), from: s)
        model.handle(.state(state("5", 0.3)), from: s)
        XCTAssertEqual(model.page?.index, 0, "the new page stays open")
        XCTAssertEqual(model.pageState?.strips["5"]?.value, 0.3)
        XCTAssertEqual(model.startPage, 0, "and is the one to come back to")
    }

    /// Messages for the previous page still on the way must not land in the new one.
    func testStateOfThePreviousPageIsDropped() {
        connectAndOpen()                       // page 1, strip "1"
        model.leavePage(1)
        model.open(page: 0)
        model.handle(.state(state("1", 0.9)), from: s)   // page 1's, sent before our open arrived
        model.handle(.meters(["1": -3]), from: s)
        XCTAssertNil(model.pageState, "not shown on the new page")
        XCTAssertTrue(model.meters.isEmpty)
        model.handle(.page(monitorPage(1, strip: "1")), from: s)  // a stale page message too
        XCTAssertNil(model.page)
        model.handle(.page(monitorPage(0, strip: "5")), from: s)
        model.handle(.state(state("5", 0.3)), from: s)
        XCTAssertEqual(model.page?.index, 0)
        XCTAssertEqual(model.pageState?.strips["5"]?.value, 0.3)
    }

    /// After going back to the list the server keeps sending the old page's state; it is ignored.
    func testNothingComesBackAfterLeaving() {
        connectAndOpen()
        model.leavePage(1)
        model.handle(.state(state("1", 0.9)), from: s)
        model.handle(.meters(["1": -3]), from: s)
        XCTAssertNil(model.pageState)
        XCTAssertTrue(model.meters.isEmpty)
    }

    /// onAppear can fire again for the page already shown (e.g. after closing a sheet).
    func testReopeningTheOpenPageKeepsIt() {
        connectAndOpen()
        model.open(page: 1)
        XCTAssertTrue(sent.isEmpty, "no second open")
        XCTAssertNotNil(model.pageState, "nothing cleared")
    }

    func testRemembersTheServerAndItsLastPage() {
        connectAndOpen()
        let k = model.known.find(s.id)
        XCTAssertEqual(k?.host, "10.0.0.5")
        XCTAssertEqual(k?.lastPage, 1)
        XCTAssertEqual(model.startPage, 1, "next time: straight to the page left open")
        model.leavePage(1)
        XCTAssertNil(model.known.find(s.id)?.lastPage, "went back to the list on purpose")
        XCTAssertNil(model.startPage)
    }

    func testWithAutoConnectOffThereIsNoJumpToTheLastPage() throws {
        let d = try XCTUnwrap(UserDefaults(suiteName: "test-\(UUID().uuidString)"))
        model = AppModel(defaults: d)
        model.linkHook = { [unowned self] in links.append($0) }
        model.sendHook = { [unowned self] in sent.append($0) }
        XCTAssertTrue(d.bool(forKey: Preference.autoConnect), "on by default")
        connectAndOpen()
        XCTAssertEqual(model.startPage, 1)
        d.set(false, forKey: Preference.autoConnect)
        XCTAssertNil(model.startPage)
    }

    func testForgetAllClearsServers() {
        connectAndOpen()
        XCTAssertFalse(model.known.all.isEmpty)
        model.forgetAll()
        XCTAssertTrue(model.known.all.isEmpty)
        XCTAssertNil(PinStore.get(s.id))
    }

    func testAVanishedBonjourServiceIsTriedAtItsLastAddress() {
        connectAndOpen()
        XCTAssertEqual(model.endpoint(for: s), .hostPort(host: "10.0.0.5", port: 8018))
    }

    func testAChangedPinDuringReconnectAsksForIt() {
        connectAndOpen()
        model.handle(.closed(nil), from: s)
        model.handle(.hello(Hello(name: "XR18", pin: true, v: 1, id: s.id)), from: s)
        XCTAssertEqual(model.phase, .needsPin(s, wrong: false))
        XCTAssertFalse(model.reconnecting)
    }
}
