import UIKit
import WebKit

/// Zerux as the computer serves it. Links to other sites open in the browser.
final class PageController: UIViewController, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate {
    private let start: URL
    private let leave: () -> Void
    private var page: WKWebView!
    private var files: [ObjectIdentifier: URL] = [:]
    private var address: NSKeyValueObservation?
    private var color: NSKeyValueObservation?
    private lazy var problem = makeProblem()
    private let reason = UILabel()
    private var retry: Task<Void, Never>?

    init(url: URL, leave: @escaping () -> Void) {
        start = url
        self.leave = leave
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let options = WKWebViewConfiguration()
        options.applicationNameForUserAgent = "Mobile/15E148 ZeruxMobile"
        options.allowsInlineMediaPlayback = true
        // Settings > Environments of the page has a button for it.
        options.userContentController.add(Listener { [weak self] in self?.leave() }, name: "zerux")
        page = WKWebView(frame: view.bounds, configuration: options)
        page.translatesAutoresizingMaskIntoConstraints = false
        page.navigationDelegate = self
        page.uiDelegate = self
        page.isOpaque = false
        page.backgroundColor = .systemBackground
        // The page keeps clear of the home bar itself; at the top its buttons would lie under the clock.
        page.scrollView.contentInsetAdjustmentBehavior = .never
        page.scrollView.bounces = false
        #if DEBUG
        page.isInspectable = true
        #endif
        view.addSubview(page)
        NSLayoutConstraint.activate([
            page.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            page.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            page.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            page.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
        color = page.observe(\.themeColor) { [weak self] page, _ in
            Task { @MainActor in self?.view.backgroundColor = page.themeColor ?? .systemBackground }
        }
        // Signed out, Zerux asks for a code to type; the app has better ways in. While pairing, the same
        // page is on its way in.
        if start.path() != "/pair" {
            address = page.observe(\.url) { [weak self] page, _ in
                Task { @MainActor in
                    guard let self, let url = page.url, self.isOurs(url), url.path() == "/pair" else { return }
                    self.address = nil
                    self.leave()
                }
            }
        }
        page.load(URLRequest(url: start))
    }

    private func isOurs(_ url: URL) -> Bool {
        url.scheme == start.scheme && url.host() == start.host() && url.port == start.port
    }

    // MARK: Where links go

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url else { return decisionHandler(.cancel) }
        if action.shouldPerformDownload { return decisionHandler(.download) }
        // Frames hold previews of files and apps, which the page itself confines.
        if action.targetFrame?.isMainFrame == false || isOurs(url) || ["about", "blob"].contains(url.scheme) { return decisionHandler(.allow) }
        decisionHandler(.cancel)
        openOutside(url)
    }

    func webView(_ webView: WKWebView, createWebViewWith options: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if let url = action.request.url { openOutside(url) }
        return nil
    }

    private func openOutside(_ url: URL) {
        guard ["http", "https", "mailto"].contains(url.scheme) else { return }
        UIApplication.shared.open(url)
    }

    // MARK: Files saved from the page

    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) { download.delegate = self }
    func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) { download.delegate = self }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse, decisionHandler: @escaping @MainActor (WKNavigationResponsePolicy) -> Void) {
        // Away, or no longer open to others: then the server in between answers for the computer.
        if response.isForMainFrame, let answer = response.response as? HTTPURLResponse, let url = answer.url, !url.path().hasPrefix("/api/"),
           [404, 502, 503, 504].contains(answer.statusCode) {
            decisionHandler(.cancel)
            return showProblem(nil)
        }
        decisionHandler(response.canShowMIMEType ? .allow : .download)
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename name: String, completionHandler: @escaping @MainActor (URL?) -> Void) {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let file = folder.appending(path: name)
        files[ObjectIdentifier(download)] = file
        completionHandler(file)
    }

    func downloadDidFinish(_ download: WKDownload) {
        guard let file = files.removeValue(forKey: ObjectIdentifier(download)) else { return }
        present(UIActivityViewController(activityItems: [file], applicationActivities: nil), animated: true)
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        files[ObjectIdentifier(download)] = nil
        let alert = UIAlertController(title: "Could not save the file", message: error.localizedDescription, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }

    // MARK: When the computer does not answer

    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        retry?.cancel()
        problem.isHidden = true
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        let error = error as NSError
        // Cancelled, or handed over to a download.
        if error.code == NSURLErrorCancelled || (error.domain == "WebKitErrorDomain" && error.code == 102) { return }
        showProblem(error.localizedDescription)
    }

    private func showProblem(_ detail: String?) {
        let advice = "Check that the computer is awake and online and that Zerux is open there. If you connect through Tailscale, it has to be on here and on the computer."
        reason.text = [advice, detail].compactMap { $0 }.joined(separator: "\n\n")
        problem.isHidden = false
        retry?.cancel()
        retry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(3))
            if !Task.isCancelled { self?.reload() }
        }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { reload() }

    private func reload() {
        retry?.cancel()
        // A pairing code works once, so only the first load may carry it.
        let current = page.url.flatMap { isOurs($0) && $0.path() != "/pair" ? $0 : nil }
        page.load(URLRequest(url: current ?? (page.url == nil ? start : Computer.home(of: start) ?? start)))
    }

    private func makeProblem() -> UIView {
        let title = UILabel()
        title.text = "Cannot reach your computer"
        title.font = .preferredFont(forTextStyle: .title2)
        reason.textColor = .secondaryLabel
        reason.font = .preferredFont(forTextStyle: .body)
        for label in [title, reason] {
            label.numberOfLines = 0
            label.textAlignment = .center
            label.adjustsFontForContentSizeCategory = true
        }
        var filled = UIButton.Configuration.filled()
        filled.title = "Try again"
        var plain = UIButton.Configuration.plain()
        plain.title = "Choose another computer"
        let stack = UIStackView(arrangedSubviews: [
            title, reason,
            UIButton(configuration: filled, primaryAction: UIAction { [weak self] _ in self?.reload() }),
            UIButton(configuration: plain, primaryAction: UIAction { [weak self] _ in self?.leave() }),
        ])
        stack.axis = .vertical
        stack.spacing = 16
        stack.translatesAutoresizingMaskIntoConstraints = false
        let cover = UIView(frame: view.bounds)
        cover.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        cover.backgroundColor = .systemBackground
        cover.addSubview(stack)
        view.addSubview(cover)
        NSLayoutConstraint.activate([
            stack.centerYAnchor.constraint(equalTo: cover.centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: cover.safeAreaLayoutGuide.leadingAnchor, constant: 24),
            stack.trailingAnchor.constraint(equalTo: cover.safeAreaLayoutGuide.trailingAnchor, constant: -24),
        ])
        return cover
    }
}

/// Hears what the page says to the app, without keeping the page alive.
private final class Listener: NSObject, WKScriptMessageHandler {
    private let heard: () -> Void

    init(heard: @escaping () -> Void) { self.heard = heard }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        // Frames hold previews of files and apps.
        if message.frameInfo.isMainFrame { heard() }
    }
}
