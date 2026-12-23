import Foundation
import Network
import Observation

/// The whole app's state: discovered servers, the connection, its pages and the open page.
@MainActor
@Observable
final class AppModel {
    enum Phase: Equatable {
        /// Showing the server list.
        case idle
        case connecting(Server)
        /// Connected, waiting for the operator's PIN.
        case needsPin(Server, wrong: Bool)
        case connected(Server)
    }

    private(set) var servers: [Server] = []
    private(set) var browseState: BrowseState = .browsing
    private(set) var phase: Phase = .idle
    /// From the server's `hello`: the connected mixer's name.
    private(set) var mixerName = ""
    private(set) var pages: [PageInfo] = []
    private(set) var page: Page?
    var pageState: PageState?
    var meters: [String: Double] = [:]
    // Strip control (AppModel+Strips.swift).
    var local: [String: Double] = [:]
    var dragging: Set<String> = []
    var settling: [String: Date] = [:]
    var muteOverride: [String: Bool] = [:]
    var peaks: [String: PeakHold] = [:]
    @ObservationIgnored var throttles: [String: Throttle] = [:]
    @ObservationIgnored var flushScheduled: Set<String> = []
    /// Sees every message sent (tests).
    @ObservationIgnored var sendHook: ((ClientMessage) -> Void)?
    /// Last problem to show the operator (cleared when dismissed or on the next connect).
    var message: String?

    @ObservationIgnored private var browser: BonjourBrowser?
    @ObservationIgnored private var client: RemoteClient?
    /// PIN sent and awaiting the server's answer (saved when accepted).
    @ObservationIgnored private var pendingPin: String?

    func start() {
        guard browser == nil else { return }
        // Debug hook (like the desktop's MM_SHOW): MM_CONNECT=<server name> connects on sight.
        let autoConnect = ProcessInfo.processInfo.environment["MM_CONNECT"]
        let b = BonjourBrowser { [weak self] servers, state in
            guard let self else { return }
            self.servers = servers
            self.browseState = state
            if let name = autoConnect, phase == .idle, message == nil, let s = servers.first(where: { $0.name == name }) {
                connect(s)
            }
        }
        browser = b
        b.start()
    }

    var server: Server? {
        switch phase {
        case .idle: nil
        case .connecting(let s), .needsPin(let s, _), .connected(let s): s
        }
    }

    func connect(_ s: Server) {
        disconnect()
        message = nil
        phase = .connecting(s)
        Task { [weak self] in
            do {
                let (host, port) = try await Resolver.resolve(s.endpoint)
                guard let self, phase == .connecting(s) else { return }
                guard let url = RemoteClient.url(host: host, port: port) else {
                    return fail("Cannot reach \(s.name): unusable address \(host)")
                }
                client = RemoteClient(url: url) { [weak self] event in self?.handle(event, from: s) }
            } catch {
                guard let self, phase == .connecting(s) else { return }
                fail("Cannot reach \(s.name): \(error.localizedDescription)")
            }
        }
    }

    func send(_ m: ClientMessage) {
        client?.send(m)
        sendHook?(m)
    }

    func disconnect() {
        clearStripControl()
        client?.close()
        client = nil
        pendingPin = nil
        phase = .idle
        mixerName = ""
        pages = []
        page = nil
        pageState = nil
        meters = [:]
    }

    func submitPin(_ pin: String) {
        guard case .needsPin(let s, _) = phase else { return }
        pendingPin = pin
        phase = .connecting(s)
        send(.auth(pin: pin))
    }

    func open(page index: Int) {
        closePage()
        send(.open(page: index))
    }

    func closePage() {
        clearStripControl()
        page = nil
        pageState = nil
        meters = [:]
    }

    // MARK: - Messages

    private func handle(_ event: RemoteClient.Event, from s: Server) {
        guard server == s else { return }
        switch event {
        case .closed(let why):
            fail("Connection to \(s.name) ended" + (why.map { ": \($0)" } ?? "."))
        case .message(let m):
            handle(m, from: s)
        }
    }

    func handle(_ m: ServerMessage, from s: Server) {
        switch m {
        case .hello(let h):
            mixerName = h.name
            if h.pin {
                if let pin = PinStore.get(s.id) {
                    pendingPin = pin
                    send(.auth(pin: pin))
                } else {
                    phase = .needsPin(s, wrong: false)
                }
            }
        case .auth(let ok):
            if ok {
                if let pin = pendingPin { PinStore.set(pin, for: s.id) }
            } else {
                PinStore.delete(s.id)
                phase = .needsPin(s, wrong: pendingPin != nil)
            }
            pendingPin = nil
        case .pages(let p):
            pages = p
            phase = .connected(s)
            // The open page may have changed or gone: the server sends it again when reopened.
            if let open = page, open.index >= p.count { closePage() }
        case .page(let p):
            page = p
        case .state(let st):
            merge(st)
        case .meters(let m):
            feedMeters(m)
        case .error(let msg):
            if msg == "too many attempts" {
                fail("Too many wrong PINs. Try again later.")
            } else {
                message = msg
            }
        case .unknown:
            break
        }
    }

    private func fail(_ text: String) {
        disconnect()
        message = text
    }
}
