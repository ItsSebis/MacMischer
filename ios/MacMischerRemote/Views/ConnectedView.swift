import SwiftUI

/// The connected server's pages, and the open page.
struct ConnectedView: View {
    @Environment(AppModel.self) private var model
    @State private var path: [Int] = []
    /// The jump to the last page happens once per connection. The list's onAppear also fires on
    /// every return from a page, before that page reports it was left, which pushed it again
    /// underneath (back then needed two taps).
    @State private var autoOpened = false

    var body: some View {
        NavigationStack(path: $path) {
            List {
                if model.reconnecting {
                    Section {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text("Reconnecting…").foregroundStyle(.secondary)
                        }
                    }
                }
                Section {
                    ForEach(Array(model.pages.enumerated()), id: \.offset) { i, p in
                        NavigationLink(value: i) { Text(p.name) }
                    }
                    if model.pages.isEmpty {
                        Text("No pages yet. Add them in MacMischer → Settings → Remote.").foregroundStyle(.secondary)
                    }
                } header: {
                    Text(model.mixerName.isEmpty ? "No mixer connected" : model.mixerName)
                }
            }
            .navigationTitle(model.server?.name ?? "Mixer")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Disconnect") { model.disconnect() }
                }
                ToolbarItem(placement: .primaryAction) { SettingsButton() }
            }
            .navigationDestination(for: Int.self) { i in
                PageView(index: i)
            }
            .onAppear {
                // Straight to the only page, or the one left open last time.
                // Debug hook: MM_PAGE=<index> picks the page instead.
                guard !autoOpened else { return }
                autoOpened = true
                guard path.isEmpty else { return }
                if let i = ProcessInfo.processInfo.environment["MM_PAGE"].flatMap(Int.init), model.pages.indices.contains(i) {
                    path = [i]
                } else if let i = model.startPage {
                    path = [i]
                }
            }
        }
    }
}

extension Color {
    /// "#rrggbb"; gray when malformed.
    init(hex: String) {
        let s = hex.trimmingCharacters(in: CharacterSet(charactersIn: "#"))
        guard s.count == 6, let v = UInt32(s, radix: 16) else {
            self = .gray
            return
        }
        self = Color(red: Double(v >> 16 & 0xff) / 255, green: Double(v >> 8 & 0xff) / 255, blue: Double(v & 0xff) / 255)
    }
}
