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
    @Environment(\.scenePhase) private var phase
    @State private var nearby = Nearby()
    @State private var asking: Nearby.Mac?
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
                    Text("เปิด Chorus บน Mac ที่ต่อ Wi-Fi เดียวกัน แล้วเปิดสวิตช์ที่ ตั้งค่า › มือถือ")
                        .multilineTextAlignment(.center).foregroundStyle(.secondary)
                    macs
                    if let error { Text(error).foregroundStyle(.red).multilineTextAlignment(.center) }
                    Divider()
                    Text("หา Mac ไม่เจอ").font(.subheadline).foregroundStyle(.secondary)
                    Button { scanning = true } label: {
                        Label("สแกนรหัส QR", systemImage: "qrcode.viewfinder").frame(maxWidth: .infinity)
                    }.buttonStyle(.bordered).controlSize(.large)
                    SecureField("วางลิงก์ chorus://pair", text: $link)
                        .textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .padding().background(.quaternary, in: .rect(cornerRadius: 12))
                        .onSubmit { connect(link) }
                    Button("เชื่อมต่อ") { connect(link) }
                        .buttonStyle(.bordered).controlSize(.large).disabled(link.isEmpty)
                    if busy { ProgressView("กำลังเชื่อมต่อ") }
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
            .sheet(item: $asking) { mac in
                KnockView(mac: mac) { result in
                    asking = nil
                    switch result {
                    case .success(let pairing): keep(pairing)
                    case .failure(let e): error = Self.text(e)
                    }
                }
            }
            // Coming back from Settings may bring the permission.
            .onChange(of: phase, initial: true) { _, phase in
                if phase == .active { nearby.start() } else if phase == .background { nearby.stop() }
            }
            .onDisappear { nearby.stop() }
        }
    }

    @ViewBuilder private var macs: some View {
        if nearby.denied {
            VStack(spacing: 10) {
                Text("ยังไม่ได้อนุญาตให้ Chorus หาเครื่องในเครือข่าย").multilineTextAlignment(.center)
                Button("เปิดการตั้งค่า") {
                    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                }
            }
        } else if nearby.macs.isEmpty {
            ProgressView("กำลังหา Mac ในเครือข่ายนี้")
        } else {
            VStack(spacing: 10) {
                ForEach(nearby.macs) { mac in
                    Button { error = nil; asking = mac } label: {
                        HStack {
                            Image(systemName: "laptopcomputer").accessibilityHidden(true)
                            Text(verbatim: mac.name).lineLimit(2).multilineTextAlignment(.leading)
                            Spacer(minLength: 8)
                            Image(systemName: "chevron.forward").font(.footnote).accessibilityHidden(true)
                        }
                        .padding(.vertical, 6)
                    }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                    .accessibilityHint("ขอเชื่อมกับ Mac เครื่องนี้")
                }
            }
        }
    }

    private func connect(_ value: String) {
        guard !busy else { return }
        busy = true
        error = nil
        Task {
            defer { busy = false }
            do { keep(try await API.pair(value, device: UIDevice.current.model)) }
            catch { self.error = Self.text(error) }
        }
    }

    private func keep(_ pairing: Pairing) {
        do {
            try Keychain.save(pairing)
            link = ""
            paired(pairing)
        } catch { self.error = Self.text(error) }
    }

    private static func text(_ error: any Error) -> String? {
        if error is CancellationError { return nil }
        return (error as? LocalizedError)?.errorDescription ?? "ติดต่อ Mac ไม่ได้"
    }
}

/// The digits, until both screens said yes: allowed there, and the same here.
private struct KnockView: View {
    let mac: Nearby.Mac
    let done: (Result<Pairing, any Error>) -> Void
    @State private var code: String?
    @State private var same = false
    @State private var allowed: Pairing?

    var body: some View {
        VStack(spacing: 20) {
            Text(verbatim: mac.name).font(.title2.bold()).multilineTextAlignment(.center)
            if let code {
                Text(verbatim: "\(code.prefix(3)) \(code.suffix(3))")
                    .font(.system(.largeTitle, design: .rounded, weight: .semibold)).monospacedDigit()
                    .accessibilityLabel(code.map(String.init).joined(separator: " "))
                Text("ดูเลขบนจอ Mac ถ้าตรงกัน กดอนุญาตที่ Mac แล้วกดปุ่มด้านล่าง")
                    .multilineTextAlignment(.center).foregroundStyle(.secondary)
                Button { same = true; finish() } label: { Text("เลขตรงกัน").frame(maxWidth: .infinity) }
                    .buttonStyle(.borderedProminent).controlSize(.large).disabled(same)
                if same && allowed == nil { ProgressView("รอกดอนุญาตบน Mac") }
            } else {
                ProgressView("กำลังติดต่อ Mac")
            }
            Button("ยกเลิก", role: .cancel) { done(.failure(CancellationError())) }.controlSize(.large)
        }
        .padding(28).frame(maxWidth: 480)
        .presentationDetents([.medium, .large])
        .interactiveDismissDisabled()
        .task {
            do {
                let base = try await Nearby.address(of: mac.endpoint)
                allowed = try await Knock(base).pair(device: UIDevice.current.model) { code = $0 }
                finish()
            } catch {
                if !Task.isCancelled { done(.failure(error)) }
            }
        }
    }

    private func finish() {
        if same, let allowed { done(.success(allowed)) }
    }
}
