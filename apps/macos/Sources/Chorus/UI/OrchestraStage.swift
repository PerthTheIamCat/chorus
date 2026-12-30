import AppKit
import SwiftUI

// The orchestra seen at work: the lead in the middle, one platform per
// sub-agent around it, a tower that grows a floor for each file it touches,
// and work travelling between them. Drag turns the stage, pinch zooms, a press
// picks an agent, a double press opens its chat.
//
// Drawn with Core Animation: what keeps moving is handed to the render server
// once and costs the app nothing per frame. It only shows what the ledger says;
// the list under it holds the same facts for anyone who cannot see it.

struct StageNode: Equatable, Identifiable {
    enum State: Equatable { case running, waiting, failed, cancelled, done, resting }
    static let lead: Int64 = -1

    let id: Int64
    let name: String
    let note: String
    let provider: String
    let state: State
    let files: Int

    init(id: Int64, name: String, note: String, provider: String, state: State, files: Int = 0) {
        self.id = id
        self.name = name
        self.note = note
        self.provider = provider
        self.state = state
        self.files = files
    }

    init(_ s: Engine.SubagentInfo, name: String? = nil) {
        let state: State = switch s.status {
        case "running": .running
        case "waiting": .waiting
        case "failed": .failed
        case "cancelled": .cancelled
        default: .done
        }
        self.init(id: s.id, name: name ?? s.role, note: SubStatus.label(s.status), provider: s.model ?? s.role, state: state, files: s.files_touched.count)
    }
}

/// Where things land on screen. The ground is x/y, up is z; one unit is about
/// the width of a platform.
struct StageProjection: Equatable {
    var yaw: CGFloat = 0.42
    /// How far the ground is tipped towards the eye: 0 edge-on, 1 from above.
    var pitch: CGFloat = 0.5
    var scale: CGFloat = 60
    var centre: CGPoint = .zero

    func point(_ x: CGFloat, _ y: CGFloat, _ z: CGFloat = 0) -> CGPoint {
        let (s, c) = (sin(yaw), cos(yaw))
        let across = x * c - y * s, away = x * s + y * c
        return CGPoint(x: centre.x + across * scale, y: centre.y + (away * pitch - z * (1 - pitch * pitch).squareRoot()) * scale)
    }

    /// Larger is nearer the eye.
    func depth(_ x: CGFloat, _ y: CGFloat) -> CGFloat { x * sin(yaw) + y * cos(yaw) }

    /// Seats for `n` around the lead: one ring up to eight, then a second one
    /// outside it.
    static func seats(_ n: Int) -> [CGPoint] {
        func ring(_ count: Int, _ radius: CGFloat, _ from: CGFloat) -> [CGPoint] {
            (0..<count).map { i in
                let a = from + 2 * .pi * CGFloat(i) / CGFloat(max(count, 1))
                return CGPoint(x: cos(a) * radius, y: sin(a) * radius)
            }
        }
        if n <= 8 { return ring(n, n > 5 ? 2.7 : 2.25, 0) }
        return ring(8, 2.6, 0) + ring(n - 8, 4.3, 0.3)
    }
}

struct OrchestraStage: View {
    let nodes: [StageNode]
    @Binding var picked: Int64?
    var open: (Int64) -> Void = { _ in }
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Scene(nodes: nodes, picked: $picked, still: reduceMotion, dark: scheme == .dark, open: open)
            .accessibilityElement()
            .accessibilityLabel("ภาพทีม: \(nodes.map { "\($0.name) \($0.note)" }.joined(separator: ", "))")
    }

    private struct Scene: NSViewRepresentable {
        let nodes: [StageNode]
        @Binding var picked: Int64?
        let still: Bool
        let dark: Bool
        let open: (Int64) -> Void

        func makeNSView(context: Context) -> StageView { StageView() }
        func updateNSView(_ v: StageView, context: Context) {
            v.pick = { picked = $0 }
            v.open = open
            v.show(nodes, picked: picked, still: still, dark: dark)
        }
    }
}

final class StageView: NSView {
    var pick: (Int64?) -> Void = { _ in }
    var open: (Int64) -> Void = { _ in }

