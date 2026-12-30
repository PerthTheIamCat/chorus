import AppKit
import CChorus
import WebKit

// The browser of one session: what the person sees in the Preview page, and
// what an agent's `browser` tool drives. Which site may be used, what a turn
// may do and where a secret goes is decided in Rust (`browser.rs`); this file
// opens, runs, and photographs what it is told to (rule 2.3).

/// One page. The model is its delegate for everything it asks for.
@MainActor
final class BrowserTab: Identifiable, ObservableObject {
    let id: Int
    let web: WKWebView
    @Published var title = ""
    @Published var address = ""
    @Published var loading = false
    @Published var canGoBack = false
    @Published var canGoForward = false
    @Published var error: String?
    /// The folder a page opened from disk may link inside of.
    var root: URL?
    /// Console lines and requests, newest last.
    fileprivate(set) var logs: [[String: Any]] = []
    fileprivate(set) var requests: [[String: Any]] = []
    fileprivate var watchers: [NSKeyValueObservation] = []

    init(id: Int, web: WKWebView) {
        self.id = id
        self.web = web
    }

    var label: String { title.isEmpty ? (web.url?.host ?? (address.isEmpty ? "แท็บใหม่" : address)) : title }

    fileprivate func refresh() {
        loading = web.isLoading
        canGoBack = web.canGoBack
        canGoForward = web.canGoForward
        title = web.title ?? ""
        if let u = web.url?.absoluteString, u != "about:blank" { address = u }
    }
}

@MainActor
final class BrowserModel: NSObject, ObservableObject {
    @Published private(set) var tabs: [BrowserTab] = []
    /// The tab on screen. The agent's own may be another: the person can look
    /// around while it works.
    @Published var shownTab: Int?
    /// The page's size in CSS pixels; zero = as wide as the panel.
    @Published var size: CGSize = .zero { didSet { stage.layoutPage() } }
    /// What an agent is doing in here right now.
    @Published private(set) var doing: (agent: String, what: String)?
    /// Counts up when an agent opens its first page: the panel shows itself.
    @Published private(set) var opened = 0
    @Published private(set) var consoleTick = 0

    /// The last address the person opened in each project, while the app runs.
    static var last: [String: String] = [:]

    let stage = BrowserStage()
    private let store = WKWebsiteDataStore.nonPersistent()
    private var nextID = 1
    private var agentTab: Int?
    /// An agent's call is running: dialogs and popups are its, not the person's.
    private var agentBusy = false
    private var acceptDialogs = false
    private var dialogText: String?
    private var dialogs: [String] = []
    private var downloads: [String] = []
    private var saving: [ObjectIdentifier: URL] = [:]
    private var doneAt: Task<Void, Never>?

    private static let world = WKContentWorld.world(name: "chorus")
    private static let keep = 300

    var current: BrowserTab? { tabs.first { $0.id == shownTab } }

    // MARK: tabs

    private func configuration() -> WKWebViewConfiguration {
        let c = WKWebViewConfiguration()
        c.websiteDataStore = store
        // Sites that look for a browser's name get the one this engine has.
        c.applicationNameForUserAgent = "Version/26.0 Safari/605.1.15"
        c.preferences.isElementFullscreenEnabled = false
        let content = WKUserContentController()
        content.addUserScript(WKUserScript(source: String(cString: chorus_browser_page_script()), injectionTime: .atDocumentStart, forMainFrameOnly: false))
        content.add(LogPort(self), name: "chorusLog")
        c.userContentController = content
        return c
    }

    /// `configuration` is given by a page that opens a window; it must be used.
    @discardableResult
    func addTab(_ given: WKWebViewConfiguration? = nil) -> BrowserTab {
        let web = WKWebView(frame: CGRect(x: 0, y: 0, width: 1024, height: 768), configuration: given ?? configuration())
        web.navigationDelegate = self
        web.uiDelegate = self
        web.allowsBackForwardNavigationGestures = true
        web.isInspectable = true
        web.appearance = appearance
        let tab = BrowserTab(id: nextID, web: web)
        nextID += 1
        // Single-page sites move without a navigation the delegate hears about.
        tab.watchers = [
            web.observe(\.url) { [weak tab] _, _ in Task { @MainActor in tab?.refresh() } },
            web.observe(\.title) { [weak tab] _, _ in Task { @MainActor in tab?.refresh() } },
            web.observe(\.isLoading) { [weak tab] _, _ in Task { @MainActor in tab?.refresh() } },
        ]
        tabs.append(tab)
        show(tab.id)
        return tab
    }

