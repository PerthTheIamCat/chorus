import Combine
import SwiftUI

/// Every app shortcut, in one place. Each key combo has exactly one meaning
/// and lives on a menu item, so the menu bar doubles as the shortcut list.
/// Views subscribe to `AppCommandCenter.shared.fire` instead of registering
/// their own `.keyboardShortcut` — two registrations of one combo is how
/// ⇧⌘E, ⌘↩ and Esc ended up meaning two things at once.
///
/// Esc is deliberately *not* a menu equivalent: a menu item would swallow
/// it from sheets and the composer's completion popup. Its one meaning is
/// "close the open file" (code viewer), registered on that view's button.
enum AppCommand: Equatable {
    case newSession
    case settings
    case commandPalette
    case searchSessions
    case toggleSidebar
    case toggleExplorer
    case toggleInspector
    case inspectorTab(Int)
    case toggleOrchestrator
    case toggleLivePreview
    case toggleTerminal
    case toggleFocusMode
    /// Send, then open a new session while this one works.
    case sendAndNew
    case openSession(Int)
    case nextWaiting
    case stop
    case chooseModel
    case nextEffort
    case compareAgents
    case sendReview
    case openInEditor
    case systemMonitor

    /// Every command, for the uniqueness test and anyone listing shortcuts.
    static var all: [AppCommand] {
        [.newSession, .settings, .commandPalette, .searchSessions,
         .toggleSidebar, .toggleExplorer, .toggleInspector]
            + PanelTab.allCases.indices.map { .inspectorTab($0) }
            + [.toggleOrchestrator, .toggleLivePreview, .toggleTerminal, .toggleFocusMode,
               .sendAndNew, .nextWaiting, .stop, .chooseModel, .nextEffort, .compareAgents, .sendReview, .openInEditor, .systemMonitor]
            + (0..<9).map { .openSession($0) }
    }

    /// The one key combo for each command. The menu reads this table, so a
    /// combo cannot be bound twice without the test noticing.
    var shortcut: KeyboardShortcut {
        switch self {
        case .newSession: KeyboardShortcut("n", modifiers: .command)
        case .settings: KeyboardShortcut(",", modifiers: .command)
        case .commandPalette: KeyboardShortcut("k", modifiers: .command)
        // ⇧⌘F, not ⌘F: plain ⌘F stays Find inside text views.
        case .searchSessions: KeyboardShortcut("f", modifiers: [.command, .shift])
        case .toggleSidebar: KeyboardShortcut("s", modifiers: [.command, .control])
        case .toggleExplorer: KeyboardShortcut("b", modifiers: .command)
        case .toggleInspector: KeyboardShortcut("i", modifiers: [.command, .option])
        case .inspectorTab(let i): KeyboardShortcut(KeyEquivalent(Character("\(i + 1)")), modifiers: [.command, .option])
        case .toggleOrchestrator: KeyboardShortcut("o", modifiers: [.command, .option])
        case .toggleLivePreview: KeyboardShortcut("p", modifiers: [.command, .option])
        // ⌃` (not ⌘`): ⌘` is the system's "cycle windows".
        case .toggleTerminal: KeyboardShortcut("`", modifiers: .control)
        case .toggleFocusMode: KeyboardShortcut("m", modifiers: [.command, .shift])
        case .sendAndNew: KeyboardShortcut(.return, modifiers: .command)
        case .openSession(let i): KeyboardShortcut(KeyEquivalent(Character("\(i + 1)")), modifiers: .command)
        case .nextWaiting: KeyboardShortcut("j", modifiers: .command)
        case .stop: KeyboardShortcut(".", modifiers: .command)
        case .chooseModel: KeyboardShortcut("i", modifiers: [.command, .shift])
        case .nextEffort: KeyboardShortcut("e", modifiers: [.command, .shift])
        case .compareAgents: KeyboardShortcut("k", modifiers: [.command, .shift])
        case .sendReview: KeyboardShortcut(.return, modifiers: [.command, .shift])
        case .openInEditor: KeyboardShortcut("e", modifiers: [.command, .option])
        // Placed above Minimize in the Window menu so it wins over the
        // system's ⌥⌘M "Minimize All" alternate.
        case .systemMonitor: KeyboardShortcut("m", modifiers: [.command, .option])
        }
    }
}


/// Bridge between the menu bar (a `Commands`, outside the view tree) and the
/// window's views. ContentView mirrors the few flags the menu needs to grey
/// items out; it holds no logic of its own.
@MainActor
final class AppCommandCenter: ObservableObject {
    static let shared = AppCommandCenter()

