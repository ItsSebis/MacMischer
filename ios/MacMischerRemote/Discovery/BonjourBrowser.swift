import Foundation
import Network

/// A MacMischer: announced on the local network (`_macmischer._tcp`, docs/REMOTE.md), found by the
/// subnet scan, or remembered. Two values are the same server when their `id`s match, whatever
/// address they carry: a Mac that changed networks is still the same server.
struct Server: Identifiable, Hashable {
    /// Stable server ID from TXT `id`; the instance name for servers that announce none.
    let id: String
    /// The computer's name.
    let name: String
    /// The connected mixer's name, empty without a mixer.
    let mixer: String
    let pin: Bool
    let endpoint: NWEndpoint

    /// Build from a browse result; `nil` if it is not a Bonjour service.
    init?(endpoint: NWEndpoint, txt: [String: String]) {
        guard case .service(let name, _, _, _) = endpoint else { return nil }
        self.init(name: name, txt: txt, endpoint: endpoint)
    }

    init(id: String, name: String, mixer: String, pin: Bool, endpoint: NWEndpoint) {
        self.id = id
        self.name = name
        self.mixer = mixer
        self.pin = pin
        self.endpoint = endpoint
    }

    static func == (a: Server, b: Server) -> Bool { a.id == b.id }
    func hash(into h: inout Hasher) { h.combine(id) }

    init(name: String, txt: [String: String], endpoint: NWEndpoint) {
        let id = txt["id"] ?? ""
        self.id = id.isEmpty ? name : id
        self.name = name
        self.mixer = txt["mixer"] ?? ""
        self.pin = txt["pin"] == "1"
        self.endpoint = endpoint
    }
}

enum BrowseState: Equatable {
    case browsing
    /// Local-network access was denied (Settings → Privacy & Security → Local Network).
    case denied
    case failed(String)
}

/// Browses for `_macmischer._tcp` and reports the current list on the main actor.
@MainActor
final class BonjourBrowser {
    static let serviceType = "_macmischer._tcp"

    private var browser: NWBrowser?
    private let onChange: ([Server], BrowseState) -> Void
    private var state: BrowseState = .browsing

    init(onChange: @escaping ([Server], BrowseState) -> Void) {
        self.onChange = onChange
    }

    func start() {
        stop()
        let b = NWBrowser(for: .bonjourWithTXTRecord(type: Self.serviceType, domain: nil), using: .tcp)
        b.stateUpdateHandler = { [weak self] s in
            MainActor.assumeIsolated { self?.update(state: s) }
        }
        b.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated { self?.update(results: results) }
        }
        browser = b
        b.start(queue: .main)
    }

    func stop() {
        browser?.cancel()
        browser = nil
    }

    private func update(state s: NWBrowser.State) {
        switch s {
        case .failed(let e), .waiting(let e):
            state = Self.isDenied(e) ? .denied : .failed(e.localizedDescription)
        case .ready, .setup:
            state = .browsing
        case .cancelled:
            return
        @unknown default:
            return
        }
        onChange(currentServers(), state)
    }

    private func update(results: Set<NWBrowser.Result>) {
        onChange(Self.servers(from: results), state)
    }

    private func currentServers() -> [Server] {
        Self.servers(from: browser?.browseResults ?? [])
    }

    nonisolated static func servers(from results: Set<NWBrowser.Result>) -> [Server] {
        results.compactMap { r -> Server? in
            var txt: [String: String] = [:]
            if case .bonjour(let record) = r.metadata {
                txt = record.dictionary
            }
            return Server(endpoint: r.endpoint, txt: txt)
        }
        .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// A denied local-network permission shows up as a DNS-SD policy error.
    nonisolated static func isDenied(_ e: NWError) -> Bool {
        if case .dns(let code) = e { return code == -65570 /* kDNSServiceErr_PolicyDenied */ }
        return false
    }
}

/// Resolves a Bonjour service to an IPv4 host and port the WebSocket URL can use.
enum Resolver {
    static func resolve(_ endpoint: NWEndpoint, timeout: TimeInterval = 5) async throws -> (host: String, port: UInt16) {
        let params = NWParameters.tcp
        if let ip = params.defaultProtocolStack.internetProtocol as? NWProtocolIP.Options {
            ip.version = .v4
        }
        let conn = NWConnection(to: endpoint, using: params)
        return try await withCheckedThrowingContinuation { cont in
            let once = Once()
            conn.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    if case .hostPort(let host, let port)? = conn.currentPath?.remoteEndpoint,
                       let text = Self.text(host) {
                        once.run { cont.resume(returning: (text, port.rawValue)) }
                    } else {
                        once.run { cont.resume(throwing: ResolveError.noAddress) }
                    }
                    conn.cancel()
                case .failed(let e), .waiting(let e):
                    once.run { cont.resume(throwing: e) }
                    conn.cancel()
                default:
                    break
                }
            }
            conn.start(queue: .global())
            DispatchQueue.global().asyncAfter(deadline: .now() + timeout) {
                once.run { cont.resume(throwing: ResolveError.timeout) }
                conn.cancel()
            }
        }
    }

    /// A host for a URL. Addresses are formatted from their bytes: their description carries the
    /// interface ("10.5.7.11%lo0"), which is not valid in a URL.
    static func text(_ host: NWEndpoint.Host) -> String? {
        switch host {
        case .ipv4(let a):
            return a.rawValue.map(String.init).joined(separator: ".")
        case .ipv6(let a):
            return "\(a)".split(separator: "%").first.map(String.init) // link-local zones can't go in a URL
        case .name(let n, _):
            return n
        @unknown default:
            return nil
        }
    }
}

enum ResolveError: LocalizedError {
    case noAddress, timeout
    var errorDescription: String? {
        switch self {
        case .noAddress: "MacMischer was found but has no usable address."
        case .timeout: "MacMischer did not answer in time."
        }
    }
}

/// Runs a closure at most once, from any thread.
final class Once: @unchecked Sendable {
    private let lock = NSLock()
    private var done = false
    func run(_ f: () -> Void) {
        lock.lock()
        defer { lock.unlock() }
        guard !done else { return }
        done = true
        f()
    }
}
