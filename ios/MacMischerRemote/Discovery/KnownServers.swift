import Foundation
import Network

/// A server this phone has connected to before, with the address that worked last.
struct KnownServer: Codable, Equatable, Identifiable {
    var id: String
    var name: String
    var host: String
    var port: UInt16
    /// The page that was open when the app was last used with this server.
    var lastPage: Int?
    var lastUsed: Date

    var endpoint: NWEndpoint? {
        NWEndpoint.Port(rawValue: port).map { .hostPort(host: NWEndpoint.Host(host), port: $0) }
    }
}

/// Known servers, most recently used first, saved in UserDefaults. Servers are matched by `id`,
/// never by address: that is what lets the app follow a Mac onto another network.
struct KnownServers: Equatable {
    static let key = "knownServers"
    static let limit = 10

    private(set) var all: [KnownServer]

    init(_ all: [KnownServer] = []) {
        self.all = all
    }

    static func load(from d: UserDefaults) -> KnownServers {
        guard let data = d.data(forKey: key), let all = try? JSONDecoder().decode([KnownServer].self, from: data) else {
            return KnownServers()
        }
        return KnownServers(all)
    }

    func save(to d: UserDefaults) {
        if let data = try? JSONEncoder().encode(all) { d.set(data, forKey: Self.key) }
    }

    var lastUsed: KnownServer? { all.first }

    func find(_ id: String) -> KnownServer? {
        all.first { $0.id == id }
    }

    /// After a successful connect: move to the front with the address that worked.
    mutating func remember(id: String, name: String, host: String, port: UInt16, now: Date = .now) {
        let page = find(id)?.lastPage
        all.removeAll { $0.id == id }
        all.insert(KnownServer(id: id, name: name, host: host, port: port, lastPage: page, lastUsed: now), at: 0)
        if all.count > Self.limit { all.removeLast(all.count - Self.limit) }
    }

    mutating func setLastPage(_ page: Int?, for id: String) {
        guard let i = all.firstIndex(where: { $0.id == id }) else { return }
        all[i].lastPage = page
    }

    mutating func forget(_ id: String) {
        all.removeAll { $0.id == id }
    }
}

/// One row of the server list.
struct ServerEntry: Identifiable, Equatable {
    let server: Server
    /// Seen on this network now (Bonjour or the scan); otherwise only remembered.
    let online: Bool
    let known: Bool
    var id: String { server.id }
}

enum ServerList {
    /// Known servers first (most recent first), online or not; then the other servers found, by name.
    /// Bonjour wins over the scan when both found a server.
    static func merge(bonjour: [Server], scanned: [Server], known: [KnownServer]) -> [ServerEntry] {
        var online = bonjour
        for s in scanned where !online.contains(where: { $0.id == s.id }) {
            online.append(s)
        }
        var out: [ServerEntry] = []
        for k in known {
            if let s = online.first(where: { $0.id == k.id }) {
                out.append(ServerEntry(server: s, online: true, known: true))
            } else if let ep = k.endpoint {
                out.append(ServerEntry(server: Server(id: k.id, name: k.name, mixer: "", pin: false, endpoint: ep), online: false, known: true))
            }
        }
        let others = online
            .filter { s in !known.contains { $0.id == s.id } }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        out += others.map { ServerEntry(server: $0, online: true, known: false) }
        return out
    }
}
