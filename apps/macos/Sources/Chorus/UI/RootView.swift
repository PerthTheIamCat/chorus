import AppKit
import SwiftUI

// The main window: projects on the left, the conversation in the middle, and a
// side panel for what the work produced (changes · files · preview ·
// sub-agents). Native structure — NavigationSplitView, a unified toolbar,
// `.inspector` — drawn in the Chorus palette. Every decision lives in
// `ShellModel` → `Engine` → Rust; this file only lays things out and routes
// menu commands.

struct RootView: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @State private var columns: NavigationSplitViewVisibility = .all
    @State private var tool: ShellTool?
    @Environment(\.openSettings) private var openSettingsWindow

    var body: some View {
        NavigationSplitView(columnVisibility: $columns) {
            SidebarView(projects: shell.projects)
                .navigationSplitViewColumnWidth(min: 230, ideal: 252, max: 360)
        } detail: {
            VStack(spacing: 0) {
                if shell.workspace.isEmpty && shell.projects.projects.isEmpty { WelcomeView() } else { ConversationView() }
                if shell.showTerminal, !shell.workspace.isEmpty {
                    Hairline()
                    TerminalDrawer(workspace: engine.current.workdir)
                        .frame(height: 220)
                        .transition(.move(edge: .bottom))
                }
            }
            .pane(Palette.window)
            .inspector(isPresented: $shell.showPanel) {
                SidePanel()
                    .inspectorColumnWidth(min: 320, ideal: 440, max: 900)
            }
        }
        .navigationTitle(title)
        .navigationSubtitle(subtitle)
        .toolbar { toolbar }
        .toolbarBackground(Palette.window, for: .windowToolbar)
        .frame(minWidth: 900, minHeight: 600)
        .background(Palette.window)
        .tint(Palette.accent)
        .onAppear {
            shell.start()
            NotificationClickHandler.shared.open = { shell.open($0) }
            AppControlOverlay.shared.start(engine: engine)
            syncCommands()
            NSApp.setActivationPolicy(.regular)
            NSApp.activate(ignoringOtherApps: true)
        }
        .onChange(of: engine.current.workdir) { _, w in shell.fileIndex.load(w) }
        .onChange(of: engine.sessionID) { _, _ in syncCommands() }
        .onChange(of: engine.busy) { _, _ in syncCommands() }
        .onChange(of: engine.draft != nil) { _, _ in syncCommands() }
        .onChange(of: engine.current.notes) { _, _ in syncCommands() }
        .onChange(of: engine.attention) { _, waiting in
            NSApp.dockTile.badgeLabel = waiting.isEmpty ? nil : "\(waiting.count)"
            syncCommands()
        }
        .onChange(of: engine.diffFiles.isEmpty) { _, none in if !none { shell.offerPanel(.changes) } }
        .onReceive(engine.current.browser.$opened.dropFirst()) { _ in shell.offerPanel(.preview) }
        .onChange(of: engine.current.subagents.isEmpty) { _, none in if !none { shell.offerPanel(.subagents) } }
        .onChange(of: engine.agents) { _, _ in shell.syncModel(); engine.refreshModels() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            engine.loadAgents()
        }
        .onReceive(Timer.publish(every: 4, on: .main, in: .common).autoconnect()) { _ in
            // The one on screen, and any project with an agent at work.
            var dbs = Set(engine.runtimes.filter(\.busy).map(\.db))
            if engine.sessionID >= 0 { dbs.insert(engine.db) }
            dbs.forEach(engine.loadSubagents)
        }
        .onReceive(AppCommandCenter.shared.fire) { handle($0) }
        .overlay {
            if shell.showPalette {
                CommandPalette { shell.showPalette = false } openTool: { tool = $0 }
            }
        }
        .sheet(isPresented: $engine.showMemoryCenter) { MemoryCenterView() }
        .sheet(isPresented: $shell.showHandoff) { HandoffSheet() }
        .sheet(isPresented: $shell.showSearch) { SearchSheet() }
        .sheet(isPresented: $shell.showShip) { ShipSheet() }
        .sheet(isPresented: $shell.confirmCompare) { CompareConfirmSheet() }
        .sheet(isPresented: Binding(get: { shell.compareOutput != nil }, set: { if !$0 { shell.compareOutput = nil } })) {
            CompareSheet(json: shell.compareOutput ?? "")
        }
        .sheet(item: $shell.pendingRoute) { RouteReviewSheet(proposal: $0) }
        .sheet(item: $tool) { ToolWindow(tool: $0) }
        .sheet(item: $engine.pendingSecret) { SecretSheet(request: $0) }
        .confirmationDialog(
            "ลบ session นี้?",
            isPresented: Binding(get: { shell.pendingDelete != nil }, set: { if !$0 { shell.pendingDelete = nil } }),
            presenting: shell.pendingDelete
        ) { d in
            Button("ลบถาวร", role: .destructive) {
                engine.deleteSession(db: shell.dbPath(for: d.folder), id: d.session.id, force: true)
                shell.pendingDelete = nil
            }
            Button("ยกเลิก", role: .cancel) { shell.pendingDelete = nil }
        } message: { d in
            Text("“\(shell.title(of: d.session))” และประวัติทั้งหมดจะหายถาวร \(d.loss)")
        }
    }

    /// Buttons anywhere ask for Settings through the command center; the root
    /// opens it with `openSettings`. The old `showSettingsWindow:` selector is
    /// ignored on macOS 14+ (Apple only honours SettingsLink/openSettings).
    static func openSettings() {
        AppCommandCenter.shared.send(.settings)
    }

    // MARK: title and toolbar

    private var title: String {
        if engine.sessionID < 0 { return engine.draft != nil ? "session ใหม่" : "Chorus" }
        return shell.sessions(in: shell.workspace).first { $0.id == engine.sessionID }.map(shell.title(of:))
            ?? "session \(engine.sessionID)"
    }

    /// The folder, and whether this session works in its own copy of it.
    private var subtitle: String {
        guard !shell.workspace.isEmpty else { return "" }
        var parts = [(shell.workspace as NSString).lastPathComponent]
        if engine.copyPath != nil { parts.append("สำเนาแยก") }
        return parts.joined(separator: " · ")
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        // Without it macOS packs the buttons right behind the title.
        ToolbarItem(placement: .primaryAction) { Spacer() }
        ToolbarItemGroup(placement: .primaryAction) {
            Menu {
                Button { shell.showHandoff = true } label: { Label("ส่งงานต่อให้ agent อื่น…", systemImage: "arrow.left.arrow.right") }
                    .disabled(engine.sessionID < 0 || engine.agents.filter(\.ready).count < 2)
                Button { shell.runCompare() } label: { Label("เทียบ agent… (⇧⌘K)", systemImage: "rectangle.split.2x1") }
                    .disabled(engine.agents.filter(\.ready).count < 2 || !shell.canCompare || shell.comparing)
                Button { open(.ship) } label: { Label("Commit…", systemImage: ShellTool.ship.symbol) }
                    .disabled(shell.workspace.isEmpty)
                Divider()
                Button { withAnimation(.snappy) { shell.showTerminal.toggle() } } label: {
                    Label(shell.showTerminal ? "ซ่อนเทอร์มินัล (⌃`)" : "เทอร์มินัล (⌃`)", systemImage: "terminal")
                }
                .disabled(shell.workspace.isEmpty)
                Button { engine.showMemoryCenter = true } label: { Label("ความจำ…", systemImage: "brain") }
                    .disabled(engine.switching)
                Button { open(.search) } label: { Label("ค้นทุก session… (⇧⌘F)", systemImage: "magnifyingglass") }
                Button { open(.monitor) } label: { Label("การใช้เครื่อง (⌥⌘M)", systemImage: ShellTool.monitor.symbol) }
                Divider()
                Button { RootView.openSettings() } label: { Label("ตั้งค่า… (⌘,)", systemImage: "gearshape") }
            } label: {
                Label("เพิ่มเติม", systemImage: "ellipsis.circle")
            }
            .help("ส่งงานต่อ · เทียบ · Commit · เทอร์มินัล · ความจำ")

            Button { shell.showPanel.toggle() } label: {
                Label("แผงขวา", systemImage: "sidebar.right")
                    .overlay(alignment: .topTrailing) {
                        if !shell.showPanel && !engine.pending.isEmpty {
                            Circle().fill(Palette.warn).frame(width: 7, height: 7).offset(x: 3, y: -2)
                        }
                    }
            }
            .help("แผงขวา: สรุปงานของ session นี้ (⌥⌘I)")
        }
    }

    private func open(_ t: ShellTool) {
        if t == .search { shell.showSearch = true } else { tool = t }
    }

    private func syncCommands() {
        let c = AppCommandCenter.shared
        c.hasSession = engine.sessionID >= 0 || engine.draft != nil
        c.busy = engine.busy
        c.waiting = engine.attention.count
        c.reviewVisible = !engine.current.notes.comments.isEmpty
        c.canCompare = shell.canCompare && engine.agents.filter(\.ready).count > 1
    }

    private func handle(_ c: AppCommand) {
        switch c {
        case .newSession: shell.newSession()
        case .settings: openSettingsWindow()
        case .toggleSidebar: columns = columns == .detailOnly ? .all : .detailOnly
        case .toggleInspector: shell.showPanel.toggle()
        case .inspectorTab(let i):
            if PanelTab.allCases.indices.contains(i) { shell.openPanel(PanelTab.allCases[i]) }
        case .toggleExplorer: shell.togglePanel(.files)
        case .toggleTerminal: withAnimation(.snappy) { shell.showTerminal.toggle() }
        case .toggleLivePreview: shell.togglePanel(.preview)
        case .toggleOrchestrator: shell.togglePanel(.subagents)
        case .searchSessions: shell.showSearch = true
        case .systemMonitor: tool = .monitor
        case .commandPalette: shell.showPalette.toggle()
        case .compareAgents: shell.runCompare()
        case .stop: shell.stop()
        case .sendAndNew: shell.send(thenNew: true)
        case .openSession(let i): shell.openVisible(i)
        case .nextWaiting: shell.openNextWaiting()
        case .chooseModel: shell.showPalette = true
        case .nextEffort: shell.cycleEffort()
        case .sendReview: shell.sendReview()
        // Only the conversation; the panel comes back with the sidebar.
        case .toggleFocusMode:
            let c = AppCommandCenter.shared
            c.focusMode.toggle()
            withAnimation(.snappy) {
                columns = c.focusMode ? .detailOnly : .all
                if c.focusMode { shell.showPanel = false; shell.showTerminal = false }
            }
        }
    }
}

