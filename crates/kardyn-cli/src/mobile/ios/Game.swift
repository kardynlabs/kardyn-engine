import UIKit
import QuartzCore
import Metal
import KardynMobile

@main
final class App: UIResponder, UIApplicationDelegate {
    var window: UIWindow?
    private let game = GameView()

    func application(_ app: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        let controller = UIViewController()
        controller.view = game
        let root = UIWindow(frame: UIScreen.main.bounds)
        root.rootViewController = controller
        window = root
        root.makeKeyAndVisible()
        return true
    }

    func applicationDidBecomeActive(_ application: UIApplication) { game.resume() }
    func applicationWillResignActive(_ application: UIApplication) { game.pause() }
    func applicationDidEnterBackground(_ application: UIApplication) { game.pause() }
}

final class GameView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    private var handle: OpaquePointer?
    private let restart = UIButton(type: .system)
    private var link: CADisplayLink?
    private var attached = false
    private var ids: [ObjectIdentifier: UInt64] = [:]
    private var serial: UInt64 = 0
    private var start = 0.0, previous = 0.0, longest = 0.0
    private var frames = 0
    private var geometry: [CGFloat] = []

    init() {
        super.init(frame: .zero)
        isMultipleTouchEnabled = true
        isOpaque = true
        restart.configuration = .filled()
        restart.addTarget(self, action: #selector(retryGame), for: .touchUpInside)
        restart.isHidden = true
        restart.translatesAutoresizingMaskIntoConstraints = false
        addSubview(restart)
        NSLayoutConstraint.activate([
            restart.centerXAnchor.constraint(equalTo: safeAreaLayoutGuide.centerXAnchor),
            restart.centerYAnchor.constraint(equalTo: safeAreaLayoutGuide.centerYAnchor),
            restart.widthAnchor.constraint(lessThanOrEqualTo: safeAreaLayoutGuide.widthAnchor)
        ])
    }

    required init?(coder: NSCoder) { return nil }
    deinit { if let handle { kardyn_close(handle) } }

    private func fail(_ reason: String) {
        pause()
        if let handle { kardyn_close(handle) }
        handle = nil
        restart.setTitle(reason + ". Tap to restart", for: .normal)
        restart.isHidden = false
    }

    @objc private func retryGame() {
        restart.isHidden = true
        resume()
    }

    func pause() {
        link?.invalidate()
        link = nil
        detach()
    }

    func resume() {
        guard link == nil, restart.isHidden else { return }
        if handle == nil {
            let root = Bundle.main.bundleURL.appendingPathComponent("GameData")
            guard let entry = try? String(contentsOf: root.appendingPathComponent("entry.txt"), encoding: .utf8),
                  let scene = kardyn_open(root.appendingPathComponent("game").appendingPathComponent(entry).path)
            else { fail("Game could not start"); return }
            handle = scene
        }
        let timer = CADisplayLink(target: self, selector: #selector(frame(_:)))
        timer.preferredFramesPerSecond = 60
        link = timer
        timer.add(to: .main, forMode: .common)
        refresh()
    }

    private func detach() {
        if attached, let handle { kardyn_detach(handle) }
        ids.removeAll()
        attached = false
        start = 0
        longest = 0
        frames = 0
    }

    override func layoutSubviews() { super.layoutSubviews(); refresh() }
    override func safeAreaInsetsDidChange() { super.safeAreaInsetsDidChange(); refresh() }
    override func didMoveToWindow() { super.didMoveToWindow(); refresh() }

    private func refresh() {
        guard link != nil, let handle, let window = window, bounds.width > 0, bounds.height > 0 else {
            detach()
            return
        }
        let scale = window.screen.scale
        let size = CGSize(width: (bounds.width * scale).rounded(), height: (bounds.height * scale).rounded())
        let safe = safeAreaInsets
        let next = [size.width, size.height, scale, safe.left, safe.top, safe.right, safe.bottom]
        if attached && next == geometry { return }
        detach()
        geometry = next
        let metal = layer as! CAMetalLayer
        metal.contentsScale = scale
        metal.drawableSize = size
        attached = kardyn_attach(handle, Unmanaged.passUnretained(metal).toOpaque(),
            UInt32(size.width), UInt32(size.height), Float(scale), Float(safe.left * scale),
            Float(safe.top * scale), Float(safe.right * scale), Float(safe.bottom * scale))
        guard attached else { fail("Metal unavailable"); return }
        print("Kardyn Metal viewport", next)
    }

    @objc private func frame(_ display: CADisplayLink) {
        guard attached, let handle else { return }
        let time = display.timestamp
        let tick = kardyn_step(handle, UInt64(time * 1e9))
        if tick == -1 { detach(); refresh(); return }
        if tick == -2 { fail("Game interrupted"); return }
        guard tick >= 0 else { return }
        if start == 0 { start = time; previous = time }
        longest = max(longest, time - previous)
        previous = time
        frames += 1
        if time - start >= 5 {
            print("Kardyn tick", tick, "fps", Double(frames - 1) / (time - start), "maxGapMs", longest * 1000)
            start = time
            frames = 1
            longest = 0
        }
    }

    private func send(_ touches: Set<UITouch>, _ phase: Int32) {
        guard attached, let handle else { return }
        for touch in touches {
            let key = ObjectIdentifier(touch)
            if phase == 0 { serial &+= 1; ids[key] = serial }
            guard let id = ids[key] else { continue }
            let p = touch.location(in: self)
            kardyn_touch(handle, id, phase, Float(p.x * layer.contentsScale), Float(p.y * layer.contentsScale))
            if phase >= 2 { ids.removeValue(forKey: key) }
        }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { send(touches, 0) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { send(touches, 1) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { send(touches, 2) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { send(touches, 3) }
}
