import Foundation

/// What the person has typed, attached, queued and chosen for one session.
/// It belongs to the session, so a half-written message is still there after
/// looking at another one, and a queued message goes to the session it was
/// written in.
@MainActor
final class Composer: ObservableObject {
    @Published var text = "" {
        didSet { if oldValue.isEmpty && !text.isEmpty { onFirstKeystroke() } }
    }
    /// The earliest moment we know a turn is coming (`ShellModel.warmUp`).
    var onFirstKeystroke: () -> Void = {}
    /// ⏎ came while the session was being created; the value is `thenNew`.
    var sendWhenOpen: Bool?
    @Published var hint: String?
    @Published var attachments: [DraftAttachment] = []
    @Published var importing = 0
    struct Queued { let send: ShellModel.PendingSend }
    @Published var queued: [Queued] = []

    // Who answers. A new session starts from the choice on screen.
    @Published var model = ""
    /// Auto route, Orchestra, or the model picked by hand. Defaults to the
    /// model picked by hand: what the picker shows is what runs, with no
    /// router round trip before the first token.
    @Published var sessionMode: SessionMode = SessionMode(
        rawValue: UserDefaults.standard.string(forKey: SettingsKey.defaultMode) ?? "manual") ?? .manual
    @Published var routeStatus: RouteStatus?
    @Published var pendingRoute: ShellModel.PendingRoute?
    @Published var reviewModel = ""
    @Published var routingInProgress = false
    @Published var lastPrompt = ""
    @Published var planNext = false
    /// The side panel already opened itself once for this session.
    var panelOffered = false

    /// What the preview page of the side panel shows for this session.
    @Published var previewTarget: PreviewTarget?

    // Compare.
    @Published var comparing = false
    @Published var compareOutput: String?

    @Published var memoryChatRequest: MemoryChatRequest?
    var memoryChatDraftID: UInt64?

    init() {}

    init(like other: Composer) {
        model = other.model
        sessionMode = other.sessionMode
    }

    /// Nothing here to lose.
    var isEmpty: Bool {
        text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && attachments.isEmpty && !pinsSession
    }

    /// Work that needs the session to stay open.
    var pinsSession: Bool {
        importing > 0 || !queued.isEmpty || routingInProgress || pendingRoute != nil || comparing || compareOutput != nil
    }
}
