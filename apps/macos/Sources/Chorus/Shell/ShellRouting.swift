import AppKit
import SwiftUI

// Everything between "the person pressed send" and "an agent starts": Auto
// route, Orchestra, the confirm-the-route sheet, compare, and the command
// palette entries. The decisions themselves are Rust's (`proposeRoute`,
// `sendOrchestra`, `compare`); this only gathers the inputs and shows the
// answer (CLAUDE.md 2.3).

extension ShellModel {
    private var defaults: UserDefaults { .standard }

    // MARK: Auto route and Orchestra

    func routeOrDispatch(_ send: PendingSend, _ rt: SessionRuntime) {
        let c = rt.composer
        if !c.planNext && c.sessionMode == .orchestra && !send.explicitAgent {
            // Rust picks the lead and its backup, and runs it read-only.
            c.lastPrompt = send.text
            rt.sendOrchestra(
                send.text,
                primary: defaults.string(forKey: SettingsKey.orchestratorModel) ?? "",
                backup: defaults.string(forKey: SettingsKey.orchestratorBackup) ?? "",
                concurrency: defaults.object(forKey: SettingsKey.orchestraConcurrency) as? Int ?? 3,
                maxChildren: defaults.object(forKey: SettingsKey.orchestraMaxChildren) as? Int ?? 10,
                maxMinutes: defaults.object(forKey: SettingsKey.orchestraMaxMinutes) as? Int ?? 30,
                level: 2,
                attachments: send.attachments)
            return
        }
        guard c.sessionMode == .autoRoute, !send.explicitAgent else {
            engine.recordLearnedRoute(
                workspace: rt.folder, prompt: send.text, model: send.model,
                agent: agent(for: send.model)?.id ?? "agent",
                reason: send.explicitAgent ? "ผู้ใช้ระบุ agent เจาะจง" : "ผู้ใช้เลือกโมเดลเองโดยตรง", preset: rt.routePreset)
            dispatch(send.model, send.text, in: rt, attachments: send.attachments)
            return
        }
        autoRouteAndDispatch(send, rt)
    }