    func show(_ id: Int) {
        shownTab = id
        stage.put(tabs.map(\.web), front: current?.web, size: { [weak self] in self?.size ?? .zero })
    }

    func close(_ id: Int) {
        guard let i = tabs.firstIndex(where: { $0.id == id }) else { return }
        let tab = tabs.remove(at: i)
        tab.watchers = []
        tab.web.stopLoading()
        tab.web.navigationDelegate = nil
        tab.web.uiDelegate = nil
        tab.web.removeFromSuperview()
        if agentTab == id { agentTab = nil }
        if shownTab == id {
            shownTab = nil
            if let next = tabs.indices.contains(i) ? tabs[i] : tabs.last { show(next.id) }
        }
    }

    /// The session is closing.
    func closeAll() {
        for t in tabs { close(t.id) }
        stage.leave()
    }

    // MARK: the person

    func go(_ address: String, project: String) {
        let tab = current ?? addTab()
        tab.address = address
        guard let url = ArtifactPreviewSecurity.webURL(address) else {
            // Its own page of the project, still on disk.
            if let u = URL(string: address), u.isFileURL, tab.web.url == u { tab.web.reload(); return }
            tab.error = "ใส่ที่อยู่แบบ http:// หรือ localhost:พอร์ต"
            return
        }
        Self.last[project] = url.absoluteString
        load(tab, url)
    }

    private func load(_ tab: BrowserTab, _ url: URL) {
        tab.error = nil
        tab.root = nil
        tab.web.load(URLRequest(url: url))
    }

    // MARK: an agent's request

    /// Does what `browser.rs` asks (`Driver` there lists the operations).
    func perform(_ req: [String: Any]) async -> [String: Any] {
        agentBusy = true
        acceptDialogs = req["accept"] as? Bool ?? false
        dialogText = req["dialog_text"] as? String
        doneAt?.cancel()
        if let a = req["agent"] as? String, let w = req["what"] as? String, doing?.agent != a || doing?.what != w { doing = (a, w) }
        var out: [String: Any]
        do { out = try await act(req) } catch { out = ["error": (error as? Refused)?.why ?? error.localizedDescription] }
        agentBusy = false
        if let t = agentPage {
            out["url"] = t.web.url?.absoluteString ?? ""
            out["title"] = t.web.title ?? ""
        }
        out["dialogs"] = dialogs
        out["downloads"] = downloads
        dialogs = []
        downloads = []
        doneAt = Task { [weak self] in
            try? await Task.sleep(for: .seconds(4))
            if !Task.isCancelled { self?.doing = nil }
        }
        return out
    }

    struct Refused: Error { let why: String }

    /// The tab the agent is on: its own, or the one on screen when it has none.
    private var agentPage: BrowserTab? {
        if let t = tabs.first(where: { $0.id == agentTab }) { return t }
        agentTab = shownTab
        return current
    }