    private var nodes: [StageNode] = []
    private var picked: Int64?
    private var hovered: Int64?
    private var still = false
    private var dark = false
    private var zoom: CGFloat = 1
    private(set) var view = StageProjection()
    private var towers: [Int64: Tower] = [:]
    private var links: [Int64: Link] = [:]
    private let ground = CAShapeLayer()
    private let fade = CAGradientLayer()
    /// Degrees per second left over from a drag, spent by `glide`.
    private var spin: CGFloat = 0
    private var glide: CADisplayLink?
    private var dragged = false
    private var lastDrag: (at: CGPoint, time: TimeInterval) = (.zero, 0)

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.masksToBounds = true
        fade.type = .radial
        fade.startPoint = CGPoint(x: 0.5, y: 0.5)
        fade.endPoint = CGPoint(x: 1, y: 1)
        fade.colors = [NSColor.black.cgColor, NSColor.black.withAlphaComponent(0.5).cgColor, NSColor.clear.cgColor]
        ground.mask = fade
        ground.fillColor = nil
        ground.lineWidth = 1
        ground.zPosition = -1000
        layer?.addSublayer(ground)
    }

    required init?(coder: NSCoder) { nil }

    override var isFlipped: Bool { true }
    override var mouseDownCanMoveWindow: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { stopGliding() }
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        towers.values.forEach { $0.relabel(scale: window?.backingScaleFactor ?? 2, dark: dark) }
    }

    override func layout() {
        super.layout()
        place()
    }

    func show(_ new: [StageNode], picked: Int64?, still: Bool, dark: Bool) {
        guard new != nodes || picked != self.picked || still != self.still || dark != self.dark else { return }
        let restyle = dark != self.dark || still != self.still
        let before = Dictionary(uniqueKeysWithValues: nodes.map { ($0.id, $0) })
        nodes = new
        self.picked = picked
        self.still = still
        self.dark = dark
        let ids = Set(new.map(\.id))
        for (id, t) in towers where !ids.contains(id) { t.removeFromSuperlayer(); towers[id] = nil; links[id]?.removeFromSuperlayer(); links[id] = nil }
        var arrived = 0
        for n in new {
            if n.id != StageNode.lead, links[n.id] == nil {
                let l = Link()
                links[n.id] = l
                layer?.addSublayer(l)
            }
            if let t = towers[n.id] {
                if before[n.id] != n || restyle { t.set(n, scale: window?.backingScaleFactor ?? 2, dark: dark, still: still) }
            } else {
                let t = Tower()
                towers[n.id] = t
                layer?.addSublayer(t)
                t.set(n, scale: window?.backingScaleFactor ?? 2, dark: dark, still: still)
                if !still { t.arrive(after: Double(arrived) * 0.07) }
                arrived += 1
            }
        }
        place()
    }

    // MARK: laying out

    private func seat(_ i: Int) -> CGPoint {
        i == 0 ? .zero : StageProjection.seats(nodes.count - 1)[i - 1]
    }

    private func place() {
        guard bounds.width > 20, bounds.height > 20 else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        let reach = nodes.count > 9 ? 4.9 : nodes.count > 6 ? 3.3 : nodes.count > 1 ? 2.85 : 1.6
        let wide = (bounds.width - 96) / (2 * reach)
        // The tallest stack may stand at the back, under its name.
        let rise = 0.3 + 0.18 * CGFloat(towers.values.map(\.height).max() ?? 1)
        let tall = (bounds.height - 118) / (2 * reach * view.pitch + rise)
        view.scale = min(max(min(wide, tall), 18), 92) * zoom
        view.centre = CGPoint(x: bounds.midX, y: bounds.midY + 14 + rise * view.scale / 2)
        fade.frame = bounds
        drawGround(reach + 2)
        for (i, n) in nodes.enumerated() {
            let s = seat(i)
            guard let t = towers[n.id] else { continue }
            let up = hovered == n.id || picked == n.id
            t.zPosition = view.depth(s.x, s.y) * 10 + (up ? 500 : 0)
            // The one in the middle needs no name until asked: whoever stands
            // in front of it would cover it.
            t.named = i > 0 || nodes.count == 1 || up
            t.place(at: s, in: view, picked: picked == n.id, hovered: hovered == n.id)
            links[n.id]?.place(from: .zero, to: s, in: view, node: n, still: still, dark: dark)
            links[n.id]?.zPosition = -500
        }
    }

    private func drawGround(_ reach: CGFloat) {
        let p = CGMutablePath()
        for i in stride(from: -reach.rounded(.up), through: reach.rounded(.up), by: 1) {
            p.move(to: view.point(i, -reach)); p.addLine(to: view.point(i, reach))
            p.move(to: view.point(-reach, i)); p.addLine(to: view.point(reach, i))
        }
        ground.path = p
        ground.strokeColor = StageInk(dark).grid
    }

    // MARK: hands

    private func node(at p: CGPoint) -> Int64? {
        towers.filter { $0.value.covers(p) }.max { $0.value.zPosition < $1.value.zPosition }?.key
    }

    private func local(_ e: NSEvent) -> CGPoint { convert(e.locationInWindow, from: nil) }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self))
    }

    override func mouseMoved(with event: NSEvent) { hover(node(at: local(event))) }
    override func mouseExited(with event: NSEvent) { hover(nil) }

    private func hover(_ id: Int64?) {
        guard id != hovered else { return }
        hovered = id
        (id == nil ? NSCursor.openHand : .pointingHand).set()
        place()
    }

    override func mouseDown(with event: NSEvent) {
        stopGliding()
        dragged = false
        lastDrag = (local(event), event.timestamp)
    }

    override func mouseDragged(with event: NSEvent) {
        let p = local(event), dx = p.x - lastDrag.at.x, dy = p.y - lastDrag.at.y
        if !dragged, hypot(dx, dy) < 3 { return }
        dragged = true
        NSCursor.closedHand.set()
        let turn = -dx * 0.008
        view.yaw += turn
        view.pitch = min(max(view.pitch + dy * 0.002, 0.34), 0.78)
        let dt = event.timestamp - lastDrag.time
        if dt > 0 { spin = min(max(turn / dt, -6), 6) }
        lastDrag = (p, event.timestamp)
        place()
    }

    override func mouseUp(with event: NSEvent) {
        if dragged {
            NSCursor.openHand.set()
            // Let go while moving and it turns on a little.
            if !still, event.timestamp - lastDrag.time < 0.05, abs(spin) > 0.3 { startGliding() }
            return
        }
        let hit = node(at: local(event))
        if event.clickCount == 2, let hit { open(hit) } else if event.clickCount == 1 { pick(hit == picked ? nil : hit) }
    }

    override func magnify(with event: NSEvent) { zoom(by: 1 + event.magnification) }

    /// Two fingers scroll the panel as everywhere else; with ⌘ they zoom.
    override func scrollWheel(with event: NSEvent) {
        if event.modifierFlags.contains(.command) { zoom(by: 1 + event.scrollingDeltaY * 0.004) } else { super.scrollWheel(with: event) }
    }

    private func zoom(by f: CGFloat) {
        zoom = min(max(zoom * f, 0.6), 2.4)
        place()
    }

    private func startGliding() {
        glide = displayLink(target: self, selector: #selector(step(_:)))
        glide?.add(to: .main, forMode: .common)
    }

    private func stopGliding() {
        glide?.invalidate()
        glide = nil
    }

    @objc private func step(_ link: CADisplayLink) {
        let dt = CGFloat(link.targetTimestamp - link.timestamp)
        view.yaw += spin * dt
        spin *= pow(0.03, dt)
        if abs(spin) < 0.04 { stopGliding() }
        place()
    }
}

