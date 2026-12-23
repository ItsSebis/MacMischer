import Foundation

/// Fader and mute control for the open page. The operator's touch always wins: a strip being
/// dragged ignores the server's state, and after release it keeps the local value until the server
/// confirms it (at most `settle`), so a stale update cannot make it jump back.
extension AppModel {
    static let settle: TimeInterval = 1

    /// The level to draw (raw 0…1), or `nil` before the first state.
    func level(of id: String, now: Date = .now) -> Double? {
        if dragging.contains(id) || (settling[id].map { $0 > now } ?? false), let l = local[id] { return l }
        return pageState?.strips[id]?.value
    }

    /// The dB text to draw ("-∞", "-12.5", "+3.0").
    func dbLabel(of id: String) -> String {
        if dragging.contains(id), let l = local[id] { return FaderLaw.label(l) }
        if let st = pageState?.strips[id] { return FaderLaw.label(server: st.db) }
        return "…"
    }

    func muted(_ id: String) -> Bool {
        muteOverride[id] ?? pageState?.strips[id]?.muted ?? false
    }

    /// The page's cap as raw position (1 = no cap).
    var cap: Double { page?.max ?? 1 }

    var controlsEnabled: Bool { !reconnecting && (pageState?.connected ?? false) }

    func beginDrag(_ id: String) {
        local[id] = level(of: id) ?? 0
        dragging.insert(id)
        throttles[id, default: Throttle()].reset()
    }

    func drag(_ id: String, to v: Double, now: Date = .now) {
        let v = min(cap, max(0, v))
        local[id] = v
        if let out = throttles[id, default: Throttle()].offer(v, now: now) {
            send(.level(strip: id, value: out))
        } else if !flushScheduled.contains(id) {
            flushScheduled.insert(id)
            let wait = throttles[id]?.wait(now: now) ?? 0
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(wait))
                self?.flushLevel(id)
            }
        }
    }

    private func flushLevel(_ id: String) {
        flushScheduled.remove(id)
        guard dragging.contains(id), let v = throttles[id]?.flush(now: .now) else { return }
        send(.level(strip: id, value: v))
    }

    /// Release: the final value always goes out.
    func endDrag(_ id: String, now: Date = .now) {
        guard dragging.remove(id) != nil else { return }
        throttles[id]?.reset()
        if let v = local[id] {
            send(.level(strip: id, value: v))
            hold(id, now: now)
        }
    }

    /// Double tap: 0 dB, or the cap if that is lower. Mute is left alone.
    func resetLevel(_ id: String, now: Date = .now) {
        let v = min(cap, FaderLaw.unity)
        local[id] = v
        send(.level(strip: id, value: v))
        hold(id, now: now)
    }

    func toggleMute(_ id: String) {
        let m = !muted(id)
        muteOverride[id] = m
        send(.mute(strip: id, muted: m))
    }

    /// Meter peak for drawing (0…1).
    func peak(of meterID: String, now: Date = .now) -> Double {
        peaks[meterID]?.shown(now: now) ?? 0
    }

    // MARK: - Internals used by AppModel

    private func hold(_ id: String, now: Date) {
        settling[id] = now.addingTimeInterval(Self.settle)
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(Self.settle))
            guard let self, let until = settling[id], until <= .now else { return }
            settling[id] = nil
        }
    }

    /// A new state from the server: drop local values it confirms.
    func merge(_ st: PageState) {
        for (id, want) in muteOverride where st.strips[id]?.muted == want {
            muteOverride[id] = nil
        }
        for (id, _) in settling {
            if let v = st.strips[id]?.value, let l = local[id], abs(v - l) < 0.002 {
                settling[id] = nil
            }
        }
        pageState = st
    }

    func feedMeters(_ m: [String: Double], now: Date = .now) {
        for (id, db) in m {
            peaks[id, default: PeakHold()].feed(db, now: now)
            glides[id, default: MeterGlide()].feed(db, now: now)
        }
        meters = m
    }

    func clearStripControl() {
        local = [:]
        dragging = []
        settling = [:]
        muteOverride = [:]
        peaks = [:]
        throttles = [:]
        flushScheduled = []
    }
}