    private func act(_ req: [String: Any]) async throws -> [String: Any] {
        let op = req["op"] as? String ?? ""
        switch op {
        case "open":
            if tabs.isEmpty { opened += 1 }
            let tab = req["new_tab"] as? Bool == true ? addTab() : agentPage ?? addTab()
            agentTab = tab.id
            show(tab.id)
            tab.error = nil
            if let file = req["file"] as? String {
                let url = URL(fileURLWithPath: file)
                let root = URL(fileURLWithPath: req["root"] as? String ?? file)
                tab.root = root
                tab.web.loadFileURL(url, allowingReadAccessTo: root)
            } else {
                guard let url = (req["url"] as? String).flatMap(URL.init(string:)), ArtifactPreviewSecurity.allowsNavigation(url, artifact: false) else {
                    throw Refused(why: "that is not an address")
                }
                load(tab, url)
            }
            await settle(tab, 15_000)
            if let e = tab.error { throw Refused(why: "could not open it: \(e)") }
            return [:]
        case "tabs":
            _ = agentPage
            return ["tabs": tabs.map { ["id": $0.id, "title": $0.web.title ?? "", "url": $0.web.url?.absoluteString ?? "", "active": $0.id == agentTab] as [String: Any] }]
        case "select_tab", "close_tab":
            guard let id = req["tab"] as? Int, tabs.contains(where: { $0.id == id }) else { throw Refused(why: "no such tab") }
            if op == "close_tab" { close(id) } else { agentTab = id; show(id) }
            return [:]
        case "size":
            size = CGSize(width: req["width"] as? Double ?? 0, height: req["height"] as? Double ?? 0)
            return [:]
        case "appearance":
            switch req["mode"] as? String {
            case "dark": appearance = NSAppearance(named: .darkAqua)
            case "light": appearance = NSAppearance(named: .aqua)
            default: appearance = nil
            }
            return [:]
        case "clear_data":
            await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast)
            return [:]
        case "state":
            return [:]
        default: break
        }
        guard let tab = agentPage else { throw Refused(why: "no page is open; use action open with a url first") }
        switch op {
        case "back": guard tab.web.goBack() != nil else { throw Refused(why: "there is nothing to go back to") }
        case "forward": guard tab.web.goForward() != nil else { throw Refused(why: "there is nothing to go forward to") }
        case "reload": tab.error = nil; tab.web.reload()
        case "settle": await settle(tab, req["ms"] as? Double ?? 5_000)
        case "script":
            let world: WKContentWorld = req["world"] as? String == "page" ? .page : Self.world
            return ["value": try await Self.run(tab.web, req["source"] as? String ?? "", req["args"] as? [String: Any] ?? [:], world)]
        case "shot": return try await picture(tab, req)
        case "pdf":
            let data = try await tab.web.pdf(configuration: WKPDFConfiguration())
            return ["pdf": data.base64EncodedString()]
        case "mouse": await mouse(tab, req["events"] as? [[String: Any]] ?? [])
        case "logs":
            let net = req["net"] as? Bool == true
            let entries = net ? tab.requests : tab.logs
            if req["clear"] as? Bool == true { if net { tab.requests = [] } else { tab.logs = [] } }
            return ["entries": entries]
        default: throw Refused(why: "unknown operation \(op)")
        }
        return [:]
    }

    /// Until the page has stopped loading, at most `ms`.
    private func settle(_ tab: BrowserTab, _ ms: Double) async {
        let end = Date().addingTimeInterval(ms / 1000)
        var calm = 0
        while Date() < end, calm < 3 {
            try? await Task.sleep(for: .milliseconds(40))
            calm = tab.web.isLoading ? 0 : calm + 1
        }
    }

    /// The value a script returns, or what it threw. A script that never
    /// finishes is left behind after `limit` seconds.
    static func run(_ web: WKWebView, _ source: String, _ args: [String: Any], _ world: WKContentWorld, limit: Double = 40) async throws -> Any {
        let result: Result<Any, Error> = await withCheckedContinuation { c in
            var waiting = true
            let finish = { (r: Result<Any, Error>) in
                if waiting { waiting = false; c.resume(returning: r) }
            }
            web.callAsyncJavaScript(source, arguments: args, in: nil, in: world) { finish($0) }
            DispatchQueue.main.asyncAfter(deadline: .now() + limit) { finish(.failure(Refused(why: "the script did not finish in \(Int(limit)) seconds"))) }
        }
        switch result {
        case .success(let v): return JSONSerialization.isValidJSONObject([v]) ? v : NSNull()
        case .failure(let e):
            let thrown = (e as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String
            throw Refused(why: thrown ?? (e as? Refused)?.why ?? e.localizedDescription)
        }
    }

    // MARK: pictures

    private func picture(_ tab: BrowserTab, _ req: [String: Any]) async throws -> [String: Any] {
        let web = tab.web, zoom = web.pageZoom
        let page = CGSize(width: web.bounds.width / zoom, height: web.bounds.height / zoom)
        if req["full"] as? Bool == true {
            let data = try await web.pdf(configuration: WKPDFConfiguration())
            guard let pdf = CGPDFDocument(CGDataProvider(data: data as CFData)!)?.page(at: 1) else { throw Refused(why: "the picture could not be taken") }
            let box = pdf.getBoxRect(.mediaBox)
            let scale = page.width / box.width
            // Longer than this no model takes.
            let height = min(box.height * scale, 7_800)
            return try jpeg(CGSize(width: page.width, height: height)) { g in
                g.translateBy(x: 0, y: height - box.height * scale)
                g.scaleBy(x: scale, y: scale)
                g.drawPDFPage(pdf)
            }
        }
        var rect = CGRect(origin: .zero, size: page)
        if let r = (req["rect"] as? [Any])?.compactMap({ ($0 as? NSNumber)?.doubleValue }), r.count == 4 {
            rect = CGRect(x: r[0], y: r[1], width: r[2], height: r[3]).insetBy(dx: -8, dy: -8).intersection(rect)
            guard rect.width >= 1, rect.height >= 1 else { throw Refused(why: "that is not in view, or has no size") }
        }
        let c = WKSnapshotConfiguration()
        c.rect = CGRect(x: rect.minX * zoom, y: rect.minY * zoom, width: rect.width * zoom, height: rect.height * zoom)
        let image = try await web.takeSnapshot(configuration: c)
        // One pixel for one CSS pixel, so a place in the picture is a place on the page.
        return try jpeg(rect.size) { g in
            var all = CGRect(origin: .zero, size: rect.size)
            if let cg = image.cgImage(forProposedRect: &all, context: nil, hints: nil) { g.draw(cg, in: CGRect(origin: .zero, size: rect.size)) }
        }
    }

    private func jpeg(_ size: CGSize, _ draw: (CGContext) -> Void) throws -> [String: Any] {
        let w = max(1, Int(size.width.rounded())), h = max(1, Int(size.height.rounded()))
        guard let g = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { throw Refused(why: "the picture could not be made") }
        g.setFillColor(.white)
        g.fill(CGRect(x: 0, y: 0, width: w, height: h))
        g.interpolationQuality = .high
        draw(g)
        guard let made = g.makeImage(), let data = NSBitmapImageRep(cgImage: made).representation(using: .jpeg, properties: [.compressionFactor: 0.82]) else {
            throw Refused(why: "the picture could not be made")
        }
        return ["jpeg": data.base64EncodedString(), "width": w, "height": h]
    }

    private var appearance: NSAppearance? {
        didSet { for t in tabs { t.web.appearance = appearance } }
    }

    // MARK: the pointer

    /// Real mouse events, given to the page only: the person's pointer and
    /// keyboard focus stay where they are.
    private func mouse(_ tab: BrowserTab, _ events: [[String: Any]]) async {
        let web = tab.web
        guard let window = web.window else { return }
        var clicks = 0
        for e in events {
            let p = CGPoint(x: (e["x"] as? Double ?? 0) * web.pageZoom, y: (e["y"] as? Double ?? 0) * web.pageZoom)
            let at = web.convert(p, to: nil)
            func event(_ t: NSEvent.EventType, _ pressure: Float) -> NSEvent? {
                NSEvent.mouseEvent(with: t, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: max(clicks, 1), pressure: pressure)
            }
            switch e["type"] as? String {
            // As if held: WebKit leaves `:hover` alone in a window without the
            // keyboard, and people are often in another app.
            case "move": event(.leftMouseDragged, 0).map(web.mouseDragged)
            case "down": clicks += 1; event(.leftMouseDown, 1).map(web.mouseDown)
            case "drag": event(.leftMouseDragged, 1).map(web.mouseDragged)
            default: event(.leftMouseUp, 0).map(web.mouseUp)
            }
            try? await Task.sleep(for: .milliseconds(16))
        }
    }

    // MARK: what the page reports

    fileprivate func note(_ body: Any, from web: WKWebView?) {
        guard let e = body as? [String: Any], let tab = tabs.first(where: { $0.web === web }) else { return }
        if e["kind"] as? String == "net" {
            tab.requests = Array((tab.requests + [e]).suffix(Self.keep))
        } else {
            tab.logs = Array((tab.logs + [e]).suffix(Self.keep))
        }
        consoleTick += 1
    }

    func clearLogs(_ tab: BrowserTab) {
        tab.logs = []
        tab.requests = []
        consoleTick += 1
    }
}

