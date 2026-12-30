import AppKit
import WebKit

/// Draws diagrams, formulas and SVG that agents write, as pictures.
///
/// One hidden web view does all of them, one at a time, and hands back a PDF:
/// a web view per diagram would be a process each, and would take the scroll
/// wheel from the thread. What it is given is text from a model, so the page
/// may load nothing and run nothing but the bundled renderers.
@MainActor
final class RichRenderer {
    static let shared = RichRenderer()

    enum Kind: String { case mermaid, math, svg }

    struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    static let limit = 60_000
    private static let patience: Duration = .seconds(8)

    private let cache = NSCache<NSString, NSImage>()
    private var page: Page?
    private var last: Task<NSImage, Error>?
    private var idle: Task<Void, Never>?

    init() { cache.countLimit = 80 }

    private static func key(_ kind: Kind, _ source: String, _ dark: Bool) -> String { "\(kind.rawValue)|\(dark)|\(source)" }

    func cached(_ kind: Kind, _ source: String, dark: Bool) -> NSImage? {
        cache.object(forKey: Self.key(kind, source, dark) as NSString)
    }

    func image(_ kind: Kind, _ source: String, dark: Bool) async throws -> NSImage {
        if let hit = cached(kind, source, dark: dark) { return hit }
        guard source.utf8.count <= Self.limit else { throw Failure(message: "ยาวเกินกว่าจะวาด") }
        let before = last
        let task = Task { () throws -> NSImage in
            _ = await before?.result
            if let hit = self.cached(kind, source, dark: dark) { return hit }
            let made = try await self.draw(kind, source, dark)
            self.cache.setObject(made, forKey: Self.key(kind, source, dark) as NSString)
            return made
        }
        last = task
        return try await task.value
    }

    private func draw(_ kind: Kind, _ source: String, _ dark: Bool) async throws -> NSImage {
        idle?.cancel()
        let page = self.page ?? Page()
        self.page = page
        defer {
            // The web process holds ~100 MB; nothing needs it between replies.
            idle = Task { [weak self] in
                try? await Task.sleep(for: .seconds(30))
                if !Task.isCancelled { self?.page = nil }
            }
        }
        let result: Result<Data, Error> = await withCheckedContinuation { done in
            var open = true
            func finish(_ r: Result<Data, Error>) { if open { open = false; done.resume(returning: r) } }
            Task {
                do { finish(.success(try await page.pdf(kind, source, dark))) } catch { finish(.failure(error)) }
            }
            Task {
                try? await Task.sleep(for: Self.patience)
                finish(.failure(Failure(message: "วาดนานเกินไป")))
            }
        }
        switch result {
        case .success(let data):
            guard let image = NSImage(data: data), image.size.width > 0 else { throw Failure(message: "วาดไม่สำเร็จ") }
            return image
        case .failure(let e):
            // A script that hung holds the page: the next one gets a new page.
            self.page = nil
            throw e
        }
    }

    /// The hidden page and what is loaded in it.
    @MainActor
    private final class Page: NSObject, WKNavigationDelegate {
        private let web: WKWebView
        private var ready = false
        private var loaded: Set<String> = []
        private var waiting: CheckedContinuation<Void, Never>?

        override init() {
            web = ArtifactPreviewSecurity.makeWebView()
            super.init()
            web.frame = NSRect(x: 0, y: 0, width: 900, height: 600)
            web.navigationDelegate = self
        }

        private static let shell = """
        <!doctype html><html><head><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:">
        <style>html,body{margin:0;background:transparent}
        #out{display:inline-block;padding:4px;font:14px -apple-system,sans-serif}
        #out svg{display:block}</style></head><body><div id="out"></div></body></html>
        """

        private func start() async {
            guard !ready else { return }
            await withCheckedContinuation { c in
                waiting = c
                web.loadHTMLString(Self.shell, baseURL: nil)
            }
            ready = true
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            waiting?.resume()
            waiting = nil
        }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                     decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
            decisionHandler(ArtifactPreviewSecurity.allowsNavigation(action.request.url, artifact: true) ? .allow : .cancel)
        }

        private func need(_ name: String) async throws {
            guard !loaded.contains(name) else { return }
            guard let path = ChorusResources.path(forResource: name, ofType: "js"),
                  let js = try? String(contentsOfFile: path, encoding: .utf8) else { throw Failure(message: "ไม่พบตัววาดในแอป") }
            _ = try await web.evaluateJavaScript(js + "\n;0")
            if name.hasPrefix("katex"), let css = ChorusResources.path(forResource: "katex", ofType: "css"),
               let text = try? String(contentsOfFile: css, encoding: .utf8) {
                _ = try await web.callAsyncJavaScript(
                    "const s = document.createElement('style'); s.textContent = css; document.head.append(s);",
                    arguments: ["css": text], contentWorld: .page)
            }
            loaded.insert(name)
        }

        func pdf(_ kind: Kind, _ source: String, _ dark: Bool) async throws -> Data {
            await start()
            let body: String
            switch kind {
            case .mermaid:
                try await need("mermaid.min")
                body = """
                mermaid.initialize({startOnLoad: false, securityLevel: 'strict', theme: dark ? 'dark' : 'default',
                                    fontFamily: '-apple-system, sans-serif', flowchart: {useMaxWidth: false},
                                    sequence: {useMaxWidth: false}, gantt: {useMaxWidth: false}});
                await mermaid.parse(source);
                const {svg} = await mermaid.render('d' + Date.now(), source);
                out.innerHTML = svg;
                const s = out.querySelector('svg');
                const v = s.viewBox.baseVal;
                if (v && v.width) { s.style.maxWidth = 'none'; s.setAttribute('width', v.width); s.setAttribute('height', v.height); }
                """
            case .math:
                try await need("katex.min")
                body = """
                out.style.color = dark ? '#ECEEF3' : '#151821';
                katex.render(source, out, {displayMode: true, throwOnError: true, trust: false});
                // Asked for by name: a font not loaded yet leaves its glyphs blank.
                await Promise.all([...document.fonts].map(f => f.load()));
                """
            case .svg:
                // As an image: no script in it runs and nothing it names loads.
                body = """
                const i = new Image();
                i.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(source);
                await i.decode();
                if (!i.naturalWidth || !i.naturalHeight) { i.width = 400; }
                out.append(i);
                """
            }
            let script = """
            const out = document.getElementById('out');
            out.innerHTML = ''; out.style.color = '';
            document.querySelectorAll('body > :not(#out)').forEach(e => e.remove());
            \(body)
            const r = out.getBoundingClientRect();
            return [Math.ceil(r.width), Math.ceil(r.height)];
            """
            let size: Any?
            do {
                size = try await web.callAsyncJavaScript(script, arguments: ["source": source, "dark": dark], contentWorld: .page)
            } catch {
                let said = (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String ?? error.localizedDescription
                throw Failure(message: String(said.split(separator: "\n").prefix(3).joined(separator: "\n").prefix(300)))
            }
            guard let wh = size as? [Double], wh.count == 2, wh[0] > 0, wh[1] > 0 else { throw Failure(message: "ไม่มีอะไรให้วาด") }
            let rect = CGRect(x: 0, y: 0, width: min(wh[0], 6000), height: min(wh[1], 6000))
            web.frame.size = CGSize(width: max(900, rect.width), height: max(600, rect.height))
            let config = WKPDFConfiguration()
            config.rect = rect
            config.allowTransparentBackground = true
            return try await web.pdf(configuration: config)
        }
    }
}