    private func autoRouteAndDispatch(_ send: PendingSend, _ rt: SessionRuntime) {
        let c = rt.composer
        let routerModel = defaults.string(forKey: "chorus.routerModel") ?? "chorus-openthai-systemone:0.8b"
        let integrations = engine.catalog.filter(\.isEnabledForProject).map(\.id)
        let candidates = engine.agents.filter(\.ready).flatMap { agent in
            agent.models.map { choice -> [String: Any] in
                ["id": "\(agent.id):\(choice.id)", "agent": agent.id,
                 "model": ModelID(choice.id).base,
                 "effort": ModelID(choice.id).effort ?? "default",
                 "ready": true, "media_types": ["text/*", "image/*"],
                 "integrations": integrations]
            }
        }
        let task: [String: Any] = [
            "text": send.text,
            "attachments": [] as [Any],
            "enabled_integrations": integrations, "required_integrations": [] as [Any],
        ]
        guard let taskData = try? JSONSerialization.data(withJSONObject: task),
              let candidatesData = try? JSONSerialization.data(withJSONObject: ["candidates": candidates]),
              let taskJSON = String(data: taskData, encoding: .utf8),
              let candidatesJSON = String(data: candidatesData, encoding: .utf8),
              !routerModel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            if send.remote { return dispatch(send.model, send.text, in: rt) }
            c.reviewModel = send.model
            c.pendingRoute = PendingRoute(send: send, reason: "ตั้งค่าโมเดล router ในตั้งค่าก่อน หรือเลือกโมเดลเอง")
            return
        }
        let conserve = PowerManager.shared.shouldConserveEnergyForInference
        let effective = conserve ? "in-process-heuristic" : routerModel
        c.routingInProgress = true
        rt.echoPending(send.text)
        c.routeStatus = .thinking(routerModel: effective, candidates: candidates.count)
        engine.proposeRoute(taskJSON: taskJSON, candidatesJSON: candidatesJSON, routerModel: effective, preset: rt.routePreset) { [weak self] json in
            guard let self else { return }
            c.routingInProgress = false
            let response = try? JSONDecoder().decode(RouterEnvelope.self, from: Data(json.utf8))
            if response?.ok == true, response?.route?.status == "proposal",
               let chosenID = response?.route?.result?.candidate_id,
               let chosen = self.engine.agents.flatMap({ a in
                   a.models.map { c in ("\(a.id):\(c.id)", c.id, a.id) }
               }).first(where: { $0.0 == chosenID }) {
                var reason = response?.route?.result?.reason ?? "เหมาะกับงานนี้"
                if conserve { reason += " [โหมดประหยัดแบตเตอรี่]" }
                let id = ModelID(chosen.1)
                c.routeStatus = .chosen(
                    agent: self.engine.agents.first { $0.id == chosen.2 }?.label ?? chosen.2,
                    model: id.base, effort: id.effort ?? "ค่าเริ่มต้น",
                    preset: rt.routePresetLabel, reason: reason)
                // The router's own pick is not learned: only overrides are.
                self.dispatch(chosen.1, send.text, in: rt, attachments: send.attachments, agentOverride: chosen.2)
            } else if send.remote {
                c.routeStatus = nil
                self.dispatch(send.model, send.text, in: rt)
            } else {
                c.routeStatus = nil
                c.reviewModel = send.model
                c.pendingRoute = PendingRoute(send: send,
                    reason: response?.route?.result?.message ?? response?.error
                        ?? "Router ในเครื่องยังเลือกไม่ได้ เลือกโมเดลแล้วยืนยันส่งเอง")
                self.engine.promptsChanged(rt)
            }
        }
    }

    func sendReviewedRoute() {
        let rt = engine.current, c = rt.composer
        guard let p = c.pendingRoute else { return }
        c.pendingRoute = nil
        engine.promptsChanged(rt)
        c.routeStatus = nil
        engine.recordLearnedRoute(
            workspace: rt.folder, prompt: p.send.text, model: c.reviewModel,
            agent: agent(for: c.reviewModel)?.id ?? "agent", reason: "ผู้ใช้ยืนยันและเลือกโมเดลนี้เอง", preset: rt.routePreset)
        dispatch(c.reviewModel, p.send.text, in: rt, attachments: p.send.attachments)
    }

    func cancelReviewedRoute() {
        let rt = engine.current, c = rt.composer
        guard let p = c.pendingRoute else { return }
        c.routeStatus = nil
        rt.clearEcho()
        c.text = p.send.text + (c.text.isEmpty ? "" : "\n" + c.text)
        c.pendingRoute = nil
        engine.promptsChanged(rt)
        flushQueue(rt)
    }

    // MARK: compare

    var canCompare: Bool { engine.sessionID >= 0 || engine.draft != nil }

    /// What a compare would ask: what is typed, else the last prompt.
    var comparePrompt: (text: String, fromComposer: Bool) {
        let c = composer
        let typed = c.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !typed.isEmpty { return (typed, true) }
        return (c.lastPrompt.isEmpty ? "ทบทวนงานที่ค้างอยู่แล้วเสนอขั้นต่อไป" : c.lastPrompt, false)
    }

    /// One prompt to every ready agent, each in its own fork and at its own
    /// cost, so ask first.
    func runCompare() {
        guard engine.agents.filter(\.ready).count > 1, canCompare, !composer.comparing else { return }
        confirmCompare = true
    }

    func performCompare() {
        let rt = engine.current, c = rt.composer
        let ready = engine.agents.filter(\.ready).map(\.id)
        guard ready.count > 1, canCompare, !c.comparing else { return }
        let source = comparePrompt
        if source.fromComposer { c.lastPrompt = source.text; c.text = "" }
        var lanes = ready
        if compareOrchestra, let first = ready.first { lanes.append(first + "+orchestra") }
        let options = "{\"judge\":\(compareJudge),\"shared_read_only\":true}"
        let start = {
            c.comparing = true
            rt.compare(source.text, agents: lanes.joined(separator: ","), level: 2, options: options) {
                c.comparing = false
                c.compareOutput = $0
            }
        }
        if rt.sessionID < 0 && rt.draft != nil {
            rt.commitDraft(then: start)
        } else {
            start()
        }
    }

    // MARK: after a turn

    /// Runs the project's own code, so only for a trusted project.
    func verifyAfterTurn(_ rt: SessionRuntime) {
        let trusted = rt.folder == workspace ? engine.projectTrusted : engine.isTrusted(ws: rt.folder)
        if !rt.folder.isEmpty && trusted {
            rt.verifyWorkspace(ws: rt.workdir)
        }
    }

    // MARK: ⌘K

    struct PaletteItem: Identifiable {
        let id = UUID()
        let title: String
        let icon: String
        var key: String?
        /// Left out of the list ⌘K opens with; typing finds it.
        var whenSearched = false
        let run: () -> Void
    }

    func paletteItems(openTool: @escaping (ShellTool) -> Void) -> [PaletteItem] {
        var items: [PaletteItem] = []
        if !waitingRows.isEmpty {
            items.append(.init(title: "ไป session ที่รอคุณ", icon: "hand.raised") { self.openNextWaiting() })
        }
        items.append(.init(title: "session ใหม่", icon: "square.and.pencil", key: "⌘N") { self.newSession() })
        items.append(.init(title: "ค้นในเนื้อหาทุก session", icon: "magnifyingglass", key: "⇧⌘F") { self.showSearch = true })
        if engine.sessionID >= 0 {
            items.append(.init(title: "ส่งงานต่อให้ agent อื่น…", icon: "arrow.left.arrow.right") { self.showHandoff = true })
            items.append(.init(title: "ย้อนกลับไปก่อนหน้านี้", icon: "clock.arrow.circlepath") { self.openPanel(.rewind) })
            items.append(.init(title: "บันทึกจุดย้อนกลับ", icon: "bookmark", whenSearched: true) { self.engine.current.snapshot() })
        }
        if let key = selection {
            items.append(.init(title: "เปลี่ยนชื่อ session นี้…", icon: "pencil", whenSearched: true) { self.renaming = key })
        }
        if let p = projects.projects.first(where: { $0.folders.contains(workspace) }) {
            items.append(.init(title: "แก้ไขโปรเจกต์ \(p.name)…", icon: "folder.badge.gearshape", whenSearched: true) { self.editingProject = p })
        }
        if engine.uncommitted?.isEmpty == false {
            items.append(.init(title: "Commit…", icon: ShellTool.ship.symbol) { openTool(.ship) })
        }
        items.append(.init(title: "ถาม agent ทุกตัวแล้วเทียบ", icon: "square.split.2x1", whenSearched: true) { self.runCompare() })
        for t in PanelTab.allCases where t != .rewind {
            items.append(.init(title: "เปิด\(t.title)", icon: t.symbol, whenSearched: true) { self.openPanel(t) })
        }
        items.append(.init(title: "เทอร์มินัล", icon: "terminal", whenSearched: true) { self.showTerminal.toggle() })
        items.append(.init(title: "ความจำทั้งหมด…", icon: "brain", whenSearched: true) { self.engine.showMemoryCenter = true })
        items.append(.init(title: ShellTool.monitor.title, icon: ShellTool.monitor.symbol, whenSearched: true) { openTool(.monitor) })
        items.append(.init(title: "ตั้งค่า", icon: "gearshape", key: "⌘,") { ShellRoot.openSettings() })
        return items
    }

    // MARK: `@` and `/` completion

    /// What the popup above the field offers for the word being typed.
    func suggestions(for token: (trigger: Character, query: String)?) -> [Suggestion] {
        guard let token else { return [] }
        let q = token.query.lowercased()
        func hit(_ t: String) -> Bool { q.isEmpty || t.lowercased().contains(q) }
        if token.trigger == "@" {
            var out: [Suggestion] = engine.agents.filter { $0.ready && hit($0.id) }.map { a in
                Suggestion(title: "@" + a.id, detail: "ส่งข้อความนี้ให้ \(a.label)", icon: "person.crop.circle",
                           insert: "@\(a.id) ")
            }
            if engine.agents.contains(where: { $0.ready && $0.id == "antigravity" }) && hit("agy") {
                out.append(Suggestion(title: "@agy", detail: "ส่งข้อความนี้ให้ Antigravity",
                                      icon: "person.crop.circle", insert: "@agy "))
            }
            out += fileIndex.match(token.query, limit: 8 - min(out.count, 3)).map { f in
                Suggestion(title: (f as NSString).lastPathComponent, detail: f, icon: "doc.text", insert: "@\(f) ")
            }
            return out
        }
        var out: [Suggestion] = []
        let current = agent(for: composer.model)?.id ?? ""
        for a in engine.agents where a.ready && a.id != current && engine.sessionID >= 0 {
            out.append(.init(title: "/handoff \(a.id)", detail: "ส่งงานต่อให้ \(a.label)",
                             icon: "arrowshape.turn.up.right.fill") {
                self.engine.current.handoffAuto(to: a.id, level: 2)
            })
        }
        for a in engine.agents where a.ready {
            for m in a.baseModels {
                out.append(.init(title: "/model \(m.id)", detail: "\(a.label) · \(m.label)", icon: "cpu") {
                    let efforts = a.efforts(for: m.id)
                    self.choose(ModelID.compose(m.id, efforts.contains("high") ? "high" : efforts.first))
                })
            }
        }
        if let a = agent(for: composer.model) {
            for e in a.efforts(for: ModelID(composer.model).base) {
                out.append(.init(title: "/effort \(e)", detail: "ระดับการคิด", icon: "brain") {
                    self.choose(ModelID.compose(ModelID(self.composer.model).base, e))
                })
            }
        }
        out.append(.init(title: "/new", detail: "session ใหม่ในโฟลเดอร์นี้", icon: "square.and.pencil") { self.newSession() })
        out.append(.init(title: "/compare", detail: "ถามทุก agent แล้วเทียบ", icon: "square.split.2x1") { self.runCompare() })
        out.append(.init(title: "/snapshot", detail: "บันทึกจุดย้อนกลับตอนนี้", icon: "camera") { self.engine.current.snapshot() })
        out.append(.init(title: "/plan", detail: "วางแผนก่อนลงมือ (อ่านอย่างเดียว)", icon: "list.bullet.clipboard") { self.composer.planNext.toggle() })
        out.append(.init(title: "/settings", detail: "ตั้งค่าและ skills", icon: "gearshape") { ShellRoot.openSettings() })
        // Skills go in as text: Claude loads them by name, the others are told
        // where they live by the projected AGENTS.md index.
        for sk in engine.skills {
            out.append(.init(title: "/" + sk.name, detail: sk.description, icon: "sparkles", insert: "/\(sk.name) "))
        }
        return Array(out.filter { hit($0.title) || hit($0.detail) }.prefix(9))
    }

    /// The `@word` or `/word` at the end of the text, if that is what is being typed.
    static func completionToken(in text: String) -> (trigger: Character, query: String)? {
        guard let lastWord = text.split(separator: " ", omittingEmptySubsequences: false).last,
              let first = lastWord.first, first == "@" || first == "/" else { return nil }
        if first == "/" && text.count != lastWord.count { return nil } // slash commands start the message
        return (first, String(lastWord.dropFirst()))
    }
}
