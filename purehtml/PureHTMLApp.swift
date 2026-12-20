import SwiftUI
import UniformTypeIdentifiers

@main
struct PureHTMLApp: App {
    @State private var htmlContent: String?
    @State private var baseURL: URL?
    @State private var isImporting = false
    @AppStorage("savedPageZoom") private var pageZoom: Double = 0.75
    @State private var showControls = false

    var body: some Scene {
        WindowGroup {
            ZStack(alignment: .bottom) {
                if let html = htmlContent {
                    WebView(
                        html: html,
                        baseURL: baseURL,
                        pageZoom: CGFloat(pageZoom),
                        showControls: $showControls
                    )
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .ignoresSafeArea()

                    VStack {
                        LinearGradient(
                            colors: [
                                Color.black.opacity(0.45),
                                Color.black.opacity(0.15),
                                Color.clear
                            ],
                            startPoint: .top,
                            endPoint: .bottom
                        )
                        .frame(height: 64)
                        .ignoresSafeArea(edges: .top)
                        .allowsHitTesting(false)

                        Spacer()
                    }

                    if showControls {
                        HStack(spacing: 12) {
                            Button {
                                htmlContent = nil
                                baseURL = nil
                                showControls = false
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.system(size: 13, weight: .semibold))
                                    .frame(width: 28, height: 36)
                            }

                            Button {
                                isImporting = true
                            } label: {
                                Image(systemName: "folder")
                                    .font(.system(size: 13, weight: .semibold))
                                    .frame(width: 28, height: 36)
                            }

                            Divider()
                                .frame(height: 14)

                            Button {
                                pageZoom = max(0.25, (pageZoom * 100 - 5).rounded() / 100)
                            } label: {
                                Image(systemName: "minus.magnifyingglass")
                                    .font(.system(size: 13, weight: .semibold))
                                    .frame(width: 28, height: 36)
                            }

                            Text("\(Int(round(pageZoom * 100)))%")
                                .font(.system(size: 11, weight: .medium, design: .monospaced))
                                .frame(minWidth: 36)

                            Button {
                                pageZoom = min(3.0, (pageZoom * 100 + 5).rounded() / 100)
                            } label: {
                                Image(systemName: "plus.magnifyingglass")
                                    .font(.system(size: 13, weight: .semibold))
                                    .frame(width: 28, height: 36)
                            }

                            Divider()
                                .frame(height: 14)

                            Button {
                                withAnimation(.spring(duration: 0.25)) {
                                    showControls = false
                                }
                            } label: {
                                Image(systemName: "eye.slash")
                                    .font(.system(size: 13, weight: .semibold))
                                    .frame(width: 28, height: 36)
                            }
                        }
                        .foregroundStyle(.primary)
                        .padding(.horizontal, 12)
                        .frame(height: 36)
                        .modifier(LiquidGlassPillModifier())
                        .padding(.bottom, 12)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                    } else {
                        HStack {
                            Spacer()
                            Button {
                                withAnimation(.spring(duration: 0.25)) {
                                    showControls = true
                                }
                            } label: {
                                Image(systemName: "line.3.horizontal")
                                    .font(.system(size: 13, weight: .semibold))
                                    .frame(width: 36, height: 36)
                            }
                            .foregroundStyle(.primary)
                            .modifier(LiquidGlassCircleModifier())
                            .padding(.trailing, 16)
                            .padding(.bottom, 12)
                        }
                        .transition(.opacity)
                    }
                } else {
                    VStack(spacing: 16) {
                        Button("Open HTML File") {
                            isImporting = true
                        }
                        .buttonStyle(.borderedProminent)

                        Text("Or share any .html file to PureHTML from the Files app.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                    }
                    .padding()
                }
            }
            .fileImporter(
                isPresented: $isImporting,
                allowedContentTypes: [.html, .plainText],
                allowsMultipleSelection: false
            ) { result in
                if case .success(let urls) = result, let url = urls.first {
                    loadHTML(from: url)
                }
            }
            .onOpenURL { incomingURL in
                loadHTML(from: incomingURL)
            }
        }
    }

    private func loadHTML(from url: URL) {
        let accessed = url.startAccessingSecurityScopedResource()
        defer {
            if accessed { url.stopAccessingSecurityScopedResource() }
        }

        if let content = try? String(contentsOf: url, encoding: .utf8) {
            baseURL = url.deletingLastPathComponent()
            showControls = false
            htmlContent = content
        }
    }
}