/// Colours of the stage in one appearance.
private struct StageInk {
    let dark: Bool
    init(_ dark: Bool) { self.dark = dark }

    func cg(_ c: Color, _ alpha: CGFloat = 1) -> CGColor { mix(c, .black, 0, alpha) }

    /// `c` moved towards `other`, resolved for this appearance.
    func mix(_ c: Color, _ other: NSColor, _ amount: CGFloat, _ alpha: CGFloat = 1) -> CGColor {
        var out = NSColor.gray
        NSAppearance(named: dark ? .darkAqua : .aqua)?.performAsCurrentDrawingAppearance {
            let base = NSColor(c).usingColorSpace(.sRGB) ?? .gray
            out = (base.blended(withFraction: amount, of: other) ?? base)
            out = out.withAlphaComponent(base.alphaComponent * alpha)
        }
        return out.cgColor
    }

    var grid: CGColor { cg(Palette.text, dark ? 0.09 : 0.07) }

    func tint(_ s: StageNode.State) -> Color {
        switch s {
        case .running: Palette.accent
        case .waiting: Palette.warn
        case .failed: Palette.bad
        case .done: Palette.ok
        case .cancelled, .resting: Palette.text3
        }
    }
}

/// A slab with rounded corners, seen from the eye: its top and the sides that
/// face it, darker as they turn away from the light.
private final class Slab: CALayer {
    private let sides = (0..<3).map { _ in CAShapeLayer() }
    private let top = CAShapeLayer()
    private(set) var outline = CGPath(rect: .zero, transform: nil)

