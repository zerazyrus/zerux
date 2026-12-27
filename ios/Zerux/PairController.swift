import UIKit
import VisionKit

/// Asks for the pairing code shown in Zerux on the computer.
final class PairController: UIViewController, DataScannerViewControllerDelegate {
    private let paired: (URL) -> Void
    private let message = UILabel()

    init(paired: @escaping (URL) -> Void) {
        self.paired = paired
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground

        let title = UILabel()
        title.text = "Pair with your computer"
        title.font = .preferredFont(forTextStyle: .title1)
        let steps = UILabel()
        steps.text = "1. On the computer, open Zerux > Settings > Devices and turn on access, through your own server or through Tailscale. Tailscale also has to be on here, signed in to the same account.\n\n2. Choose Pair a device there and scan the code."
        steps.textColor = .secondaryLabel
        steps.font = .preferredFont(forTextStyle: .body)
        message.textColor = .systemRed
        message.font = .preferredFont(forTextStyle: .footnote)

        var filled = UIButton.Configuration.filled()
        filled.title = "Scan code"
        filled.image = UIImage(systemName: "qrcode.viewfinder")
        filled.imagePadding = 8
        filled.buttonSize = .large
        let scan = UIButton(configuration: filled, primaryAction: UIAction { [weak self] _ in self?.scan() })
        var plain = UIButton.Configuration.plain()
        plain.title = "Paste link"
        let paste = UIButton(configuration: plain, primaryAction: UIAction { [weak self] _ in self?.use(UIPasteboard.general.string ?? "") })

        for label in [title, steps, message] {
            label.numberOfLines = 0
            label.adjustsFontForContentSizeCategory = true
        }
        let stack = UIStackView(arrangedSubviews: [title, steps, message, scan, paste])
        stack.axis = .vertical
        stack.spacing = 20
        stack.translatesAutoresizingMaskIntoConstraints = false
        let scroll = UIScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scroll)
        scroll.addSubview(stack)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 48),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -24),
            stack.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor, constant: 24),
            stack.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -24),
        ])
    }

    private func use(_ text: String) {
        guard let link = Computer.link(in: text) else {
            message.text = "That is not a pairing link from Zerux. Make a new one in Settings > Devices on the computer."
            return
        }
        paired(link)
    }

    private func scan() {
        guard DataScannerViewController.isSupported, DataScannerViewController.isAvailable else {
            // Asked for when the scanner first opens; refused, it is changed in Settings.
            AVCapturePermission.ask { [weak self] allowed in
                if allowed, DataScannerViewController.isSupported { self?.showScanner() } else {
                    self?.message.text = "Zerux cannot use the camera. Allow it in Settings > Apps > Zerux, or paste the link instead."
                }
            }
            return
        }
        showScanner()
    }

    private func showScanner() {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])], isHighlightingEnabled: true)
        scanner.delegate = self
        present(scanner, animated: true) { try? scanner.startScanning() }
    }

    func dataScanner(_ scanner: DataScannerViewController, didAdd added: [RecognizedItem], allItems: [RecognizedItem]) {
        for case let .barcode(code) in added {
            guard let text = code.payloadStringValue else { continue }
            scanner.stopScanning()
            scanner.dismiss(animated: true) { [weak self] in self?.use(text) }
            return
        }
    }
}
