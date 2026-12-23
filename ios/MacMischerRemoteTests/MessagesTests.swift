import Network
import XCTest
@testable import MacMischerRemote

/// Fixtures are the examples from docs/REMOTE.md (plus what the server really sends).
final class MessagesTests: XCTestCase {
    func testHelloWithAndWithoutIdentity() throws {
        XCTAssertEqual(
            try ServerMessage.decode(#"{"t":"hello","name":"SEBIS-XR18","pin":true,"v":1,"id":"7f3c"}"#),
            .hello(Hello(name: "SEBIS-XR18", pin: true, v: 1, id: "7f3c"))
        )
        XCTAssertEqual(
            try ServerMessage.decode(#"{"t":"hello","name":"","pin":false}"#),
            .hello(Hello(name: "", pin: false, v: nil, id: nil)),
            "servers older than I0 send no v/id"
        )
    }

    func testAuthPagesErrorAndUnknown() throws {
        XCTAssertEqual(try ServerMessage.decode(#"{"t":"auth","ok":false}"#), .auth(ok: false))
        XCTAssertEqual(
            try ServerMessage.decode(#"{"t":"pages","pages":[{"name":"Drums monitor"},{"name":"TV"}]}"#),
            .pages([PageInfo(name: "Drums monitor"), PageInfo(name: "TV")])
        )
        XCTAssertEqual(try ServerMessage.decode(#"{"t":"error","msg":"PIN required"}"#), .error("PIN required"))
        XCTAssertEqual(try ServerMessage.decode(#"{"t":"future","x":1}"#), .unknown("future"))
        XCTAssertThrowsError(try ServerMessage.decode("not json"))
    }

    func testPageWithAndWithoutBus() throws {
        let json = ##"{"t":"page","index":0,"name":"Drums monitor","bus":"Bus 2","max":0.85,"meters":true,"strips":[{"id":"1","name":"Kick","color":"#e84a4a","stereo":false}]}"##
        guard case .page(let p) = try ServerMessage.decode(json) else { return XCTFail("not a page") }
        XCTAssertEqual(p.bus, "Bus 2")
        XCTAssertEqual(p.max, 0.85)
        XCTAssertEqual(p.strips, [StripInfo(id: "1", name: "Kick", color: "#e84a4a", stereo: false)])
        let noBus = #"{"t":"page","index":1,"name":"TV","bus":null,"max":1.0,"meters":false,"strips":[]}"#
        guard case .page(let q) = try ServerMessage.decode(noBus) else { return XCTFail("not a page") }
        XCTAssertNil(q.bus)
    }

    func testStateAndMeters() throws {
        let st = #"{"t":"state","connected":true,"strips":{"1":{"value":0.75,"db":"0.0","muted":false}}}"#
        XCTAssertEqual(
            try ServerMessage.decode(st),
            .state(PageState(connected: true, strips: ["1": StripState(value: 0.75, db: "0.0", muted: false)]))
        )
        XCTAssertEqual(
            try ServerMessage.decode(#"{"t":"meters","m":{"1":-23.5,"3:R":-40.1}}"#),
            .meters(["1": -23.5, "3:R": -40.1])
        )
    }

    func testClientMessagesAreAbsolute() {
        XCTAssertEqual(ClientMessage.auth(pin: "1234").json, #"{"pin":"1234","t":"auth"}"#)
        XCTAssertEqual(ClientMessage.open(page: 2).json, #"{"page":2,"t":"open"}"#)
        XCTAssertEqual(ClientMessage.mute(strip: "3", muted: true).json, #"{"muted":true,"strip":"3","t":"mute"}"#)
        XCTAssertTrue(ClientMessage.level(strip: "1", value: 0.5).json.contains(#""value":0.5"#))
    }

    func testWebSocketURL() {
        XCTAssertEqual(RemoteClient.url(host: "10.5.5.20", port: 8018)?.absoluteString, "ws://10.5.5.20:8018/ws")
        XCTAssertEqual(RemoteClient.url(host: "fe80::1", port: 8018)?.absoluteString, "ws://[fe80::1]:8018/ws")
    }

    func testHostTextHasNoInterface() {
        let v4 = IPv4Address("10.5.7.11%lo0") ?? IPv4Address("10.5.7.11")!
        XCTAssertEqual(Resolver.text(.ipv4(v4)), "10.5.7.11")
        XCTAssertEqual(Resolver.text(.ipv6(IPv6Address("fe80::1%en0")!)), "fe80::1")
        XCTAssertEqual(Resolver.text(.name("mac.local", nil)), "mac.local")
    }

    func testServerFromTXT() {
        let ep = NWEndpoint.service(name: "Sebis MacBook", type: "_macmischer._tcp", domain: "local.", interface: nil)
        let s = Server(endpoint: ep, txt: ["v": "1", "id": "7f3c", "mixer": "SEBIS-XR18", "pin": "1"])
        XCTAssertEqual(s?.id, "7f3c")
        XCTAssertEqual(s?.name, "Sebis MacBook")
        XCTAssertEqual(s?.mixer, "SEBIS-XR18")
        XCTAssertEqual(s?.pin, true)
        let old = Server(endpoint: ep, txt: [:])
        XCTAssertEqual(old?.id, "Sebis MacBook", "no id: fall back to the name")
        XCTAssertEqual(old?.pin, false)
        XCTAssertNil(Server(endpoint: .hostPort(host: "10.0.0.1", port: 8018), txt: [:]))
    }

    @MainActor
    func testModelFollowsHelloAuthAndPages() {
        let m = AppModel()
        let ep = NWEndpoint.service(name: "Test", type: "_macmischer._tcp", domain: "local.", interface: nil)
        let s = Server(name: "Test", txt: ["id": "test-\(UUID().uuidString)", "pin": "1"], endpoint: ep)
        m.handle(.hello(Hello(name: "MOCK-XR18", pin: true, v: 1, id: s.id)), from: s)
        XCTAssertEqual(m.mixerName, "MOCK-XR18")
        XCTAssertEqual(m.phase, .needsPin(s, wrong: false), "no stored PIN: ask")
        m.handle(.auth(ok: false), from: s)
        XCTAssertEqual(m.phase, .needsPin(s, wrong: false), "no PIN was sent, so it is not 'wrong'")
        m.handle(.pages([PageInfo(name: "Band")]), from: s)
        XCTAssertEqual(m.phase, .connected(s))
        XCTAssertEqual(m.pages, [PageInfo(name: "Band")])
        m.handle(.error("strip not on this page"), from: s)
        XCTAssertEqual(m.message, "strip not on this page")
        PinStore.delete(s.id)
    }
}
