import Foundation

/// One WebSocket connection to a MacMischer web remote. Delivers decoded messages and the end of
/// the connection on the main actor. A ping every `pingEvery` keeps watch: two unanswered pings
/// count as a lost connection (a socket to a vanished Mac otherwise stays "open" for minutes).
/// Reconnecting is the model's job.
@MainActor
final class RemoteClient {
    enum Event: Equatable {
        case message(ServerMessage)
        /// The connection ended; `nil` when closed on purpose.
        case closed(String?)
    }

    private let task: URLSessionWebSocketTask
    private var onEvent: ((Event) -> Void)?
    private var closedOnPurpose = false
    private var pingTask: Task<Void, Never>?
    private var unanswered = 0
    private var pongs = 0

    /// `ws://<host>:<port>/ws`. IPv6 hosts are bracketed.
    nonisolated static func url(host: String, port: UInt16) -> URL? {
        let h = host.contains(":") ? "[\(host)]" : host
        return URL(string: "ws://\(h):\(port)/ws")
    }

    init(url: URL, pingEvery: Duration = .seconds(5), onEvent: @escaping (Event) -> Void) {
        task = URLSession.shared.webSocketTask(with: url)
        self.onEvent = onEvent
        task.resume()
        Task { await receiveLoop() }
        pingTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: pingEvery)
                guard !Task.isCancelled, let self else { return }
                self.ping()
            }
        }
    }

    func send(_ message: ClientMessage) {
        task.send(.string(message.json)) { _ in }
    }

    func close() {
        closedOnPurpose = true
        onEvent = nil
        pingTask?.cancel()
        task.cancel(with: .normalClosure, reason: nil)
    }

    /// After a network change: if no pong comes back within `within`, the connection is gone.
    func checkAlive(within: Duration = .seconds(2)) {
        let before = pongs
        sendPing()
        Task { [weak self] in
            try? await Task.sleep(for: within)
            guard let self, self.pongs == before else { return }
            self.lost("The network changed.")
        }
    }

    private func ping() {
        if unanswered >= 2 {
            return lost("MacMischer stopped answering.")
        }
        unanswered += 1
        sendPing()
    }

    private func sendPing() {
        task.sendPing { [weak self] error in
            guard error == nil else { return }
            Task { @MainActor in
                self?.unanswered = 0
                self?.pongs += 1
            }
        }
    }

    private func lost(_ why: String) {
        guard !closedOnPurpose, let cb = onEvent else { return }
        close()
        cb(.closed(why))
    }

    private func receiveLoop() async {
        while true {
            do {
                let frame = try await task.receive()
                guard case .string(let text) = frame else { continue }
                guard let msg = try? ServerMessage.decode(text) else { continue }
                onEvent?(.message(msg))
            } catch {
                if !closedOnPurpose {
                    onEvent?(.closed(error.localizedDescription))
                }
                onEvent = nil
                pingTask?.cancel()
                return
            }
        }
    }
}

/// Waits between reconnect attempts: 0.5, 1, 2, 4 s, then 4 s for good.
struct Backoff {
    static let steps: [TimeInterval] = [0.5, 1, 2, 4]
    private var attempt = 0

    mutating func next() -> TimeInterval {
        defer { attempt += 1 }
        return Self.steps[min(attempt, Self.steps.count - 1)]
    }

    mutating func reset() {
        attempt = 0
    }
}
