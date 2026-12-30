import SwiftUI
import UIKit
import WebKit

struct DeckWebView: UIViewControllerRepresentable {
    let urlString: String
    let hideBars: Bool
    let reloadToken: UUID
    let onFail: (String) -> Void

    func makeUIViewController(context: Context) -> DeckWebController {
        let vc = DeckWebController()
        vc.onFail = onFail
        return vc
    }

    func updateUIViewController(_ vc: DeckWebController, context: Context) {
        vc.onFail = onFail
        vc.update(urlString: urlString, hideBars: hideBars, reloadToken: reloadToken)
    }
}

final class DeckWebController: UIViewController, WKNavigationDelegate {
    var onFail: ((String) -> Void)?

    private var webView: WKWebView!
    private var lastURL: String = ""
    private var lastReloadToken: UUID?
    private var barsHidden = true

    override var prefersStatusBarHidden: Bool { barsHidden }
    override var prefersHomeIndicatorAutoHidden: Bool { barsHidden }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(red: 10/255, green: 6/255, blue: 7/255, alpha: 1)

        let cfg = WKWebViewConfiguration()
        cfg.allowsInlineMediaPlayback = true
        cfg.mediaTypesRequiringUserActionForPlayback = []

        webView = WKWebView(frame: .zero, configuration: cfg)
        webView.navigationDelegate = self
        webView.isOpaque = false
        webView.backgroundColor = view.backgroundColor
        webView.scrollView.backgroundColor = view.backgroundColor
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        webView.scrollView.bounces = false
        webView.allowsBackForwardNavigationGestures = false
        webView.translatesAutoresizingMaskIntoConstraints = false

        view.addSubview(webView)
        NSLayoutConstraint.activate([
            webView.topAnchor.constraint(equalTo: view.topAnchor),
            webView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            webView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
    }

    func update(urlString: String, hideBars: Bool, reloadToken: UUID) {
        if barsHidden != hideBars {
            barsHidden = hideBars
            setNeedsStatusBarAppearanceUpdate()
            setNeedsUpdateOfHomeIndicatorAutoHidden()
        }
        if urlString != lastURL || reloadToken != lastReloadToken {
            lastURL = urlString
            lastReloadToken = reloadToken
            if let url = URL(string: urlString) {
                var req = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 8)
                req.timeoutInterval = 8
                webView.load(req)
            }
        }
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        let nsErr = error as NSError
        if nsErr.code == NSURLErrorCancelled { return }
        onFail?(error.localizedDescription)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        let nsErr = error as NSError
        if nsErr.code == NSURLErrorCancelled { return }
        onFail?(error.localizedDescription)
    }
}