    @Published var hasSession = false
    @Published var canCompare = false
    @Published var busy = false
    /// Sessions that cannot go on without the person.
    @Published var waiting = 0
    @Published var fileOpen = false
    @Published var reviewVisible = false
    @Published var focusMode = false

    let fire = PassthroughSubject<AppCommand, Never>()

    func send(_ command: AppCommand) { fire.send(command) }
}

struct ChorusCommands: Commands {
    @ObservedObject var center: AppCommandCenter

    var body: some Commands {
        CommandGroup(before: .windowSize) {
            Button("System Monitor") { center.send(.systemMonitor) }
                .keyboardShortcut(AppCommand.systemMonitor.shortcut)
            Divider()
        }

        CommandGroup(replacing: .newItem) {
            Button("New Session") { center.send(.newSession) }
                .keyboardShortcut(AppCommand.newSession.shortcut)
        }

        CommandGroup(after: .textEditing) {
            Divider()
            Button("Search All Sessions…") { center.send(.searchSessions) }
                .keyboardShortcut(AppCommand.searchSessions.shortcut)
        }

        CommandGroup(before: .toolbar) {
            Button("Command Palette…") { center.send(.commandPalette) }
                .keyboardShortcut(AppCommand.commandPalette.shortcut)
            Divider()
            Button("Toggle Projects Sidebar") { center.send(.toggleSidebar) }
                .keyboardShortcut(AppCommand.toggleSidebar.shortcut)
            Button("Toggle Files") { center.send(.toggleExplorer) }
                .keyboardShortcut(AppCommand.toggleExplorer.shortcut)
            Button("Toggle Side Panel") { center.send(.toggleInspector) }
                .keyboardShortcut(AppCommand.toggleInspector.shortcut)
            Menu("Side Panel Tab") {
                ForEach(Array(PanelTab.allCases.enumerated()), id: \.offset) { i, tab in
                    Button(tab.title) { center.send(.inspectorTab(i)) }
                        .keyboardShortcut(AppCommand.inspectorTab(i).shortcut)
                }
            }
            Divider()
            Button("Sub-agents") { center.send(.toggleOrchestrator) }
                .keyboardShortcut(AppCommand.toggleOrchestrator.shortcut)
            Button("Live Preview") { center.send(.toggleLivePreview) }
                .keyboardShortcut(AppCommand.toggleLivePreview.shortcut)
            Button("Toggle Terminal") { center.send(.toggleTerminal) }
                .keyboardShortcut(AppCommand.toggleTerminal.shortcut)
            Button(center.focusMode ? "Exit Focus Mode" : "Focus Mode") { center.send(.toggleFocusMode) }
                .keyboardShortcut(AppCommand.toggleFocusMode.shortcut)
            Divider()
        }

        CommandMenu("Session") {
            Button("Next Session Waiting for You") { center.send(.nextWaiting) }
                .keyboardShortcut(AppCommand.nextWaiting.shortcut)
                .disabled(center.waiting == 0)
            Divider()
            ForEach(0..<9) { i in
                Button("Session \(i + 1)") { center.send(.openSession(i)) }
                    .keyboardShortcut(AppCommand.openSession(i).shortcut)
            }
        }

        CommandMenu("Chat") {
            Button("Send and Start New Session") { center.send(.sendAndNew) }
                .keyboardShortcut(AppCommand.sendAndNew.shortcut)
                .disabled(!center.hasSession)
            Button("Stop Turn") { center.send(.stop) }
                .keyboardShortcut(AppCommand.stop.shortcut)
                .disabled(!center.busy)
            Divider()
            Button("Choose Agent and Model…") { center.send(.chooseModel) }
                .keyboardShortcut(AppCommand.chooseModel.shortcut)
            Button("Next Thinking Level") { center.send(.nextEffort) }
                .keyboardShortcut(AppCommand.nextEffort.shortcut)
            Button("Compare Agents…") { center.send(.compareAgents) }
                .keyboardShortcut(AppCommand.compareAgents.shortcut)
                .disabled(!center.canCompare || center.busy)
            Divider()
            Button("Send Review Comments to Agent") { center.send(.sendReview) }
                .keyboardShortcut(AppCommand.sendReview.shortcut)
                .disabled(!center.reviewVisible)
            Button("Open File in External Editor") { center.send(.openInEditor) }
                .keyboardShortcut(AppCommand.openInEditor.shortcut)
                .disabled(!center.fileOpen)
        }
    }
}
