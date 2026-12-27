import SwiftUI
import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {}

/// Shows the computer last used, or the way to one.
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private let account = Account()

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        self.window = window
        if let home = Computer.saved, options.shortcutItem == nil {
            open(home)
            // The account forgets a phone it does not hear from for months.
            Task { await account.refresh() }
        } else {
            choose()
        }
        window.makeKeyAndVisible()
    }

    func windowScene(_ scene: UIWindowScene, performActionFor item: UIApplicationShortcutItem, completionHandler: @escaping (Bool) -> Void) {
        choose()
        completionHandler(true)
    }

    private func choose() {
        window?.rootViewController = UIHostingController(rootView: ComputersView(
            account: account,
            open: { [weak self] link in self?.enter(link) },
            pair: { [weak self] in self?.pair() }
        ))
    }

    private func pair() {
        let controller = PairController { [weak self] link in self?.enter(link) }
        window?.rootViewController?.present(controller, animated: true)
    }

    private func enter(_ link: URL) {
        Computer.saved = Computer.home(of: link)
        open(link)
    }

    private func open(_ url: URL) {
        window?.rootViewController = PageController(url: url) { [weak self] in self?.choose() }
    }
}

/// The address of the computer last used. The sign-in itself is a cookie WebKit keeps.
enum Computer {
    private static let key = "computer"

    static var saved: URL? {
        get { UserDefaults.standard.url(forKey: key) }
        set { UserDefaults.standard.set(newValue, forKey: key) }
    }

    /// The pairing link in a scanned or pasted text: `https://<computer>/pair#token=<code>`.
    static func link(in text: String) -> URL? {
        guard let url = URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines)), url.host() != nil,
              url.path() == "/pair", url.fragment()?.hasPrefix("token=") == true, isSafe(url) else { return nil }
        return url
    }

    static func home(of url: URL) -> URL? {
        var parts = URLComponents()
        (parts.scheme, parts.host, parts.port, parts.path) = (url.scheme, url.host(), url.port, "/")
        return parts.url
    }

    /// Without HTTPS the sign-in could be read on the way. A simulator is on the computer itself.
    static func isSafe(_ url: URL) -> Bool {
        #if targetEnvironment(simulator)
        if url.host() == "127.0.0.1" { return true }
        #endif
        return url.scheme == "https"
    }
}
