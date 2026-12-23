import SwiftUI

/// The app's few preferences, stored in UserDefaults.
enum Preference {
    /// Keep the screen on while a page is open (a mixer page must not dim mid-song).
    static let keepScreenOn = "keepScreenOn"
    /// Connect to the last-used MacMischer as soon as it shows up.
    static let autoConnect = "autoConnect"
    /// Ticks at 0 dB and at the cap while dragging a fader.
    static let haptics = "haptics"

    static func register(in d: UserDefaults) {
        d.register(defaults: [keepScreenOn: true, autoConnect: true, haptics: true])
    }
}

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @AppStorage(Preference.keepScreenOn) private var keepScreenOn = true
    @AppStorage(Preference.autoConnect) private var autoConnect = true
    @AppStorage(Preference.haptics) private var haptics = true
    @State private var confirmForget = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Toggle("Keep the screen on", isOn: $keepScreenOn)
                } footer: {
                    Text("While a page is open.")
                }
                Section {
                    Toggle("Connect automatically", isOn: $autoConnect)
                } footer: {
                    Text("To the MacMischer used last, as soon as it shows up on the network, and straight to the page that was open.")
                }
                Section {
                    Toggle("Haptics", isOn: $haptics)
                } footer: {
                    Text("A tick when a fader passes 0 dB, a bump at the page's limit.")
                }
                Section {
                    Button("Forget all servers", role: .destructive) { confirmForget = true }
                        .disabled(model.known.all.isEmpty)
                } footer: {
                    Text("Removes remembered computers, their addresses and saved PINs from this phone.")
                }
                Section {
                    LabeledContent("Version", value: Self.version)
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .confirmationDialog("Forget all servers?", isPresented: $confirmForget, titleVisibility: .visible) {
                Button("Forget all", role: .destructive) { model.forgetAll() }
            }
        }
    }

    static var version: String {
        let info = Bundle.main.infoDictionary
        let v = info?["CFBundleShortVersionString"] as? String ?? "?"
        let b = info?["CFBundleVersion"] as? String ?? "?"
        return "\(v) (\(b))"
    }
}

/// A gear button that opens the settings sheet.
struct SettingsButton: View {
    @State private var shown = false

    var body: some View {
        Button { shown = true } label: { Label("Settings", systemImage: "gearshape") }
            .sheet(isPresented: $shown) { SettingsView() }
    }
}
