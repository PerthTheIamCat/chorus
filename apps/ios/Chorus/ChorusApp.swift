import SwiftUI

@main
struct ChorusApp: App {
    @State private var connection: Connection?
    @State private var error: String?
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let connection {
                    SessionsView(unpair: unpair)
                        .environment(connection)
                        .task(id: connection.refreshID) { await connection.refresh() }
                        .task(id: phase == .active ? connection.streamID : nil) {
                            if phase == .active { await connection.watch() }
                        }
                        .onChange(of: connection.expired) { _, expired in
                            if expired { unpair(); error = error ?? APIError.unauthorized.errorDescription }
                        }
                } else {
                    PairView(error: $error) { connection = Connection($0) }
                }
            }
            .tint(Color(red: 108/255, green: 92/255, blue: 231/255))
            .environment(\.locale, Locale(identifier: "th_TH"))
            .task {
                do { if let stored = try Keychain.load() { connection = Connection(stored) } }
                catch { self.error = error.localizedDescription }
            }
        }
    }

    private func unpair() {
        connection = nil
        do { try Keychain.remove(); error = nil }
        catch { self.error = error.localizedDescription }
    }
}

private struct PairView: View {
    @Binding var error: String?
    let paired: (Pairing) -> Void
    @State private var link = ""
    @State private var scanning = false
    @State private var busy = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 20) {
                    Image(systemName: "macbook.and.iphone")
                        .font(.largeTitle).imageScale(.large).foregroundStyle(.tint).accessibilityHidden(true)
                    Text("เชื่อมกับ Mac").font(.largeTitle.bold()).accessibilityAddTraits(.isHeader)
                    Text("เปิด Chorus บน Mac แล้วสแกนรหัส QR หรือวางลิงก์เชื่อมต่อ")
                        .multilineTextAlignment(.center).foregroundStyle(.secondary)
                    Button { scanning = true } label: {
                        Label("สแกนรหัส QR", systemImage: "qrcode.viewfinder").frame(maxWidth: .infinity)
                    }.buttonStyle(.borderedProminent).controlSize(.large)
                    Divider()
                    SecureField("วางลิงก์ chorus://pair", text: $link)
                        .textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .padding().background(.quaternary, in: .rect(cornerRadius: 12))
                        .onSubmit { connect(link) }
                    Button("เชื่อมต่อ") { connect(link) }
                        .buttonStyle(.bordered).controlSize(.large).disabled(link.isEmpty)
                    if busy { ProgressView("กำลังเชื่อมต่อ") }
                    if let error { Text(error).foregroundStyle(.red) }
                }
                .disabled(busy).frame(maxWidth: 480).padding(28).padding(.top, 40)
                .frame(maxWidth: .infinity)
            }
            .navigationTitle("Chorus").navigationBarTitleDisplayMode(.inline)
            // From the Camera app or a link. Filled in, not used: the person
            // presses connect, so another app cannot pair this phone.
            .onOpenURL { link = $0.absoluteString }
            .sheet(isPresented: $scanning) {
                QRScanner { value in scanning = false; connect(value) }
            }
        }
    }

    private func connect(_ value: String) {
        guard !busy else { return }
        busy = true
        error = nil
        Task {
            defer { busy = false }
            do {
                let result = try await API.pair(value, device: UIDevice.current.model)
                try Keychain.save(result)
                link = ""
                paired(result)
            } catch {
                self.error = (error as? LocalizedError)?.errorDescription ?? "ติดต่อ Mac ไม่ได้"
            }
        }
    }
}
