import AppKit
import UserNotifications

/// The system notification for "a turn finished while Chorus was in the
/// background" — the point of running several agents is not watching them.
enum TurnNotice {
    /// Title and body for a finished turn: the failure if there was one,
    /// otherwise the first line of the agent's last message.
    static func content(lastError: String?, lastReply: String?, agent: String?) -> (title: String, body: String) {
        let who = agent.map { " · \($0)" } ?? ""
        if let err = lastError?.trimmingCharacters(in: .whitespacesAndNewlines), !err.isEmpty {
            return ("Chorus: งานไม่สำเร็จ\(who)", firstLine(err))
        }
        let reply = firstLine(lastReply ?? "")
        return ("Chorus: งานเสร็จแล้ว\(who)", reply.isEmpty ? "agent ตอบเสร็จแล้ว" : reply)
    }

    static func firstLine(_ text: String, limit: Int = 140) -> String {
        let line = text.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .first { !$0.isEmpty } ?? ""
        return line.count > limit ? String(line.prefix(limit - 1)) + "…" : line
    }

    /// Posts only from the .app (anything else has no bundle proxy and
    /// UNUserNotificationCenter raises) and only while Chorus is not frontmost.
    /// Clicking it opens `session`.
    @MainActor
    static func post(id: String, title: String, body: String, session: SessionRuntime) {
        guard Bundle.main.bundleURL.pathExtension == "app" else { return }
        let target: [String: Any] = ["folder": session.folder, "session": session.sessionID]
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, error in
            if let error { NSLog("chorus: notification permission failed: \(error)") }
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = .default
            content.userInfo = target
            center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil)) { error in
                if let error { NSLog("chorus: notification not delivered: \(error)") }
            }
        }
    }
}

/// Clicking a Chorus notification brings the app forward, at the session it is about.
final class NotificationClickHandler: NSObject, UNUserNotificationCenterDelegate {
    static let shared = NotificationClickHandler()
    @MainActor var open: ((SessionKey) -> Void)?

    func userNotificationCenter(_ center: UNUserNotificationCenter,
                                didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        let info = response.notification.request.content.userInfo
        let key = (info["folder"] as? String).flatMap { f in
            (info["session"] as? Int64).flatMap { $0 >= 0 ? SessionKey(folder: f, id: $0) : nil }
        }
        DispatchQueue.main.async {
            NSApp.activate(ignoringOtherApps: true)
            if let key { self.open?(key) }
        }
        completionHandler()
    }
}