/// Kept so model code that predates the redesign can still open Settings.
enum ShellRoot {
    static func openSettings() { RootView.openSettings() }
    static func openSettingsCompat() { RootView.openSettings() }
}

/// Things that open in their own sheet.
enum ShellTool: String, Identifiable {
    case ship, terminal, search, monitor
    var id: String { rawValue }

    var title: String {
        switch self {
        case .ship: "Commit"
        case .terminal: "เทอร์มินัล"
        case .search: "ค้นทุก session"
        case .monitor: "การใช้เครื่อง"
        }
    }

    var symbol: String {
        switch self {
        case .ship: "arrow.triangle.branch"
        case .terminal: "terminal"
        case .search: "magnifyingglass"
        case .monitor: "gauge.with.dots.needle.50percent"
        }
    }
}

/// A sheet hosting one tool, with the design's header (title + close).
struct ToolWindow: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @Environment(\.dismiss) private var dismiss
    let tool: ShellTool

    var body: some View {
        switch tool {
        case .ship:
            ShipSheet()
        case .terminal:
            VStack(spacing: 0) {
                SheetHeader(title: tool.title) { dismiss() }
                TerminalDrawer(workspace: engine.current.workdir)
            }
            .frame(minWidth: 760, minHeight: 480)
        case .search:
            SearchSheet()
        case .monitor:
            VStack(spacing: 0) {
                SheetHeader(title: tool.title) { dismiss() }
                MonitorTool()
            }
            .frame(minWidth: 900, idealWidth: 1000, minHeight: 600, idealHeight: 680)
            .background(Palette.window)
        }
    }
}

/// Title + subtitle + close button, the top of every sheet in the design.
struct SheetHeader: View {
    let title: String
    var subtitle: String?
    let close: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 18, weight: .semibold))
                if let subtitle { Text(subtitle).font(Typo.small).foregroundStyle(Palette.text3) }
            }
            Spacer()
            Button(action: close) { Image(systemName: "xmark") }
                .buttonStyle(IconButtonStyle())
                .keyboardShortcut(.cancelAction)
                .accessibilityLabel("ปิด")
        }
        .padding(.horizontal, 20).padding(.top, 18).padding(.bottom, 12)
    }
}
