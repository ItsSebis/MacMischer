import Foundation
import Network
import Observation

/// The whole app's state: discovered servers, the connection, its pages and the open page.
///
/// Once connected, the model holds on to the server: when the link drops (Mac asleep, another
/// network, the app in the background) it keeps the page on screen, says "Reconnecting…" and tries
/// again with backoff, at whatever address the server's `id` has now. Only the operator's
/// Disconnect, or a PIN that no longer works, lets go.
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

    /// Found by Bonjour.
    private(set) var discovered: [Server] = []
    /// Found by the subnet scan (and not by Bonjour).
    private(set) var scanned: [Server] = []
    private(set) var scanning = false
    /// About the last scan, e.g. that only part of a large network was scanned.
    private(set) var scanNote: String?
    private(set) var browseState: BrowseState = .browsing
    private(set) var phase: Phase = .idle
    /// The link to the connected server dropped; trying again. The last page stays on screen.
    private(set) var reconnecting = false
    /// From the server's `hello`: the connected mixer's name.
    private(set) var mixerName = ""
    private(set) var pages: [PageInfo] = []
    private(set) var page: Page?
    var pageState: PageState?
    var meters: [String: Double] = [:]
    /// Smoothed meter motion, drawn every frame (see MeterGlide).
    var glides: [String: MeterGlide] = [:]
    private(set) var known: KnownServers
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
    /// Replaces opening a real connection (tests).
    @ObservationIgnored var linkHook: ((Server) -> Void)?
    /// Last problem to show the operator (cleared when dismissed or on the next connect).
    var message: String?

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var browser: BonjourBrowser?
    @ObservationIgnored private var client: RemoteClient?
    /// Bumped for every new link, so events from an old socket are ignored.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var backoff = Backoff()
    @ObservationIgnored private var retryTask: Task<Void, Never>?
    @ObservationIgnored private var scanTask: Task<Void, Never>?
    /// The address that the current link resolved to (remembered once the server accepts us).
    @ObservationIgnored var linkedAddress: (host: String, port: UInt16)?
    /// The page on screen: reopened after a reconnect.
    @ObservationIgnored private var openPage: Int?
    /// Connect to the last-used server when it shows up. Off after the operator disconnects.
    @ObservationIgnored private var autoConnect = true
    /// In the background: no socket, no retries.
    @ObservationIgnored private var suspended = false
    @ObservationIgnored private var pathMonitor: NWPathMonitor?
    @ObservationIgnored private var pathSignature: String?
    /// PIN sent and awaiting the server's answer (saved when accepted).
    @ObservationIgnored private var pendingPin: String?
    // Debug hooks (like the desktop's MM_SHOW), set from the environment.
    @ObservationIgnored private let debugConnect = ProcessInfo.processInfo.environment["MM_CONNECT"]
    @ObservationIgnored private let noBonjour = ProcessInfo.processInfo.environment["MM_NO_BONJOUR"] != nil

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        Preference.register(in: defaults)
        known = KnownServers.load(from: defaults)
    }

    func start() {
        guard browser == nil else { return }
        let b = BonjourBrowser { [weak self] servers, state in self?.browsed(servers, state) }
        browser = b
        if !noBonjour { b.start() }
        watchNetwork()
        scanIfNothingFound()
    }

    /// The list on screen: known servers first, online or not, then everything else found.
    var servers: [ServerEntry] {
        ServerList.merge(bonjour: discovered, scanned: scanned, known: known.all)
    }

    var server: Server? {
        switch phase {
        case .idle: nil
        case .connecting(let s), .needsPin(let s, _), .connected(let s): s
        }
    }

    /// The page to open right away after connecting: the only one, or (with "Connect automatically"
    /// on) the one left open last time.
    var startPage: Int? {
        guard let s = server else { return nil }
        if pages.count == 1 { return 0 }
        guard defaults.bool(forKey: Preference.autoConnect) else { return nil }
        if let p = known.find(s.id)?.lastPage, pages.indices.contains(p) { return p }
        return nil
    }

    // MARK: - Connecting

    func connect(_ s: Server) {
        teardown()
        message = nil
        autoConnect = true
        phase = .connecting(s)
        link(s)
    }

    /// The operator's Disconnect: forget the target and stop connecting on our own until they pick one.
    func disconnect() {
        autoConnect = false
        teardown()
    }

    func forget(_ id: String) {
        known.forget(id)
        known.save(to: defaults)
        PinStore.delete(id)
    }

    func forgetAll() {
        for k in known.all { forget(k.id) }
    }

    func send(_ m: ClientMessage) {
        client?.send(m)
        sendHook?(m)
    }

    func submitPin(_ pin: String) {
        guard case .needsPin(let s, _) = phase else { return }
        pendingPin = pin
        phase = .connecting(s)
        send(.auth(pin: pin))
    }

    func open(page index: Int) {
        // onAppear can fire again for the page already shown.
        if openPage == index, page?.index == index { return }
        closePage()
        openPage = index
        if let s = server {
            known.setLastPage(index, for: s.id)
            known.save(to: defaults)
        }
        send(.open(page: index))
    }

    /// The operator went back to the page list from page `index`. SwiftUI reports that only after
    /// the back animation, so another page may already be open: then this is stale and ignored.
    func leavePage(_ index: Int) {
        guard openPage == nil || openPage == index else { return }
        // A page torn down because the connection ended is still the page to come back to.
        if case .connected(let s) = phase {
            openPage = nil
            known.setLastPage(nil, for: s.id)
            known.save(to: defaults)
        }
        closePage()
    }

    func closePage() {
        clearStripControl()
        page = nil
        pageState = nil
        meters = [:]
        glides = [:]
    }

    /// Where to reach a server now: its fresh Bonjour or scan result, else the last address that
    /// worked (a vanished Bonjour service would only time out).
    func endpoint(for s: Server) -> NWEndpoint {
        if let fresh = discovered.first(where: { $0.id == s.id }) ?? scanned.first(where: { $0.id == s.id }) {
            return fresh.endpoint
        }
        if let ep = known.find(s.id)?.endpoint { return ep }
        return s.endpoint
    }

    private func link(_ s: Server) {
        generation += 1
        let gen = generation
        client?.close()
        client = nil
        linkedAddress = nil
        if let hook = linkHook { return hook(s) }
        let ep = endpoint(for: s)
        Task { [weak self] in
            do {
                let (host, port) = try await Resolver.resolve(ep)
                guard let self, gen == generation else { return }
                guard let url = RemoteClient.url(host: host, port: port) else {
                    return lost(s, "unusable address \(host)")
                }
                linkedAddress = (host, port)
                client = RemoteClient(url: url) { [weak self] event in
                    guard let self, gen == generation else { return }
                    handle(event, from: s)
                }
            } catch {
                guard let self, gen == generation else { return }
                lost(s, error.localizedDescription)
            }
        }
    }

    /// The link failed or dropped. A server we were using: keep trying. A first attempt: report it.
    private func lost(_ s: Server, _ why: String) {
        guard server == s else { return }
        generation += 1
        client?.close()
        client = nil
        if case .connected = phase {
            reconnecting = true
            clearTouch()
            if !suspended { scheduleRetry(s) }
        } else {
            fail("Cannot reach \(s.name): \(why)")
        }
    }

    private func scheduleRetry(_ s: Server) {
        retryTask?.cancel()
        let delay = backoff.next()
        retryTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            guard !Task.isCancelled, let self, reconnecting, !suspended, server == s else { return }
            retryTask = nil
            link(s)
        }
    }

    /// Something suggests the server is reachable again: don't wait out the backoff.
    func retryNow() {
        guard reconnecting, !suspended, let s = server else { return }
        retryTask?.cancel()
        retryTask = nil
        backoff.reset()
        link(s)
    }

    private func teardown() {
        generation += 1
        retryTask?.cancel()
        retryTask = nil
        backoff.reset()
        clearStripControl()
        client?.close()
        client = nil
        linkedAddress = nil
        pendingPin = nil
        openPage = nil
        reconnecting = false
        phase = .idle
        mixerName = ""
        pages = []
        page = nil
        pageState = nil
        meters = [:]
        glides = [:]
    }

    private func fail(_ text: String) {
        teardown()
        message = text
    }

    /// The link is down: fingers reach nothing, and frozen meters would look like live signal.
    private func clearTouch() {
        meters = [:]
        glides = [:]
        peaks = [:]
        dragging = []
        settling = [:]
        muteOverride = [:]
        throttles = [:]
        flushScheduled = []
    }

    // MARK: - Discovery

    private func browsed(_ found: [Server], _ state: BrowseState) {
        discovered = found
        browseState = state
        scanned.removeAll { s in found.contains { $0.id == s.id } }
        offerAutoConnect(found)
        if let s = server, reconnecting, found.contains(s) { retryNow() }
    }

    private func offerAutoConnect(_ found: [Server]) {
        guard phase == .idle, message == nil else { return }
        if let name = debugConnect, let s = found.first(where: { $0.name == name }) {
            return connect(s)
        }
        if autoConnect, defaults.bool(forKey: Preference.autoConnect),
           let last = known.lastUsed, let s = found.first(where: { $0.id == last.id }) {
            connect(s)
        }
    }

    /// The fallback: probe the local network for `/api/info`.
    func scan() {
        guard !scanning else { return }
        scanning = true
        scanNote = nil
        let ports = Array(Set([UInt16(8018)] + known.all.map(\.port))).sorted()
        scanTask = Task { [weak self] in
            let result = await SubnetScanner.scan(ports: ports)
            guard let self, !Task.isCancelled else { return }
            scanning = false
            let none = result.servers.isEmpty ? "No MacMischer answered." : nil
            scanNote = [none, result.note].compactMap { $0 }.joined(separator: " ").nilIfEmpty
            scanned = result.servers.filter { s in !discovered.contains(s) }
            offerAutoConnect(scanned)
            if let s = server, reconnecting, scanned.contains(s) { retryNow() }
        }
    }

    /// Bonjour usually answers within a second; if it has found nothing after 3 s, scan.
    private func scanIfNothingFound() {
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(3))
            guard let self, discovered.isEmpty, browseState != .denied, !suspended else { return }
            scan()
        }
    }

    // MARK: - Network and app lifecycle

    private func watchNetwork() {
        let m = NWPathMonitor()
        m.pathUpdateHandler = { [weak self] path in
            let sig = "\(path.status) \(path.availableInterfaces.map(\.name)) \(path.gateways)"
            let ok = path.status == .satisfied
            MainActor.assumeIsolated { self?.pathChanged(sig, satisfied: ok) }
        }
        pathMonitor = m
        m.start(queue: .main)
    }

    /// Another Wi-Fi network, Wi-Fi off and on: browse afresh and check the socket.
    func pathChanged(_ signature: String, satisfied: Bool) {
        defer { pathSignature = signature }
        guard let old = pathSignature, old != signature, !suspended else { return }
        scanned = []
        scanNote = nil
        if !noBonjour { browser?.start() }
        guard satisfied else { return }
        if reconnecting {
            retryNow()
        } else {
            client?.checkAlive()
        }
        scanIfNothingFound()
    }

    /// iOS suspends sockets in the background: let go of it, and come back on return.
    func scene(active: Bool) {
        if active {
            guard suspended else { return }
            suspended = false
            if !noBonjour { browser?.start() }
            if reconnecting, let s = server {
                backoff.reset()
                link(s)
            }
            scanIfNothingFound()
        } else {
            guard !suspended else { return }
            suspended = true
            browser?.stop()
            scanTask?.cancel()
            scanning = false
            retryTask?.cancel()
            retryTask = nil
            switch phase {
            case .connected:
                generation += 1
                client?.close()
                client = nil
                reconnecting = true
                clearTouch()
            case .connecting, .needsPin:
                teardown()
            case .idle:
                break
            }
        }
    }

    // MARK: - Messages

    func handle(_ event: RemoteClient.Event, from s: Server) {
        guard server == s else { return }
        switch event {
        case .closed(let why):
            lost(s, why ?? "closed")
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
                    reconnecting = false
                    phase = .needsPin(s, wrong: false)
                }
            }
        case .auth(let ok):
            if ok {
                if let pin = pendingPin { PinStore.set(pin, for: s.id) }
            } else {
                PinStore.delete(s.id)
                reconnecting = false
                phase = .needsPin(s, wrong: pendingPin != nil)
            }
            pendingPin = nil
        case .pages(let p):
            pages = p
            phase = .connected(s)
            backoff.reset()
            if let a = linkedAddress {
                known.remember(id: s.id, name: s.name, host: a.host, port: a.port)
                known.save(to: defaults)
            }
            if reconnecting {
                reconnecting = false
                if let i = openPage, p.indices.contains(i) {
                    send(.open(page: i))
                } else if page != nil {
                    closePage()
                }
            } else if let open = page, open.index >= p.count {
                // The open page may have changed or gone: the server sends it again when reopened.
                closePage()
            }
        // The server answers an open with the page, then its state, in order. Until the page we
        // asked for arrives, state and meters are still the previous page's (they carry no index).
        case .page(let p):
            guard p.index == openPage else { return }
            page = p
        case .state(let st):
            guard page != nil else { return }
            merge(st)
        case .meters(let m):
            guard page != nil else { return }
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
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
