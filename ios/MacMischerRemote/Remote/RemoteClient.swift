import Foundation

/// One WebSocket connection to a MacMischer web remote. Delivers decoded messages and the end of
/// the connection on the main actor. Reconnecting is the model's job (I3).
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

    /// `ws://<host>:<port>/ws`. IPv6 hosts are bracketed.
    nonisolated static func url(host: String, port: UInt16) -> URL? {
        let h = host.contains(":") ? "[\(host)]" : host
        return URL(string: "ws://\(h):\(port)/ws")
    }

    init(url: URL, onEvent: @escaping (Event) -> Void) {
        task = URLSession.shared.webSocketTask(with: url)
        self.onEvent = onEvent
        task.resume()
        Task { await receiveLoop() }
    }

    func send(_ message: ClientMessage) {
        task.send(.string(message.json)) { _ in }
    }

    func close() {
        closedOnPurpose = true
        onEvent = nil
        task.cancel(with: .normalClosure, reason: nil)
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
                return
            }
        }
    }
}