    override init() {
        super.init()
        (sides + [top]).forEach(addSublayer)
        top.lineWidth = 1
        sides.forEach { $0.lineWidth = 0.6 }
    }

    override init(layer: Any) { super.init(layer: layer) }
    required init?(coder: NSCoder) { nil }

    func paint(_ c: Color, _ ink: StageInk, alpha: CGFloat = 1) {
        let shade: [CGFloat] = ink.dark ? [0.30, 0.46, 0.60] : [0.12, 0.24, 0.36]
        for (l, s) in zip(sides, shade) {
            l.fillColor = ink.mix(c, .black, s, alpha)
            l.strokeColor = l.fillColor
        }
        top.fillColor = ink.mix(c, .white, ink.dark ? 0.06 : 0.16, alpha)
        top.strokeColor = ink.mix(c, .white, ink.dark ? 0.32 : 0.55, alpha)
    }

    /// Corners of a rounded square of half-width `r`, counter-clockwise.
    private static func corners(_ r: CGFloat) -> [CGPoint] {
        let round = r * 0.36, steps = 5
        return (0..<4).flatMap { q -> [CGPoint] in
            let a0 = CGFloat(q) * .pi / 2
            let (sx, sy): (CGFloat, CGFloat) = [(1, 1), (-1, 1), (-1, -1), (1, -1)][q]
            return (0...steps).map { i in
                let a = a0 + .pi / 2 * CGFloat(i) / CGFloat(steps)
                return CGPoint(x: sx * (r - round) + cos(a) * round, y: sy * (r - round) + sin(a) * round)
            }
        }
    }

    /// Relative to `origin`, the tower's own place on screen.
    func shape(at c: CGPoint, half r: CGFloat, from z0: CGFloat, to z1: CGFloat, in v: StageProjection, origin: CGPoint) {
        let ring = Self.corners(r)
        func on(_ p: CGPoint, _ z: CGFloat) -> CGPoint {
            let q = v.point(c.x + p.x, c.y + p.y, z)
            return CGPoint(x: q.x - origin.x, y: q.y - origin.y)
        }
        let paths = sides.map { _ in CGMutablePath() }
        let whole = CGMutablePath()
        for i in ring.indices {
            let a = ring[i], b = ring[(i + 1) % ring.count]
            let nx = b.y - a.y, ny = a.x - b.x
            // Facing away from the eye: hidden behind the rest.
            guard v.depth(nx, ny) > 0 else { continue }
            // The light comes from the left of the screen, wherever it is turned.
            let across = (nx * cos(v.yaw) - ny * sin(v.yaw)) / max(hypot(nx, ny), 0.0001)
            let q = [on(a, z1), on(b, z1), on(b, z0), on(a, z0)]
            paths[across < -0.33 ? 0 : across < 0.45 ? 1 : 2].addLines(between: q)
            whole.addLines(between: q)
        }
        for (l, p) in zip(sides, paths) { l.path = p }
        let lid = CGMutablePath()
        lid.addLines(between: ring.map { on($0, z1) })
        lid.closeSubpath()
        top.path = lid
        whole.addPath(lid)
        outline = whole
    }
}

/// One agent: platform, floors, name.
private final class Tower: CALayer {
    private let shadow = CAShapeLayer()
    private let ring = CAShapeLayer()
    private let pulse = CAShapeLayer()
    private let base = Slab()
    private var floors: [Slab] = []
    private let badge = CALayer()
    private let label = CALayer()
    private var node: StageNode?
    private var ink = StageInk(false)
    private static let most = 6

    override init() {
        super.init()
        [shadow, pulse, ring, base, badge, label].forEach(addSublayer)
        shadow.zPosition = -3
        pulse.zPosition = -2
        ring.zPosition = -1
        badge.zPosition = 50
        label.zPosition = 51
        ring.fillColor = nil
        pulse.fillColor = nil
        pulse.opacity = 0
        ring.lineWidth = 2
        pulse.lineWidth = 2
    }

    override init(layer: Any) { super.init(layer: layer) }
    required init?(coder: NSCoder) { nil }

