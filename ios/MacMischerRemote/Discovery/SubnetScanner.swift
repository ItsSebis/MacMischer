import Darwin
import Foundation
import Network

/// An IPv4 address with its netmask, as host-order integers.
struct IPv4Net: Equatable {
    let address: UInt32
    let mask: UInt32

    init(address: UInt32, mask: UInt32) {
        self.address = address
        self.mask = mask
    }

    init?(_ address: String, _ mask: String) {
        guard let a = Self.parse(address), let m = Self.parse(mask) else { return nil }
        self.init(address: a, mask: m)
    }

    var prefix: Int { mask.nonzeroBitCount }

    /// Addresses to probe: the whole subnet when it is a /24 or smaller, otherwise only the phone's
    /// own /24 (`narrowed`). Network and broadcast are left out. The phone's own address stays in:
    /// in the Simulator it is the Mac's, which may well be running MacMischer.
    func hosts() -> (hosts: [UInt32], narrowed: Bool) {
        let narrowed = prefix < 24
        let m: UInt32 = narrowed ? 0xFFFF_FF00 : mask
        let net = address & m
        let broadcast = net | ~m
        guard broadcast > net + 1 else { return ([], narrowed) } // /31, /32: nothing to scan
        return (Array(net + 1 ..< broadcast), narrowed)
    }

    /// "10.5.7.0/24" for the range actually scanned.
    var scannedRange: String {
        let m: UInt32 = prefix < 24 ? 0xFFFF_FF00 : mask
        return "\(Self.text(address & m))/\(m.nonzeroBitCount)"
    }

    static func parse(_ s: String) -> UInt32? {
        let parts = s.split(separator: ".").compactMap { UInt8($0) }
        guard parts.count == 4, s.split(separator: ".").count == 4 else { return nil }
        return parts.reduce(0) { $0 << 8 | UInt32($1) }
    }

    static func text(_ a: UInt32) -> String {
        [24, 16, 8, 0].map { String(a >> UInt32($0) & 0xFF) }.joined(separator: ".")
    }

    /// The phone's Wi-Fi (or first usable) IPv4 network, from getifaddrs.
    static func current() -> IPv4Net? {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return nil }
        defer { freeifaddrs(list) }
        var found: [(name: String, net: IPv4Net)] = []
        for p in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let i = p.pointee
            guard let addr = i.ifa_addr, addr.pointee.sa_family == UInt8(AF_INET), let mask = i.ifa_netmask else { continue }
            let flags = Int32(i.ifa_flags)
            guard flags & IFF_UP != 0, flags & IFF_LOOPBACK == 0 else { continue }
            let a = addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { UInt32(bigEndian: $0.pointee.sin_addr.s_addr) }
            let m = mask.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { UInt32(bigEndian: $0.pointee.sin_addr.s_addr) }
            found.append((String(cString: i.ifa_name), IPv4Net(address: a, mask: m)))
        }
        // en0 is Wi-Fi on iPhone; skip cellular (pdp_ip) and link-local 169.254.
        let usable = found.filter { !$0.name.hasPrefix("pdp_ip") && $0.net.address >> 16 != 0xA9FE }
        return (usable.first { $0.name == "en0" } ?? usable.first)?.net
    }
}

/// What `GET /api/info` answers (docs/REMOTE.md).
struct ServerInfo: Decodable, Equatable {
    let app: String
    let v: Int?
    let id: String
    let name: String
    let mixer: String
    let pin: Bool
}

/// Fallback discovery when Bonjour finds nothing: ask every address of the local /24 for
/// `/api/info`, briefly and many at once.
enum SubnetScanner {
    struct Result {
        var servers: [Server]
        /// Shown under the list, e.g. "Scanned 10.5.7.0/24 only (the network is larger)."
        var note: String?
    }

    static func scan(ports: [UInt16], timeout: TimeInterval = 0.4, width: Int = 32) async -> Result {
        guard let net = IPv4Net.current() else {
            return Result(servers: [], note: "Not on a Wi-Fi network.")
        }
        let (hosts, narrowed) = net.hosts()
        let targets = hosts.flatMap { h in ports.map { (IPv4Net.text(h), $0) } }
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = timeout
        config.timeoutIntervalForResource = timeout * 2
        config.waitsForConnectivity = false
        let session = URLSession(configuration: config)
        defer { session.invalidateAndCancel() }

        var found: [Server] = []
        await withTaskGroup(of: Server?.self) { group in
            var next = targets.makeIterator()
            for _ in 0 ..< width {
                guard let (h, p) = next.next() else { break }
                group.addTask { await probe(h, p, session) }
            }
            for await s in group {
                if let s, !found.contains(where: { $0.id == s.id }) { found.append(s) }
                if let (h, p) = next.next() { group.addTask { await probe(h, p, session) } }
            }
        }
        let note = narrowed ? "Scanned \(net.scannedRange) only (this network is larger)." : nil
        return Result(servers: found, note: note)
    }

    static func probe(_ host: String, _ port: UInt16, _ session: URLSession) async -> Server? {
        guard let url = URL(string: "http://\(host):\(port)/api/info"),
              let (data, resp) = try? await session.data(from: url),
              (resp as? HTTPURLResponse)?.statusCode == 200 else { return nil }
        return server(from: data, host: host, port: port)
    }

    static func server(from data: Data, host: String, port: UInt16) -> Server? {
        guard let info = try? JSONDecoder().decode(ServerInfo.self, from: data), info.app == "macmischer",
              let p = NWEndpoint.Port(rawValue: port) else { return nil }
        return Server(id: info.id.isEmpty ? info.name : info.id, name: info.name, mixer: info.mixer, pin: info.pin,
                      endpoint: .hostPort(host: NWEndpoint.Host(host), port: p))
    }
}
