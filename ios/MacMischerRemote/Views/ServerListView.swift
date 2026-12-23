import SwiftUI

/// Every MacMischer on this network, and the ones used before; tap one to connect.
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
                        Text("The app needs it to find MacMischer. Turn on Settings → Privacy & Security → Local Network → Mixer, then come back.")
                            .foregroundStyle(.secondary)
                        if let url = URL(string: UIApplication.openSettingsURLString) {
                            Link("Open Settings", destination: url)
                        }
                    }
                case .failed(let why):
                    Section { Label(why, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary) }
                case .browsing:
                    EmptyView()
                }
                let known = model.servers.filter(\.known)
                let found = model.servers.filter { !$0.known }
                if !known.isEmpty {
                    Section("Known") {
                        ForEach(known) { e in
                            row(e)
                                .swipeActions {
                                    Button("Forget", role: .destructive) { model.forget(e.id) }
                                }
                        }
                    }
                }
                Section {
                    ForEach(found) { e in row(e) }
                    if found.isEmpty && model.browseState == .browsing {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text(searching(othersOnly: !known.isEmpty)).foregroundStyle(.secondary)
                        }
                    }
                } header: {
                    Text("On this network")
                } footer: {
                    VStack(alignment: .leading, spacing: 6) {
                        if let note = model.scanNote { Text(note) }
                        Text("MacMischer shows up here while its web remote is on (Settings → Remote on the computer).")
                    }
                }
            }
            // Directly on the list: placed after .toolbar, the Settings sheet opened from the
            // toolbar inherited it and pulling down there refreshed instead of closing the sheet.
            .refreshable { model.scan() }
            .navigationTitle("Mixer")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { SettingsButton() }
                ToolbarItem(placement: .primaryAction) {
                    Button { model.scan() } label: { Label("Scan network", systemImage: "dot.radiowaves.left.and.right") }
                        .disabled(model.scanning)
                }
            }
        }
    }

    private func row(_ e: ServerEntry) -> some View {
        Button { model.connect(e.server) } label: {
            ServerRow(entry: e, busy: model.phase == .connecting(e.server))
        }
        .disabled(model.phase != .idle)
    }

    private func searching(othersOnly: Bool) -> String {
        if model.scanning { return "Scanning the network…" }
        return othersOnly ? "Looking for others…" : "Looking for MacMischer…"
    }
}

private struct ServerRow: View {
    let entry: ServerEntry
    let busy: Bool

    var body: some View {
        let s = entry.server
        HStack {
            Image(systemName: "laptopcomputer")
                .foregroundStyle(entry.online ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
            VStack(alignment: .leading) {
                Text(s.name).foregroundStyle(entry.online ? .primary : .secondary)
                Text(detail)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if busy {
                ProgressView()
            } else if s.pin {
                Image(systemName: "lock.fill").foregroundStyle(.secondary).accessibilityLabel("PIN required")
            }
        }
    }

    private var detail: String {
        guard entry.online else { return "Not seen on this network" }
        return entry.server.mixer.isEmpty ? "No mixer connected" : entry.server.mixer
    }
}