    private var lead: Bool { node?.id == StageNode.lead }
    private var half: CGFloat { lead ? 0.7 : 0.52 }
    var height: Int { floors.count }
    private var count: Int { lead ? 2 : 1 + min(node?.files ?? 0, Self.most - 1) }

    @MainActor func set(_ n: StageNode, scale: CGFloat, dark: Bool, still: Bool) {
        node = n
        ink = StageInk(dark)
        while floors.count > count { floors.removeLast().removeFromSuperlayer() }
        while floors.count < count {
            let f = Slab()
            f.zPosition = CGFloat(floors.count + 1)
            floors.append(f)
            addSublayer(f)
            if !still { fadeIn(f) }
        }
        let tint = ink.tint(n.state)
        let quiet = n.state == .cancelled
        base.paint(Palette.elevated, ink, alpha: quiet ? 0.6 : 1)
        floors.forEach { $0.paint(tint, ink, alpha: quiet ? 0.45 : 1) }
        shadow.fillColor = NSColor.black.withAlphaComponent(dark ? 0.34 : 0.10).cgColor
        pulse.strokeColor = ink.cg(tint)
        relabel(scale: scale, dark: dark)

        let alive = n.state == .running || n.state == .waiting
        badge.removeAnimation(forKey: "float")
        pulse.removeAnimation(forKey: "pulse")
        guard alive, !still else { return }
        // Waiting breathes slowly, working is brisk.
        let beat = n.state == .waiting ? 2.4 : 1.8
        if n.state == .running {
            let up = CABasicAnimation(keyPath: "transform.translation.y")
            up.fromValue = 0
            up.toValue = -5
            up.duration = 1.1
            up.autoreverses = true
            up.repeatCount = .infinity
            up.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            badge.add(up, forKey: "float")
        }
        let grow = CABasicAnimation(keyPath: "transform.scale")
        grow.fromValue = 1
        grow.toValue = 1.5
        let out = CABasicAnimation(keyPath: "opacity")
        out.fromValue = 0.75
        out.toValue = 0
        let both = CAAnimationGroup()
        both.animations = [grow, out]
        both.duration = beat
        both.repeatCount = .infinity
        both.timingFunction = CAMediaTimingFunction(name: .easeOut)
        pulse.add(both, forKey: "pulse")
    }

    private func fadeIn(_ l: CALayer) {
        let drop = CASpringAnimation(keyPath: "transform.translation.y")
        drop.fromValue = -26
        drop.toValue = 0
        drop.damping = 13
        drop.initialVelocity = 2
        drop.duration = drop.settlingDuration
        let show = CABasicAnimation(keyPath: "opacity")
        show.fromValue = 0
        show.duration = 0.18
        l.add(drop, forKey: "drop")
        l.add(show, forKey: "show")
    }

    /// Drops onto the stage.
    func arrive(after delay: Double) {
        let drop = CASpringAnimation(keyPath: "transform.translation.y")
        drop.fromValue = -60
        drop.toValue = 0
        drop.damping = 14
        drop.stiffness = 120
        drop.duration = drop.settlingDuration
        let show = CABasicAnimation(keyPath: "opacity")
        show.fromValue = 0
        show.duration = 0.22
        for a in [drop, show] as [CABasicAnimation] {
            a.beginTime = convertTime(CACurrentMediaTime(), from: nil) + delay
            a.fillMode = .backwards
            add(a, forKey: a === drop ? "arrive" : "appear")
        }
    }

    @MainActor func relabel(scale: CGFloat, dark: Bool) {
        guard let n = node else { return }
        StageArt.put(StageArt.badge(n, dark: dark, scale: scale), on: badge, scale: scale)
        StageArt.put(StageArt.label(n, dark: dark, scale: scale), on: label, scale: scale)
    }

    var named = true { didSet { if named != oldValue { label.isHidden = !named } } }

