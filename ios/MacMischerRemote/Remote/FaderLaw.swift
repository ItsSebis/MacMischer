import Foundation

/// The X Air fader law (ported from `xair_proto::fader`): raw position 0…1 ↔ dB.
enum FaderLaw {
    /// 0 dB.
    static let unity = 767.0 / 1023.0

    /// dB for a raw position; `-infinity` at 0.
    static func db(_ v: Double) -> Double {
        let v = min(max(v, 0), 1)
        if v <= 0 { return -.infinity }
        if v >= 0.5 { return 40 * v - 30 }
        if v >= 0.25 { return 80 * v - 50 }
        if v >= 0.0625 { return 160 * v - 70 }
        return 480 * v - 90
    }

    /// Label as the web page shows it while dragging: "-∞", "-12.5", "+3.0".
    static func label(_ v: Double) -> String {
        let d = db(v)
        if d == -.infinity { return "-∞" }
        return (d > 0 ? "+" : "") + String(format: "%.1f", d)
    }

    /// The server's `db` text ("-inf", "3.0", "-12.5") in the same style.
    static func label(server s: String) -> String {
        if s == "-inf" || s == "-Infinity" { return "-∞" }
        if let d = Double(s), d > 0, !s.hasPrefix("+") { return "+" + s }
        return s
    }
}

/// At most one send per `interval`, always the latest value (a fast drag sends ~30 per second).
struct Throttle {
    var interval: TimeInterval = 1.0 / 30
    private(set) var lastSent: Date?
    private(set) var pending: Double?

    /// The value to send now, or `nil` when it was kept as pending (send it with `flush`).
    mutating func offer(_ v: Double, now: Date) -> Double? {
        if let last = lastSent, now.timeIntervalSince(last) < interval {
            pending = v
            return nil
        }
        lastSent = now
        pending = nil
        return v
    }

    /// The pending value, if any; call `wait(now:)` after the offer that deferred it.
    mutating func flush(now: Date) -> Double? {
        guard let p = pending else { return nil }
        pending = nil
        lastSent = now
        return p
    }

    /// How long until a pending value may go out.
    func wait(now: Date) -> TimeInterval {
        guard let last = lastSent else { return 0 }
        return max(0, interval - now.timeIntervalSince(last))
    }

    mutating func reset() {
        lastSent = nil
        pending = nil
    }
}

/// Meter scale and peak hold, as on the web page: -60…0 dB linear; a peak holds 1 s.
struct PeakHold {
    static let hold: TimeInterval = 1

    /// Bar height 0…1 for a dBFS value.
    static func fraction(_ db: Double) -> Double { min(1, max(0, (db + 60) / 60)) }

    private(set) var peak: Double = 0
    private(set) var at: Date = .distantPast

    mutating func feed(_ db: Double, now: Date) {
        let f = Self.fraction(db)
        if f >= peak || now.timeIntervalSince(at) > Self.hold {
            peak = f
            at = now
        }
    }

    /// The peak to draw now (0 once it expired).
    func shown(now: Date) -> Double { now.timeIntervalSince(at) > Self.hold ? 0 : peak }
}

/// Smooth meter motion between updates (the server sends ~10 a second): a rise glides to the new
/// value over about one update interval, a fall eases down at a steady rate. A little behind the
/// signal, but no visible steps. Peak hold keeps using the raw values.
struct MeterGlide: Equatable {
    static let attack: TimeInterval = 0.1
    static let release: Double = 36 // dB per second
    static let floor: Double = -90

    private(set) var from: Double = Self.floor
    private(set) var to: Double = Self.floor
    private(set) var start: Date = .distantPast

    /// The level to draw at `now`.
    func value(at now: Date) -> Double {
        let t = max(0, now.timeIntervalSince(start))
        if to >= from { return from + (to - from) * min(1, t / Self.attack) }
        return max(to, from - Self.release * t)
    }

    /// A new value arrived: glide from wherever the bar is now.
    mutating func feed(_ db: Double, now: Date) {
        from = value(at: now)
        to = db
        start = now
    }
}

/// Meter colour band, as on the web page.
enum MeterLevel: Equatable {
    case normal, high, clip
    init(db: Double) { self = db > -3 ? .clip : db > -12 ? .high : .normal }
}