/// The page's console port. Weak: the web view's configuration keeps it.
private final class LogPort: NSObject, WKScriptMessageHandler {
    weak var model: BrowserModel?
    init(_ model: BrowserModel) { self.model = model }
    func userContentController(_ c: WKUserContentController, didReceive message: WKScriptMessage) {
        model?.note(message.body, from: message.webView)
    }
}

// MARK: - where pages go

extension BrowserModel: WKNavigationDelegate {
    private func tab(_ web: WKWebView) -> BrowserTab? { tabs.first { $0.web === web } }

    /// Whether a page may go there. A page from disk stays inside its folder
    /// and away from hidden files (`.env`).
    nonisolated static func allows(_ url: URL?, mainFrame: Bool, root: URL?) -> Bool {
        guard let url, let scheme = url.scheme?.lowercased() else { return false }
        switch scheme {
        case "about": return true
        case "blob", "data": return !mainFrame
        case "file":
            guard let root else { return false }
            let base = root.resolvingSymlinksInPath().pathComponents, path = url.resolvingSymlinksInPath().pathComponents
            return path.starts(with: base) && !path.dropFirst(base.count).contains { $0.hasPrefix(".") }
        default: return ArtifactPreviewSecurity.allowsNavigation(url, artifact: false)
        }
    }