    func place(at s: CGPoint, in v: StageProjection, picked: Bool, hovered: Bool) {
        guard let n = node else { return }
        let o = v.point(s.x, s.y)
        position = o
        // One that failed has sunk; one under the pointer rises.
        let z: CGFloat = n.state == .failed ? -0.12 : hovered || picked ? 0.12 : 0
        let floor: CGFloat = 0.15, gap: CGFloat = 0.05
        base.shape(at: s, half: half, from: z, to: z + 0.16, in: v, origin: o)
        var h = z + 0.16
        for f in floors {
            f.shape(at: s, half: half * 0.66, from: h + gap, to: h + gap + floor, in: v, origin: o)
            h += gap + floor
        }
        func disc(_ r: CGFloat) -> CGPath {
            CGPath(ellipseIn: CGRect(x: -r * v.scale, y: -r * v.scale * v.pitch, width: 2 * r * v.scale, height: 2 * r * v.scale * v.pitch), transform: nil)
        }
        shadow.path = disc(half * 1.28)
        ring.path = disc(half * 1.42)
        ring.strokeColor = picked ? ink.cg(Palette.accent) : hovered ? ink.cg(Palette.text3, 0.6) : nil
        pulse.path = disc(half * 1.2)
        let top = v.point(s.x, s.y, h)
        badge.position = CGPoint(x: 0, y: top.y - o.y - badge.bounds.height / 2 - 4)
        // Behind the lead a name under the platform would cover whoever stands
        // in front, so there it goes over the head.
        let behind = !lead && v.depth(s.x, s.y) < -0.8
        label.position = CGPoint(x: 0, y: behind
            ? badge.position.y - (badge.bounds.height + label.bounds.height) / 2 + 3
            : half * 1.3 * v.scale * v.pitch + label.bounds.height / 2 + 5)
    }

    func covers(_ p: CGPoint) -> Bool {
        let q = CGPoint(x: p.x - position.x, y: p.y - position.y)
        return badge.frame.contains(q) || (named && label.frame.contains(q)) || ([base] + floors).contains { $0.outline.contains(q) }
    }
}

/// The way between the lead and one agent, and what travels on it.
private final class Link: CALayer {
    private let line = CAShapeLayer()
    private var dots: [CALayer] = []
    private var was: (StageNode.State, Bool, Bool)?

    override init() {
        super.init()
        line.fillColor = nil
        line.lineCap = .round
        addSublayer(line)
    }

    override init(layer: Any) { super.init(layer: layer) }
    required init?(coder: NSCoder) { nil }

    func place(from a: CGPoint, to b: CGPoint, in v: StageProjection, node: StageNode, still: Bool, dark: Bool) {
        let ink = StageInk(dark)
        let d = max(hypot(b.x - a.x, b.y - a.y), 0.01)
        // From edge to edge of the two platforms, arching a little.
        let ua = 0.86 / d, ub = 1 - 0.68 / d
        let from = v.point(a.x + (b.x - a.x) * ua, a.y + (b.y - a.y) * ua, 0.04)
        let to = v.point(a.x + (b.x - a.x) * ub, a.y + (b.y - a.y) * ub, 0.04)
        let mid = v.point((a.x + b.x) / 2, (a.y + b.y) / 2, 0.42)
        let path = CGMutablePath()
        path.move(to: from)
        path.addQuadCurve(to: to, control: mid)
        line.path = path
        for (i, dot) in dots.enumerated() {
            // The path moved with the stage: carry on along the new one.
            guard let old = dot.animation(forKey: "go") as? CAAnimationGroup else { continue }
            let start = old.beginTime
            dot.add(Self.travel(path, back: i % 2 == 1, begin: start), forKey: "go")
        }
        if let was, was == (node.state, still, dark) { return }
        was = (node.state, still, dark)

        let live = node.state == .running
        line.strokeColor = ink.cg(ink.tint(node.state), live ? 0.75 : node.state == .cancelled ? 0.25 : 0.45)
        line.lineWidth = live ? 2 : 1.5
        line.lineDashPattern = live || node.state == .waiting ? [2, 7] : node.state == .failed ? [5, 5] : nil
        line.removeAnimation(forKey: "flow")
        dots.forEach { $0.removeFromSuperlayer() }
        dots = []
        guard live, !still else { return }
        let flow = CABasicAnimation(keyPath: "lineDashPhase")
        flow.fromValue = 9
        flow.toValue = 0
        flow.duration = 0.7
        flow.repeatCount = .infinity
        line.add(flow, forKey: "flow")
        for i in 0..<3 {
            let dot = CALayer()
            dot.bounds = CGRect(x: 0, y: 0, width: 7, height: 7)
            dot.cornerRadius = 3.5
            dot.opacity = 0
            dot.backgroundColor = ink.mix(Palette.accent, .white, dark ? 0.45 : 0.1)
            dot.shadowColor = ink.cg(Palette.accent)
            dot.shadowOpacity = 0.9
            dot.shadowRadius = 5
            dot.shadowOffset = .zero
            addSublayer(dot)
            dots.append(dot)
            let begin = convertTime(CACurrentMediaTime(), from: nil) - Double(i) * 0.8
            dot.add(Self.travel(path, back: i % 2 == 1, begin: begin), forKey: "go")
        }
    }

