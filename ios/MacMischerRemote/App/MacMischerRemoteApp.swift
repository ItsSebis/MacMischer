import SwiftUI

@main
struct MacMischerRemoteApp: App {
    @State private var model = AppModel()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .preferredColorScheme(.dark) // like the web remote: dark for dim stages
                .onAppear { model.start() }
        }
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        @Bindable var model = model
        Group {
            if case .connected = model.phase {
                ConnectedView()
            } else {
                ServerListView()
            }
        }
        .sheet(isPresented: needsPin) { PinView() }
        .onChange(of: scenePhase) { _, p in
            // .inactive (Control Center, a call banner) keeps the socket.
            if p == .background { model.scene(active: false) }
            if p == .active { model.scene(active: true) }
        }
        .alert("Mixer", isPresented: hasMessage, presenting: model.message) { _ in
            Button("OK") { model.message = nil }
        } message: { Text($0) }
    }

    private var needsPin: Binding<Bool> {
        Binding(
            get: { if case .needsPin = model.phase { true } else { false } },
            set: { shown in if !shown, case .needsPin = model.phase { model.disconnect() } }
        )
    }

    private var hasMessage: Binding<Bool> {
        Binding(get: { model.message != nil }, set: { if !$0 { model.message = nil } })
    }
}

struct PinView: View {
    @Environment(AppModel.self) private var model
    @State private var pin = ""
    @FocusState private var focused: Bool

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    SecureField("PIN", text: $pin)
                        .keyboardType(.numberPad)
                        .textContentType(.oneTimeCode)
                        .focused($focused)
                        .onSubmit(submit)
                } footer: {
                    if case .needsPin(_, let wrong) = model.phase, wrong {
                        Text("Wrong PIN. Try again.").foregroundStyle(.red)
                    } else {
                        Text("The PIN is set in MacMischer → Settings → Remote.")
                    }
                }
            }
            .navigationTitle(model.server?.name ?? "PIN")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { model.disconnect() } }
                ToolbarItem(placement: .confirmationAction) { Button("Connect", action: submit).disabled(pin.isEmpty) }
            }
            .onAppear { focused = true }
        }
        .presentationDetents([.medium])
    }

    private func submit() {
        guard !pin.isEmpty else { return }
        model.submitPin(pin)
        pin = ""
    }
}
