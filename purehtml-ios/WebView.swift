import SwiftUI
import WebKit

struct LiquidGlassPillModifier: ViewModifier {
    func body(content: Content) -> some View {
        #if compiler(>=6.2)
        if #available(iOS 26.0, *) {
            content.glassEffect(.regular.interactive(), in: .capsule)
        } else {
            content
                .background(.ultraThinMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(.white.opacity(0.25), lineWidth: 0.8))
                .shadow(color: .black.opacity(0.18), radius: 12, y: 4)
        }
        #else
        content
            .background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().strokeBorder(.white.opacity(0.25), lineWidth: 0.8))
            .shadow(color: .black.opacity(0.18), radius: 12, y: 4)
        #endif
    }
}

struct LiquidGlassCircleModifier: ViewModifier {
    func body(content: Content) -> some View {
        #if compiler(>=6.2)
        if #available(iOS 26.0, *) {
            content.glassEffect(.regular.interactive(), in: .circle)
        } else {
            content
                .background(.ultraThinMaterial, in: Circle())
                .overlay(Circle().strokeBorder(.white.opacity(0.25), lineWidth: 0.8))
                .shadow(color: .black.opacity(0.18), radius: 10, y: 4)
        }
        #else
        content
            .background(.ultraThinMaterial, in: Circle())
            .overlay(Circle().strokeBorder(.white.opacity(0.25), lineWidth: 0.8))
            .shadow(color: .black.opacity(0.18), radius: 10, y: 4)
        #endif
    }
}

struct WebView: UIViewControllerRepresentable {
    let html: String
    let baseURL: URL?
    let pageZoom: CGFloat
    @Binding var showControls: Bool
    @Binding var isLoading: Bool

    class Coordinator: NSObject, UIScrollViewDelegate, WKNavigationDelegate {
        var lastLoadedHTML: String?
        var webView: WKWebView?
        var safeAreaInsets: UIEdgeInsets = .zero
        @Binding var showControls: Bool
        @Binding var isLoading: Bool

        init(showControls: Binding<Bool>, isLoading: Binding<Bool>) {
            _showControls = showControls
            _isLoading = isLoading
        }

        var savedZoom: Double {
            let val = UserDefaults.standard.double(forKey: "savedPageZoom")
            return val > 0 ? val : 0.75
        }

        func applyZoom(_ zoom: Double? = nil) {
            let targetZoom = zoom ?? savedZoom
            let jsLines = [
                "var st = document.getElementById('purehtml-zoom-style');",
                "if (!st) {",
                "  st = document.createElement('style');",
                "  st.id = 'purehtml-zoom-style';",
                "  (document.head || document.documentElement).appendChild(st);",
                "}",
                "st.textContent = 'html { zoom: \(targetZoom) !important; }';"
            ]
            webView?.evaluateJavaScript(jsLines.joined(separator: "\n"), completionHandler: nil)
        }

        func applySafeAreaInsets(_ insets: UIEdgeInsets) {
            safeAreaInsets = insets
            guard let scrollView = webView?.scrollView else { return }
            let top = insets.top
            let wasAtTop = scrollView.contentOffset.y <= -scrollView.contentInset.top + 1
            scrollView.contentInset = UIEdgeInsets(top: top, left: 0, bottom: insets.bottom, right: 0)
            scrollView.verticalScrollIndicatorInsets = UIEdgeInsets(top: top, left: 0, bottom: insets.bottom, right: 0)
            if wasAtTop && scrollView.contentOffset.y > -top {
                scrollView.setContentOffset(CGPoint(x: 0, y: -top), animated: false)
            }
        }

        func resetTopInset() {
            guard let scrollView = webView?.scrollView else { return }
            let top = safeAreaInsets.top
            if scrollView.contentOffset.y > -top {
                scrollView.setContentOffset(CGPoint(x: 0, y: -top), animated: false)
            }
        }

        func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
            isLoading = true
        }

        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
            isLoading = true
            resetTopInset()
            applyZoom()
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            isLoading = false
            resetTopInset()
            applyZoom()
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                self.applyZoom()
            }
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            isLoading = false
        }

        func webView(
            _ webView: WKWebView,
            didFailProvisionalNavigation navigation: WKNavigation!,
            withError error: Error
        ) {
            isLoading = false
        }

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            isLoading = false
        }

        func scrollViewDidScroll(_ scrollView: UIScrollView) {
            guard showControls, scrollView.isDragging else { return }
            let velocityY = scrollView.panGestureRecognizer.velocity(in: scrollView).y
            if velocityY < -120 {
                DispatchQueue.main.async {
                    withAnimation(.spring(duration: 0.25)) {
                        self.showControls = false
                    }
                }
            }
        }
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(showControls: $showControls, isLoading: $isLoading)
    }

    func makeUIViewController(context: Context) -> UIViewController {
        let vc = SafeAreaHostingController()
        vc.view.backgroundColor = .black
        vc.onSafeAreaChange = { [weak coordinator = context.coordinator] insets in
            coordinator?.applySafeAreaInsets(insets)
        }

        let config = WKWebViewConfiguration()
        config.allowsInlineMediaPlayback = true
        // Keep cookies, HTTP cache and web storage in the system WKWebView
        // default (on-disk) data store so they survive app restarts.
        config.websiteDataStore = .default()
        config.preferences.setValue(true, forKey: "allowFileAccessFromFileURLs")
        config.setValue(true, forKey: "allowUniversalAccessFromFileURLs")

        let jsLines = [
            "if (!document.querySelector('meta[name=\"viewport\"]')) {",
            "  var m = document.createElement('meta');",
            "  m.setAttribute('name', 'viewport');",
            "  m.setAttribute('content', 'width=device-width, initial-scale=1.0, viewport-fit=cover');",
            "  (document.head || document.documentElement).appendChild(m);",
            "}"
        ]
        let userScript = WKUserScript(
            source: jsLines.joined(separator: "\n"),
            injectionTime: .atDocumentEnd,
            forMainFrameOnly: true
        )
        config.userContentController.addUserScript(userScript)

        let webView = WKWebView(frame: vc.view.bounds, configuration: config)
        webView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        webView.isOpaque = false
        webView.backgroundColor = .black
        webView.scrollView.backgroundColor = .black
        webView.underPageBackgroundColor = .black
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        webView.scrollView.delegate = context.coordinator
        webView.navigationDelegate = context.coordinator
        vc.view.addSubview(webView)
        context.coordinator.webView = webView
        context.coordinator.applySafeAreaInsets(vc.view.safeAreaInsets)
        return vc
    }

    func updateUIViewController(_ uiViewController: UIViewController, context: Context) {
        guard let webView = context.coordinator.webView else { return }
        let zoomVal = Double(pageZoom)
        UserDefaults.standard.set(zoomVal, forKey: "savedPageZoom")
        context.coordinator.applyZoom(zoomVal)

        if context.coordinator.lastLoadedHTML != html {
            context.coordinator.lastLoadedHTML = html
            webView.loadHTMLString(html, baseURL: baseURL)
        }
    }
}

final class SafeAreaHostingController: UIViewController {
    var onSafeAreaChange: ((UIEdgeInsets) -> Void)?

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        onSafeAreaChange?(view.safeAreaInsets)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        onSafeAreaChange?(view.safeAreaInsets)
    }
}