    private static func travel(_ path: CGPath, back: Bool, begin: CFTimeInterval) -> CAAnimationGroup {
        let move = CAKeyframeAnimation(keyPath: "position")
        move.path = path
        move.calculationMode = .paced
        move.speed = 1
        if back {
            move.keyTimes = nil
            move.path = reversed(path)
        }
        let show = CAKeyframeAnimation(keyPath: "opacity")
        show.values = [0, 1, 1, 0]
        show.keyTimes = [0, 0.15, 0.85, 1]
        let g = CAAnimationGroup()
        g.animations = [move, show]
        g.duration = 2.4
        g.repeatCount = .infinity
        g.beginTime = begin
        g.isRemovedOnCompletion = false
        return g
    }

    private static func reversed(_ p: CGPath) -> CGPath {
        var a = CGPoint.zero, b = CGPoint.zero, c = CGPoint.zero
        p.applyWithBlock { e in
            switch e.pointee.type {
            case .moveToPoint: a = e.pointee.points[0]
            case .addQuadCurveToPoint: c = e.pointee.points[0]; b = e.pointee.points[1]
            default: break
            }
        }
        let out = CGMutablePath()
        out.move(to: b)
        out.addQuadCurve(to: a, control: c)
        return out
    }
}

/// The upright parts: who it is, and how it is going.
@MainActor
private enum StageArt {
    static func put(_ image: CGImage?, on layer: CALayer, scale: CGFloat) {
        layer.contents = image
        layer.contentsScale = scale
        layer.bounds.size = image.map { CGSize(width: CGFloat($0.width) / scale, height: CGFloat($0.height) / scale) } ?? .zero
    }

    private static func render(_ view: some View, dark: Bool, scale: CGFloat) -> CGImage? {
        let r = ImageRenderer(content: view.environment(\.colorScheme, dark ? .dark : .light))
        r.scale = scale
        var made: CGImage?
        NSAppearance(named: dark ? .darkAqua : .aqua)?.performAsCurrentDrawingAppearance { made = r.cgImage }
        return made
    }

    static func badge(_ n: StageNode, dark: Bool, scale: CGFloat) -> CGImage? {
        let lead = n.id == StageNode.lead
        return render(
            ProviderAvatar(provider: n.provider, size: lead ? 36 : 28)
                .shadow(color: .black.opacity(dark ? 0.5 : 0.16), radius: 4, y: 2)
                .overlay(alignment: .bottomTrailing) {
                    if let mark = mark(n.state) {
                        Image(systemName: mark).font(.system(size: 8, weight: .black)).foregroundStyle(.white)
                            .frame(width: 15, height: 15).background(StageInk(dark).tint(n.state), in: Circle())
                            .overlay(Circle().strokeBorder(Palette.elevated, lineWidth: 1.5)).offset(x: 5, y: 5)
                    }
                }
                .padding(8), dark: dark, scale: scale)
    }

    private static func mark(_ s: StageNode.State) -> String? {
        switch s {
        case .done: "checkmark"
        case .failed: "xmark"
        case .waiting: "questionmark"
        default: nil
        }
    }

    static func label(_ n: StageNode, dark: Bool, scale: CGFloat) -> CGImage? {
        render(
            VStack(spacing: 1) {
                Text(n.name).font(.system(size: 11.5, weight: .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                HStack(spacing: 4) {
                    Circle().fill(StageInk(dark).tint(n.state)).frame(width: 5, height: 5)
                    Text(n.files > 0 ? "\(n.note) · \(n.files) ไฟล์" : n.note).font(.system(size: 10.5)).foregroundStyle(Palette.text2).lineLimit(1)
                }
            }
            .frame(maxWidth: 104)
            .padding(.horizontal, 7).padding(.vertical, 3)
            .fixedSize()
            .background(Palette.window.opacity(0.92), in: RoundedRectangle(cornerRadius: 6, style: .continuous)), dark: dark, scale: scale)
    }
}
