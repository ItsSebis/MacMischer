import SwiftUI

/// Every MacMischer on this network; tap one to connect.
struct ServerListView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationStack {
            List {
                switch model.browseState {
                case .denied:
                    Section {
                        Label("Local network access is off", systemImage: "wifi.exclamationmark")
                            .font(.headline)
                        Text("Turn on Settings → Privacy & Security → Local Network → Mixer, then come back.")
                            .foregroundStyle(.secondary)
                    }
                case .failed(let why):
                    Section { Label(why, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary) }
                case .browsing:
                    EmptyView()
                }
                Section {
                    if model.servers.isEmpty && model.browseState == .browsing {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text("Looking for MacMischer…").foregroundStyle(.secondary)
                        }
                    }
                    ForEach(model.servers) { s in
                        Button { model.connect(s) } label: { ServerRow(server: s, busy: model.phase == .connecting(s)) }
                            .disabled(model.phase != .idle)
                    }
                } footer: {
                    Text("MacMischer shows up here while its web remote is on (Settings → Remote on the computer).")
                }
            }
            .navigationTitle("Mixer")
        }
    }
}

private struct ServerRow: View {
    let server: Server
    let busy: Bool

    var body: some View {
        HStack {
            Image(systemName: "laptopcomputer").foregroundStyle(.tint)
            VStack(alignment: .leading) {
                Text(server.name).foregroundStyle(.primary)
                Text(server.mixer.isEmpty ? "No mixer connected" : server.mixer)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if busy {
                ProgressView()
            } else if server.pin {
                Image(systemName: "lock.fill").foregroundStyle(.secondary).accessibilityLabel("PIN required")
            }
        }
    }
}
