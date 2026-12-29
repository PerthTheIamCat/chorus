import Foundation

// The sidebar's rows as data, so the list, ⌘1–9 and ⌘J agree on the order.

extension ShellModel {
    struct SessionRow: Identifiable {
        let folder: String
        let session: Engine.SessionSummary
        var id: String { "\(folder)#\(session.id)" }
        var key: SessionKey { SessionKey(folder: folder, id: session.id) }
    }

    nonisolated static let foldedKey = "chorus.sidebar.folded"
    nonisolated static func folded(_ raw: String) -> Set<String> { Set(raw.split(separator: ",").map(String.init)) }

    func subagents(in folder: String) -> [Engine.SubagentInfo] {
        engine.subagentsByDB[dbPath(for: folder)] ?? []
    }

    /// Compare lanes and a lead's children show under their parent, not as rows.
    func rows(of p: ChorusProject) -> [SessionRow] {
        var out: [SessionRow] = []
        let q = query.trimmingCharacters(in: .whitespaces)
        for f in p.folders {
            let all = sessions(in: f)
            let ids = Set(all.map(\.id))
            let children = Set(subagents(in: f).compactMap(\.child_sess))
            for s in all where !children.contains(s.id) {
                if let parent = s.forked_from, ids.contains(parent) { continue }
                if q.isEmpty || title(of: s).localizedCaseInsensitiveContains(q) || s.goal.localizedCaseInsensitiveContains(q) {
                    out.append(SessionRow(folder: f, session: s))
                }
            }
        }
        return out.sorted { ($0.session.started_ms + $0.session.last_ms) > ($1.session.started_ms + $1.session.last_ms) }
    }

    /// Rows a person can see, top to bottom: what ⌘1–9 count.
    var visibleRows: [SessionRow] {
        let folded = Self.folded(UserDefaults.standard.string(forKey: Self.foldedKey) ?? "")
        return projects.projects.filter { !folded.contains($0.id.uuidString) }.flatMap(rows(of:))
    }

    /// Sessions of any project that cannot go on without the person.
    var waitingRows: [SessionRow] {
        guard !engine.attention.isEmpty || engine.subagentsByDB.values.contains(where: { $0.contains { $0.status == "waiting" } })
        else { return [] }
        return projects.projects.flatMap(rows(of:)).filter { status(of: $0) == .waiting }
    }

    /// Resolving the path touches the disk, so the engine remembers it.
    func storeKey(_ r: SessionRow) -> StoreSession {
        StoreSession(store: engine.storeKey(dbPath(for: r.folder)), id: r.session.id)
    }

    func status(of r: SessionRow) -> SessionStatus {
        let key = storeKey(r)
        if engine.attention[key] != nil { return .waiting }
        let subs = subagents(in: r.folder).filter { $0.parent_sess == r.session.id }
        if subs.contains(where: { $0.status == "waiting" }) { return .waiting }
        if subs.contains(where: { $0.status == "failed" }) { return .failed }
        switch engine.sessionStatus[key] {
        case "queued": return .queued
        case "running": return .running
        case "failed": return .failed
        default: break
        }
        if subs.contains(where: { $0.status == "running" }) { return .running }
        return .idle(Date(timeIntervalSince1970: Double(r.session.started_ms + r.session.last_ms) / 1000))
    }

    /// ⌘1–9.
    func openVisible(_ i: Int) {
        let rows = visibleRows
        if rows.indices.contains(i) { open(rows[i].key) }
    }

    /// ⌘J: the next session that waits, going round.
    func openNextWaiting() {
        let rows = waitingRows
        guard !rows.isEmpty else { return }
        let here = rows.firstIndex { $0.key == selection } ?? -1
        open(rows[(here + 1) % rows.count].key)
    }

    /// A name for a session nobody named: the first line of what was asked,
    /// cut where a person would stop reading.
    nonisolated static func shortTitle(_ goal: String, limit: Int = 44) -> String {
        var line = goal.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? ""
        if let task = planTask(in: line), !task.isEmpty { line = task }
        line = line.trimmingCharacters(in: CharacterSet(charactersIn: "#*>- "))
        guard line.count > limit else { return line }
        let cut = line.prefix(limit)
        // Thai has no spaces between words: only cut at one near the end.
        if let space = cut.lastIndex(of: " "), cut.distance(from: cut.startIndex, to: space) > limit * 2 / 3 {
            return cut[..<space] + "…"
        }
        return cut + "…"
    }
}
