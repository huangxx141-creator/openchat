import LocalAuthentication
import UIKit
import UserNotifications

@main
final class AppDelegate: UIResponder, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(_ application: UIApplication,
                     shouldAllowExtensionPointIdentifier extensionPointIdentifier: UIApplication.ExtensionPointIdentifier) -> Bool {
        extensionPointIdentifier != .keyboard
    }

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        return true
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler completion: @escaping (UNNotificationPresentationOptions) -> Void) {
        completion([.banner])
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private let core = CoreSession()
    private var shield: UIWindow?
    private let status = UILabel()
    private let retry = UIButton(type: .system)
    private var active = false, started = false, busy = false, refreshing = false, ready = false
    private var generation = 0
    private var timer: Timer?
    private var challenge: LAContext?
    private var needsChallenge = false
    private var failedMessage: String?
    private var lastPage: NSDictionary?
    private var requestRevision = 0, displayedRevision = 0
    private var authResult: Bool?
    private lazy var chat: ChatViewController = {
        let vc = ChatViewController { [weak self] action, fields in
            guard let self, self.visible, !self.busy, self.challenge == nil,
                  !["auth_ok", "auth_cancel", "background", "start"].contains(action) else { return }
            self.send(action, fields)
        }
        vc.qrImage = InviteQR.image
        vc.onScan = { [weak self] done in
            guard let self, self.visible, self.chat.presentedViewController == nil else { return }
            let current = self.generation
            let scan = QRScanner { [weak self] code in
                guard let self, self.generation == current, self.visible else { return }
                done(code)
            }
            self.chat.present(scan, animated: true)
        }
        vc.onNotifications = { [weak self] in self?.notificationAccess() }
        return vc
    }()

    private var capturing: Bool { window?.windowScene?.screen.isCaptured ?? true }
    private var visible: Bool { active && !capturing && UIApplication.shared.isProtectedDataAvailable }

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let main = UIWindow(windowScene: scene)
        main.rootViewController = chat
        window = main
        main.makeKeyAndVisible()
        let cover = UIWindow(windowScene: scene)
        cover.windowLevel = .alert + 1
        let vc = UIViewController()
        vc.view.backgroundColor = .systemBackground
        status.font = .preferredFont(forTextStyle: .headline)
        status.adjustsFontForContentSizeCategory = true
        status.textAlignment = .center
        status.numberOfLines = 0
        retry.setTitle("重试", for: .normal)
        retry.addTarget(self, action: #selector(retryOpen), for: .touchUpInside)
        let stack = UIStackView(arrangedSubviews: [status, retry])
        stack.axis = .vertical
        stack.spacing = 16
        stack.translatesAutoresizingMaskIntoConstraints = false
        vc.view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerYAnchor.constraint(equalTo: vc.view.safeAreaLayoutGuide.centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: vc.view.safeAreaLayoutGuide.leadingAnchor, constant: 24),
            stack.trailingAnchor.constraint(equalTo: vc.view.safeAreaLayoutGuide.trailingAnchor, constant: -24)
        ])
        cover.rootViewController = vc
        shield = cover
        hideContent()
        let nc = NotificationCenter.default
        nc.addObserver(self, selector: #selector(captureChanged), name: UIScreen.capturedDidChangeNotification, object: nil)
        nc.addObserver(self, selector: #selector(seal), name: UIApplication.protectedDataWillBecomeUnavailableNotification, object: nil)
        nc.addObserver(self, selector: #selector(activate), name: UIApplication.protectedDataDidBecomeAvailableNotification, object: nil)
    }

    func sceneDidBecomeActive(_ scene: UIScene) { active = true; activate() }
    func sceneWillResignActive(_ scene: UIScene) {
        active = false
        hideContent()
        timer?.invalidate(); timer = nil
    }
    func sceneDidEnterBackground(_ scene: UIScene) { active = false; seal() }
    func sceneDidDisconnect(_ scene: UIScene) {
        active = false; seal()
        NotificationCenter.default.removeObserver(self)
    }

    private func hideContent(_ message: String = "OpenChat", canRetry: Bool = false) {
        status.text = message
        retry.isHidden = !canRetry
        shield?.isHidden = false
        window?.accessibilityElementsHidden = true
    }
    @objc private func captureChanged() {
        if capturing { seal() } else { activate() }
    }
    @objc private func seal() {
        hideContent(capturing ? "屏幕共享或录制期间，聊天内容已隐藏。" : "OpenChat")
        timer?.invalidate(); timer = nil
        let displayedRoute = lastPage?["route"] as? String ?? ""
        let displayedID = lastPage?["id"] as? String ?? ""
        generation += 1
        lastPage = nil
        challenge?.invalidate(); challenge = nil; authResult = nil; needsChallenge = false; failedMessage = nil
        ready = false; busy = false; refreshing = false
        guard started else { return }
        started = false
        let fields = chat.values()
        chat.presentedViewController?.dismiss(animated: false)
        chat.display(["route": "background", "title": "OpenChat", "items": []])
        let app = UIApplication.shared
        var ticket = UIBackgroundTaskIdentifier.invalid
        let finish = {
            if ticket != .invalid { app.endBackgroundTask(ticket); ticket = .invalid }
        }
        ticket = app.beginBackgroundTask(withName: "Close encrypted store", expirationHandler: finish)
        core.suspend(fields, displayedRoute: displayedRoute, displayedID: displayedID,
                     displayedRevision: displayedRevision, completion: finish)
    }

    @objc private func retryOpen() { seal(); activate() }
    @objc private func activate() {
        guard visible else {
            if capturing { hideContent("屏幕共享或录制期间，聊天内容已隐藏。") }
            return
        }
        if !started { started = true; send("start", [:]); return }
        if let authResult {
            self.authResult = nil
            send(authResult ? "auth_ok" : "auth_cancel", [:]); return
        }
        if let failedMessage { hideContent(failedMessage, canRetry: true); return }
        if needsChallenge { authenticate(generation); return }
        if challenge == nil, ready { reveal() }
    }
    private func reveal() {
        guard visible else { return }
        shield?.isHidden = true
        window?.accessibilityElementsHidden = false
        if timer == nil {
            timer = Timer.scheduledTimer(withTimeInterval: 4, repeats: true) { [weak self] _ in
                guard let self, self.visible, !self.busy, !self.refreshing, self.challenge == nil else { return }
                self.send("refresh", [:])
            }
        }
    }

    private func send(_ action: String, _ fields: [String: Any]) {
        let stamp = generation
        requestRevision += 1
        let revision = requestRevision
        if action == "refresh" { refreshing = true } else { busy = true }
        core.event(action, fields, revision: revision) { [weak self] result in
            guard let self, self.generation == stamp else { return }
            if action == "refresh" { self.refreshing = false } else { self.busy = false }
            switch result {
            case .failure(let error):
                self.ready = false
                let message = (error as? VaultError ?? .storage).message
                self.failedMessage = message
                self.hideContent(message, canRetry: true)
            case .success(var page):
                let notify = page.removeValue(forKey: "notify") as? Bool == true
                if page["auth"] as? Bool == true {
                    self.ready = false
                    self.lastPage = nil
                    self.needsChallenge = true
                    self.hideContent()
                    guard self.visible else { return }
                    self.authenticate(stamp)
                    return
                }
                if page["clear_inputs"] as? Bool == true {
                    if let submitted = fields["draft"] as? String, self.chat.values()["draft"] as? String != submitted {
                        page.removeValue(forKey: "clear_inputs")
                    }
                    self.core.didDisplaySend(revision)
                }
                // An unchanged foreground poll must not touch the composing range or VoiceOver focus.
                if action != "refresh" || self.lastPage?.isEqual(to: page) != true {
                    self.chat.display(page)
                    self.lastPage = page as NSDictionary
                }
                self.displayedRevision = revision
                self.ready = true
                self.reveal()
                if self.visible, notify { self.notify() }
            }
        }
    }
    private func authenticate(_ stamp: Int) {
        guard challenge == nil else { return }
        needsChallenge = false
        let context = LAContext()
        challenge = context
        context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "验证身份以查看 OpenChat 敏感信息。") { [weak self] ok, _ in
            DispatchQueue.main.async {
                guard let self, self.generation == stamp, self.challenge === context else { return }
                self.challenge = nil
                self.authResult = ok
                self.activate()
            }
        }
    }
    private func notificationAccess() {
        let center = UNUserNotificationCenter.current()
        center.getNotificationSettings { settings in
            if settings.authorizationStatus == .notDetermined {
                center.requestAuthorization(options: [.alert]) { _, _ in }
            } else {
                DispatchQueue.main.async {
                    guard let url = URL(string: UIApplication.openNotificationSettingsURLString) else { return }
                    UIApplication.shared.open(url)
                }
            }
        }
    }
    private func notify() {
        let content = UNMutableNotificationContent()
        content.title = "OpenChat"
        content.body = "收到新消息"
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "openchat.new", content: content, trigger: nil))
    }
}