    func webView(_ web: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        if action.shouldPerformDownload { return decisionHandler(.download) }
        // cmd-click, middle click, target=_blank with a click: a tab of its own.
        let ok = Self.allows(action.request.url, mainFrame: action.targetFrame?.isMainFrame ?? true, root: tab(web)?.root)
        if ok, action.navigationType == .linkActivated, action.modifierFlags.contains(.command), let url = action.request.url, !url.isFileURL {
            decisionHandler(.cancel)
            load(addTab(), url)
            return
        }
        decisionHandler(ok ? .allow : .cancel)
    }

    func webView(_ web: WKWebView, decidePolicyFor response: WKNavigationResponse, decisionHandler: @escaping @MainActor (WKNavigationResponsePolicy) -> Void) {
        let attached = (response.response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Content-Disposition")?.lowercased().hasPrefix("attachment") ?? false
        decisionHandler(response.canShowMIMEType && !attached ? .allow : .download)
    }

    func webView(_ web: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        tab(web)?.error = nil
        tab(web)?.refresh()
    }

    func webView(_ web: WKWebView, didCommit navigation: WKNavigation!) {
        guard let t = tab(web) else { return }
        t.refresh()
        t.logs = Array((t.logs + [["kind": "log", "level": "page", "text": web.url?.absoluteString ?? ""]]).suffix(Self.keep))
    }

    func webView(_ web: WKWebView, didFinish navigation: WKNavigation!) { tab(web)?.refresh() }
    func webView(_ web: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { failed(web, error) }
    func webView(_ web: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { failed(web, error) }

    private func failed(_ web: WKWebView, _ error: Error) {
        guard let t = tab(web) else { return }
        t.refresh()
        let e = error as NSError
        // Replaced by another load, or turned into a download.
        if e.code == NSURLErrorCancelled || (e.domain == "WebKitErrorDomain" && e.code == 102) { return }
        t.error = [NSURLErrorCannotConnectToHost, NSURLErrorCannotFindHost, NSURLErrorTimedOut].contains(e.code)
            ? "ไม่มีเว็บที่ \(t.address) เปิดเซิร์ฟเวอร์ของโปรเจกต์ก่อน แล้วกดโหลดใหม่" : e.localizedDescription
    }

    /// A dev server signs its own certificate. Only this machine gets that trust.
    func webView(_ web: WKWebView, didReceive challenge: URLAuthenticationChallenge,
                 completionHandler: @escaping @MainActor (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        let space = challenge.protectionSpace
        if space.authenticationMethod == NSURLAuthenticationMethodServerTrust, let trust = space.serverTrust,
           ["localhost", "127.0.0.1", "::1"].contains(space.host) || space.host.hasSuffix(".localhost") {
            return completionHandler(.useCredential, URLCredential(trust: trust))
        }
        completionHandler(.performDefaultHandling, nil)
    }

    func webViewWebContentProcessDidTerminate(_ web: WKWebView) {
        tab(web)?.error = "หน้านี้หยุดทำงาน กดโหลดใหม่"
    }

    func webView(_ web: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) { download.delegate = self }
    func webView(_ web: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) { download.delegate = self }
}

extension BrowserModel: WKDownloadDelegate {
    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String,
                  completionHandler: @escaping @MainActor (URL?) -> Void) {
        let name = (suggestedFilename as NSString).lastPathComponent
        if agentBusy {
            let dir = FileManager.default.temporaryDirectory.appendingPathComponent("chorus-browser/\(UUID().uuidString.prefix(8))")
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let to = dir.appendingPathComponent(name.hasPrefix(".") ? "file\(name)" : name)
            saving[ObjectIdentifier(download)] = to
            return completionHandler(to)
        }
        let panel = NSSavePanel()
        panel.nameFieldStringValue = name
        panel.begin { completionHandler($0 == .OK ? panel.url : nil) }
    }

    func downloadDidFinish(_ download: WKDownload) {
        if let to = saving.removeValue(forKey: ObjectIdentifier(download)) { downloads.append(to.path) }
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        if saving.removeValue(forKey: ObjectIdentifier(download)) != nil { dialogs.append("a download that failed: \(error.localizedDescription)") }
    }
}

// MARK: - what pages ask for

extension BrowserModel: WKUIDelegate {
    func webView(_ web: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        let url = action.request.url
        guard url == nil || url?.absoluteString.isEmpty == true || Self.allows(url, mainFrame: true, root: tab(web)?.root), tabs.count < 20 else { return nil }
        let new = addTab(configuration)
        new.root = tab(web)?.root
        if agentBusy {
            agentTab = new.id
            dialogs.append("a new tab, number \(new.id); you are on it now")
        }
        return new.web
    }

    func webViewDidClose(_ web: WKWebView) { if let t = tab(web) { close(t.id) } }

    /// The person's own page asks the person. Under an agent's hand the agent
    /// said beforehand what to answer, and is told what was asked.
    private func ask(_ web: WKWebView, _ text: String, cancel: Bool, field: String? = nil, _ done: @escaping @MainActor (Bool, String) -> Void) {
        guard let window = web.window, window.isVisible, window.canBecomeKey else { return done(false, "") }
        let a = NSAlert()
        a.messageText = web.url?.host ?? "หน้าเว็บนี้"
        a.informativeText = String(text.prefix(2000))
        a.addButton(withTitle: "ตกลง")
        if cancel { a.addButton(withTitle: "ยกเลิก") }
        let input = field.map { f in
            let t = NSTextField(string: f)
            t.frame = NSRect(x: 0, y: 0, width: 260, height: 24)
            a.accessoryView = t
            return t
        }
        a.beginSheetModal(for: window) { done($0 == .alertFirstButtonReturn, input?.stringValue ?? "") }
    }

    func webView(_ web: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor () -> Void) {
        if agentBusy { dialogs.append("alert \"\(message.prefix(500))\""); return completionHandler() }
        ask(web, message, cancel: false) { _, _ in completionHandler() }
    }

    func webView(_ web: WKWebView, runJavaScriptConfirmPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor (Bool) -> Void) {
        if agentBusy {
            dialogs.append("confirm \"\(message.prefix(500))\", answered \(acceptDialogs ? "yes" : "no (pass accept_dialogs: true to say yes)")")
            return completionHandler(acceptDialogs)
        }
        ask(web, message, cancel: true) { ok, _ in completionHandler(ok) }
    }

    func webView(_ web: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String, defaultText: String?, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor (String?) -> Void) {
        if agentBusy {
            let answer = acceptDialogs || dialogText != nil ? dialogText ?? defaultText ?? "" : nil
            dialogs.append("prompt \"\(prompt.prefix(500))\", \(answer == nil ? "dismissed (pass dialog_text to answer)" : "answered")")
            return completionHandler(answer)
        }
        ask(web, prompt, cancel: true, field: defaultText ?? "") { ok, text in completionHandler(ok ? text : nil) }
    }

    func webView(_ web: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor ([URL]?) -> Void) {
        if agentBusy {
            dialogs.append("a file chooser, closed: use action upload on the file input")
            return completionHandler(nil)
        }
        let p = NSOpenPanel()
        p.allowsMultipleSelection = parameters.allowsMultipleSelection
        p.canChooseDirectories = parameters.allowsDirectories
        p.begin { completionHandler($0 == .OK ? p.urls : nil) }
    }

    func webView(_ web: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) {
        decisionHandler(.deny)
    }
}

// MARK: - where pages live

/// Holds the pages at their own size. In the panel when that is open; in a
/// window nobody sees when it is not, because a page outside any window stops
/// its timers and does not paint.
@MainActor
final class BrowserStage: NSView {
    private var front: WKWebView?
    private var size: () -> CGSize = { .zero }
    private var closet: NSWindow?

    override var isFlipped: Bool { true }

    func put(_ all: [WKWebView], front: WKWebView?, size: @escaping () -> CGSize) {
        self.front = front
        self.size = size
        if superview == nil { hide() }
        for w in all where w.superview !== self {
            addSubview(w)
            Self.keepAwake(w)
        }
        for w in all { w.isHidden = w !== front }
        layoutPage()
    }

    /// Out of the panel, still at work.
    func hide() {
        let room = bounds.width > 200 ? bounds.size : CGSize(width: 1024, height: 768)
        let w = closet ?? {
            let w = NSWindow(contentRect: .zero, styleMask: .borderless, backing: .buffered, defer: false)
            w.isReleasedWhenClosed = false
            w.ignoresMouseEvents = true
            w.isExcludedFromWindowsMenu = true
            w.collectionBehavior = [.stationary, .ignoresCycle, .transient]
            w.setAccessibilityElement(false)
            return w
        }()
        closet = w
        w.setFrame(NSRect(origin: NSPoint(x: -30_000, y: -30_000), size: room), display: false)
        removeFromSuperview()
        frame = NSRect(origin: .zero, size: room)
        w.contentView?.addSubview(self)
        w.orderBack(nil)
        layoutPage()
    }

    func enter(_ host: NSView) {
        removeFromSuperview()
        frame = host.bounds
        autoresizingMask = [.width, .height]
        host.addSubview(self)
        closet?.orderOut(nil)
        layoutPage()
    }

    func leave() {
        removeFromSuperview()
        closet?.orderOut(nil)
        closet = nil
    }

    override func setFrameSize(_ s: NSSize) {
        super.setFrameSize(s)
        layoutPage()
    }

    /// A page wider than the panel is zoomed out, so it still lays itself out
    /// for the width it was asked to have.
    func layoutPage() {
        guard bounds.width > 1, bounds.height > 1 else { return }
        let want = size()
        for case let w as WKWebView in subviews {
            guard want.width > 0 else {
                w.pageZoom = 1
                w.frame = bounds
                w.layer?.cornerRadius = 0
                continue
            }
            let room = bounds.insetBy(dx: 16, dy: 16)
            // Whole points wide: a page that is a hair narrower than 768 is on
            // the wrong side of its own breakpoint.
            let z = (min(1, room.width / want.width, room.height / want.height) * want.width).rounded(.down) / want.width
            w.pageZoom = z
            let s = CGSize(width: (want.width * z).rounded(), height: want.height * z)
            w.frame = CGRect(x: (bounds.width - s.width) / 2, y: (bounds.height - s.height) / 2, width: s.width, height: s.height)
        }
    }

    /// WebKit pauses a page whose window is covered. An agent's page is often
    /// covered, and must go on. Not public API, so asked for politely.
    private static func keepAwake(_ w: WKWebView) {
        let s = NSSelectorFromString("_setWindowOcclusionDetectionEnabled:")
        guard w.responds(to: s), let m = class_getInstanceMethod(type(of: w), s) else { return }
        typealias Set = @convention(c) (AnyObject, Selector, Bool) -> Void
        unsafeBitCast(method_getImplementation(m), to: Set.self)(w, s, false)
    }
}

// MARK: - the C callback

extension SessionRuntime {
    /// Called on an MCP server thread, one at a time. `nil` = no browser.
    nonisolated func browseBlocking(_ json: String) -> String? {
        guard let req = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any] else { return nil }
        let request = Sendy(req), reply = Sendy<[String: Any]?>(nil), done = DispatchSemaphore(value: 0)
        Task { @MainActor in
            if self.isOpen { reply.value = await self.browser.perform(request.value) }
            done.signal()
        }
        done.wait()
        guard let out = reply.value, let data = try? JSONSerialization.data(withJSONObject: out) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

/// Handed from one thread to another, never used by both at once.
private final class Sendy<T>: @unchecked Sendable {
    var value: T
    init(_ v: T) { value = v }
}

extension AgentPromptCallbacks {
    static let browser: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>? = { ctx, json in
        guard let ctx, let json, let out = CallbackBox.runtime(ctx)?.browseBlocking(String(cString: json)) else { return nil }
        return strdup(out)
    }
}
