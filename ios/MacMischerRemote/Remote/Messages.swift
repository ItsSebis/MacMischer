import Foundation

// The web remote's WebSocket protocol (docs/REMOTE.md): one JSON object per text frame, tagged by "t".

struct Hello: Decodable, Equatable {
    /// The connected mixer's name (empty without a mixer).
    let name: String
    let pin: Bool
    /// Protocol version and stable server ID (absent on servers older than I0).
    let v: Int?
    let id: String?
}

struct PageInfo: Decodable, Equatable, Hashable {
    let name: String
}

struct StripInfo: Decodable, Equatable, Identifiable {
    let id: String
    let name: String
    let color: String
    let stereo: Bool
}

struct Page: Decodable, Equatable {
    let index: Int
    let name: String
    /// The bus this page's faders send to, `nil` for a page of faders.
    let bus: String?
    /// Level cap as raw fader position 0…1.
    let max: Double
    let meters: Bool
    let strips: [StripInfo]
}

struct StripState: Decodable, Equatable {
    let value: Double
    let db: String
    let muted: Bool
}

struct PageState: Decodable, Equatable {
    let connected: Bool
    let strips: [String: StripState]
}

enum ServerMessage: Equatable {
    case hello(Hello)
    case auth(ok: Bool)
    case pages([PageInfo])
    case page(Page)
    case state(PageState)
    /// dBFS per strip id; stereo strips also carry "<id>:R".
    case meters([String: Double])
    case error(String)
    /// A message type this app does not know (newer server): ignored.
    case unknown(String)

    private struct Tag: Decodable { let t: String }
    private struct Auth: Decodable { let ok: Bool }
    private struct Pages: Decodable { let pages: [PageInfo] }
    private struct Meters: Decodable { let m: [String: Double] }
    private struct ErrorMsg: Decodable { let msg: String }

    static func decode(_ text: String) throws -> ServerMessage {
        let data = Data(text.utf8)
        let d = JSONDecoder()
        let t = try d.decode(Tag.self, from: data).t
        switch t {
        case "hello": return .hello(try d.decode(Hello.self, from: data))
        case "auth": return .auth(ok: try d.decode(Auth.self, from: data).ok)
        case "pages": return .pages(try d.decode(Pages.self, from: data).pages)
        case "page": return .page(try d.decode(Page.self, from: data))
        case "state": return .state(try d.decode(PageState.self, from: data))
        case "meters": return .meters(try d.decode(Meters.self, from: data).m)
        case "error": return .error(try d.decode(ErrorMsg.self, from: data).msg)
        default: return .unknown(t)
        }
    }
}

/// Client → server messages. Values are absolute (never toggles), as the protocol requires.
enum ClientMessage: Equatable {
    case auth(pin: String)
    case open(page: Int)
    case level(strip: String, value: Double)
    case mute(strip: String, muted: Bool)

    var json: String {
        let obj: [String: Any] = switch self {
        case .auth(let pin): ["t": "auth", "pin": pin]
        case .open(let page): ["t": "open", "page": page]
        case .level(let strip, let value): ["t": "level", "strip": strip, "value": value]
        case .mute(let strip, let muted): ["t": "mute", "strip": strip, "muted": muted]
        }
        let data = (try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys])) ?? Data()
        return String(decoding: data, as: UTF8.self)
    }
}
