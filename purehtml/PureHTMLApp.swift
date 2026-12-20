import SwiftUI
import UIKit
import UniformTypeIdentifiers

@main
struct PureHTMLApp: App {
    @State private var htmlContent: String?
    @State private var baseURL: URL?
    @State private var isImporting = false
    @AppStorage("savedPageZoom") private var pageZoom: Double = 0.75
    @State private var showControls = false
    @StateObject private var recentsStore = RecentFilesStore()
    @Environment(\.scenePhase) private var scenePhase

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
                    WelcomeView(
                        isImporting: $isImporting,
                        recents: recentsStore,
                        openRecent: openRecent
                    )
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
            .onChange(of: scenePhase) { phase in
                if phase == .active {
                    recentsStore.pruneInvalid()
                }
            }
        }
    }

    private func openRecent(_ item: RecentFile) {
        guard let url = recentsStore.resolve(item) else {
            recentsStore.remove(item)
            return
        }
        if !loadHTML(from: url) {
            recentsStore.remove(item)
        }
    }

    @discardableResult
    private func loadHTML(from url: URL) -> Bool {
        let accessed = url.startAccessingSecurityScopedResource()
        defer {
            if accessed { url.stopAccessingSecurityScopedResource() }
        }

        guard let content = try? String(contentsOf: url, encoding: .utf8) else { return false }

        recentsStore.add(url: url)
        baseURL = url.deletingLastPathComponent()
        showControls = false
        htmlContent = content
        return true
    }
}

struct WelcomeView: View {
    @Binding var isImporting: Bool
    @ObservedObject var recents: RecentFilesStore
    let openRecent: (RecentFile) -> Void
    @State private var appeared = false
    @State private var glow = false

    private var appIcon: UIImage? {
        if let icon = UIImage(named: "AppIcon") {
            return icon
        }
        if let icons = Bundle.main.infoDictionary?["CFBundleIcons"] as? [String: Any],
           let primary = icons["CFBundlePrimaryIcon"] as? [String: Any],
           let files = primary["CFBundleIconFiles"] as? [String],
           let name = files.last {
            return UIImage(named: name)
        }
        return nil
    }

    private var versionText: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "1.0"
        let build = info?["CFBundleVersion"] as? String ?? "1"
        return "Version \(short) (\(build))"
    }

    var body: some View {
        ZStack {
            LinearGradient(
                colors: [
                    Color(red: 0.05, green: 0.08, blue: 0.15),
                    Color(red: 0.08, green: 0.12, blue: 0.24)
                ],
                startPoint: .top,
                endPoint: .bottom
            )
            .ignoresSafeArea()

            VStack(spacing: 0) {
                Spacer()

                ZStack {
                    Circle()
                        .fill(Color(red: 0.98, green: 0.45, blue: 0.09).opacity(0.30))
                        .frame(width: 190, height: 190)
                        .blur(radius: 46)
                        .scaleEffect(glow ? 1.12 : 0.88)
                        .animation(
                            .easeInOut(duration: 2.4).repeatForever(autoreverses: true),
                            value: glow
                        )

                    iconView
                        .frame(width: 104, height: 104)
                        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 24, style: .continuous)
                                .strokeBorder(.white.opacity(0.18), lineWidth: 1)
                        )
                        .shadow(color: .black.opacity(0.45), radius: 24, x: 0, y: 12)
                }
                .padding(.bottom, 26)

                Text("PureHTML")
                    .font(.system(size: 34, weight: .bold, design: .rounded))
                    .foregroundStyle(.white)

                Text("Open single-file HTML artifacts full screen,\nwith everything interactive.")
                    .font(.subheadline)
                    .foregroundStyle(.white.opacity(0.65))
                    .multilineTextAlignment(.center)
                    .padding(.top, 8)
                    .padding(.horizontal, 32)

                Text(versionText)
                    .font(.system(size: 11, weight: .medium, design: .monospaced))
                    .foregroundStyle(.white.opacity(0.55))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(.white.opacity(0.08), in: Capsule())
                    .overlay(Capsule().strokeBorder(.white.opacity(0.12), lineWidth: 0.6))
                    .padding(.top, 16)

                Spacer()

                VStack(spacing: 14) {
                    if !recents.items.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("RECENT")
                                .font(.system(size: 11, weight: .semibold, design: .rounded))
                                .foregroundStyle(.white.opacity(0.45))
                                .padding(.horizontal, 4)

                            ForEach(Array(recents.items.prefix(4))) { item in
                                Button {
                                    openRecent(item)
                                } label: {
                                    HStack(spacing: 12) {
                                        Image(systemName: "doc.richtext")
                                            .font(.system(size: 15, weight: .semibold))
                                            .foregroundStyle(Color(red: 0.98, green: 0.45, blue: 0.09))
                                            .frame(width: 32, height: 32)
                                            .background(
                                                Color(red: 0.98, green: 0.45, blue: 0.09).opacity(0.14),
                                                in: RoundedRectangle(cornerRadius: 9, style: .continuous)
                                            )

                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(item.name)
                                                .font(.system(size: 14, weight: .medium))
                                                .foregroundStyle(.white)
                                                .lineLimit(1)
                                            Text(item.lastOpened, style: .relative)
                                                .font(.system(size: 11))
                                                .foregroundStyle(.white.opacity(0.45))
                                        }

                                        Spacer(minLength: 0)

                                        Image(systemName: "chevron.right")
                                            .font(.system(size: 11, weight: .semibold))
                                            .foregroundStyle(.white.opacity(0.3))
                                    }
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 8)
                                    .background(.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .strokeBorder(.white.opacity(0.08), lineWidth: 0.6)
                                    )
                                }
                                .buttonStyle(.plain)
                            }
                        }
                        .padding(.horizontal, 28)
                        .padding(.bottom, 4)
                    }

                    Button {
                        isImporting = true
                    } label: {
                        Label("Open HTML File", systemImage: "folder")
                            .font(.system(size: 16, weight: .semibold))
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 15)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.white)
                    .background(
                        LinearGradient(
                            colors: [
                                Color(red: 0.98, green: 0.45, blue: 0.09),
                                Color(red: 0.90, green: 0.31, blue: 0.04)
                            ],
                            startPoint: .top,
                            endPoint: .bottom
                        ),
                        in: RoundedRectangle(cornerRadius: 16, style: .continuous)
                    )
                    .shadow(color: Color.orange.opacity(0.35), radius: 16, y: 8)
                    .padding(.horizontal, 28)

                    HStack(spacing: 6) {
                        Image(systemName: "square.and.arrow.up")
                        Text("Or share any .html file to PureHTML from the Files app.")
                    }
                    .font(.footnote)
                    .foregroundStyle(.white.opacity(0.55))
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 28)
                }
                .padding(.bottom, 28)
            }
            .opacity(appeared ? 1 : 0)
            .offset(y: appeared ? 0 : 16)
        }
        .onAppear {
            withAnimation(.spring(duration: 0.55)) {
                appeared = true
            }
            glow = true
        }
    }

    @ViewBuilder
    private var iconView: some View {
        if let icon = appIcon {
            Image(uiImage: icon)
                .resizable()
                .scaledToFit()
        } else {
            Image(systemName: "book.closed.fill")
                .font(.system(size: 44, weight: .semibold))
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(
                    LinearGradient(
                        colors: [
                            Color(red: 0.98, green: 0.45, blue: 0.09),
                            Color(red: 0.90, green: 0.31, blue: 0.04)
                        ],
                        startPoint: .topLeading,
                        endPoint: .bottomTrailing
                    )
                )
        }
    }
}
