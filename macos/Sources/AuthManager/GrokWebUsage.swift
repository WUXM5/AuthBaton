import Foundation
import SwiftUI
import WebKit

// Use only the dedicated profile created when the user chooses to connect.
// Browser data stays on this Mac. No web login enters the service, cloud or CLI.
@MainActor
enum GrokWebUsage {
    struct Connection: Codable, Equatable {
        let profile: UUID
        let team: String
    }
    private static func key(_ owner: String) -> String { "grokbuild.dashboard." + owner }
    static func connection(_ owner: String) -> Connection? {
        guard let data = UserDefaults.standard.data(forKey: key(owner)) else { return nil }
        return try? JSONDecoder().decode(Connection.self, from: data)
    }
    static func forget(_ owner: String) async {
        guard let old = connection(owner) else { return }
        UserDefaults.standard.removeObject(forKey: key(owner))
        await clear(old.profile)
    }
    static func clear(_ id: UUID) async {
        let store = WKWebsiteDataStore(forIdentifier: id)
        await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast)
        // A closing WebView can still hold its already-cleared container.
        try? await WKWebsiteDataStore.remove(forIdentifier: id)
    }

    private final class NoRedirects: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    static func refresh(_ target: GrokWeek.Request) async throws -> GrokWeek? {
        guard let link = connection(target.id) else { return nil }
        let result = try await query(target, profile: link.profile, expected: link.team)
        try Task.checkCancellation()
        guard connection(target.id) == link else { return nil }
        return result.0
    }

    static func connect(_ target: GrokWeek.Request, profile: UUID) async throws -> GrokWeek {
        let (amount, team) = try await query(target, profile: profile, expected: nil)
        try Task.checkCancellation()
        let old = connection(target.id)
        let data = try JSONEncoder().encode(Connection(profile: profile, team: team))
        UserDefaults.standard.set(data, forKey: key(target.id))
        if let old, old.profile != profile { await clear(old.profile) }
        return amount
    }

    private static func query(_ target: GrokWeek.Request, profile: UUID, expected: String?) async throws -> (GrokWeek, String) {
        let store = WKWebsiteDataStore(forIdentifier: profile)
        let cookies = await store.httpCookieStore.allCookies().filter {
            ["grok.com", ".grok.com"].contains($0.domain.lowercased()) && ($0.expiresDate ?? .distantFuture) > Date()
        }
        let teams = Set(cookies.filter { $0.name == "team_id" }.map(\.value))
        guard teams.count == 1, let team = teams.first, (1...64).contains(team.utf8.count),
              team.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 45 || $0 == 95 })
        else { throw GrokWeek.Failure.login }
        let fingerprint = GrokWeek.digest(team)
        if let expected, expected != fingerprint { throw GrokWeek.Failure.team }

        // Keep the read restricted to the two same-origin, read-only URLs.
        // Never use the shared URLSession or follow a sign-in redirect.
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.urlCredentialStorage = nil
        config.timeoutIntervalForRequest = 12
        config.timeoutIntervalForResource = 20
        guard let jar = config.httpCookieStorage else { throw GrokWeek.Failure.unavailable }
        config.httpShouldSetCookies = false
        config.httpCookieStorage = nil
        let names: Set<String> = ["sso", "WorkosCursorSessionToken", "WorkosCursorXaiOrigin"]
        for cookie in cookies where names.contains(cookie.name) { jar.setCookie(cookie) }
        let session = URLSession(configuration: config, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        func load(_ path: String, teamID: String? = nil) async throws -> Data {
            try Task.checkCancellation()
            let url = URL(string: "https://grok.com" + path)!
            let scoped = (jar.cookies(for: url) ?? []).filter { teamID != nil || $0.name == "sso" }
            guard !scoped.isEmpty else { throw GrokWeek.Failure.login }
            var req = URLRequest(url: url)
            req.allHTTPHeaderFields = HTTPCookie.requestHeaderFields(with: scoped)
            if let teamID { req.setValue(teamID, forHTTPHeaderField: "x-cursor-team-id") }
            let (data, response) = try await session.data(for: req)
            guard let http = response as? HTTPURLResponse else { throw GrokWeek.Failure.unavailable }
            switch http.statusCode {
            case 200: return data
            case 300..<400, 401, 403: throw GrokWeek.Failure.login
            default: throw GrokWeek.Failure.unavailable
            }
        }
        try GrokWeek.verify(try await load("/api/auth/session"), for: target)
        let usage = try await load("/dashboard/api/dashboard/v2/usage-status?scope=user", teamID: team)
        return (try GrokWeek.read(usage, for: target), fingerprint)
    }
}

private enum GrokWeeklyRead: EnvironmentKey {
    static let defaultValue: @MainActor @Sendable (GrokWeek.Request) async throws -> GrokWeek? = { request in
        try await GrokWebUsage.refresh(request)
    }
}

extension EnvironmentValues {
    var grokWeeklyRead: @MainActor @Sendable (GrokWeek.Request) async throws -> GrokWeek? {
        get { self[GrokWeeklyRead.self] }
        set { self[GrokWeeklyRead.self] = newValue }
    }
}

private struct GrokUsageBrowser: NSViewRepresentable {
    let profile: UUID
    let reload: Int
    @Binding var host: String

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate {
        let host: Binding<String>
        var reload = -1
        init(host: Binding<String>) { self.host = host }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            if action.targetFrame?.isMainFrame == true && action.request.url?.scheme != "https" { return .cancel }
            return .allow
        }
        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
            host.wrappedValue = webView.url?.host ?? ""
        }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            if (error as NSError).code != NSURLErrorCancelled { host.wrappedValue = "加载失败，请重试" }
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(host: $host) }
    func makeNSView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = WKWebsiteDataStore(forIdentifier: profile)
        let web = WKWebView(frame: .zero, configuration: configuration)
        web.navigationDelegate = context.coordinator
        return web
    }
    func updateNSView(_ web: WKWebView, context: Context) {
        guard reload != context.coordinator.reload else { return }
        context.coordinator.reload = reload
        web.load(URLRequest(url: URL(string: "https://grok.com/dashboard")!))
    }
    static func dismantleNSView(_ web: WKWebView, coordinator: Coordinator) {
        web.navigationDelegate = nil
        web.stopLoading()
    }
}

struct GrokUsageLogin: View {
    @Environment(\.dismiss) private var dismiss
    let target: GrokWeek.Request
    let label: String
    let complete: (GrokWeek) -> Void
    @State private var profile = UUID()
    @State private var host = "正在打开 grok.com…"
    @State private var reload = 0
    @State private var checking = false
    @State private var saved = false
    @State private var message: String?
    @State private var job: Task<Void, Never>?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("连接 Grok 网页用量").font(.headline)
                Spacer()
                Text(host).font(.caption).foregroundStyle(Palette.ink2)
                Button("打开用量页") { reload += 1 }.buttonStyle(.pill(.secondary, height: 24)).disabled(checking)
            }
            Text("请登录 \(label) 并确认团队。网页登录只保存在这台 Mac，用于读取每周已用和总额。可在账号菜单断开。")
                .font(.system(size: 12)).fixedSize(horizontal: false, vertical: true)
            GrokUsageBrowser(profile: profile, reload: reload, host: $host).clipShape(RoundedRectangle(cornerRadius: 10))
            HStack {
                if let message { Text(message).font(.system(size: 12)).foregroundStyle(Palette.ink2) }
                Spacer()
                Button("取消") { dismiss() }.keyboardShortcut(.cancelAction).disabled(checking)
                Button(checking ? "核对中…" : "核对并连接") {
                    checking = true
                    job = Task {
                        defer { checking = false }
                        do {
                            let amount = try await GrokWebUsage.connect(target, profile: profile)
                            saved = true
                            complete(amount)
                            dismiss()
                        } catch {
                            message = (error as? GrokWeek.Failure)?.rawValue ?? "暂时无法读取网页用量，请稍后重试。"
                        }
                    }
                }.buttonStyle(.pill(.primary, height: 27)).disabled(checking)
            }
        }.padding(16).frame(width: 790, height: 580).interactiveDismissDisabled(checking)
        .onDisappear {
            job?.cancel()
            if !saved { let unused = profile; Task { await GrokWebUsage.clear(unused) } }
        }
    }
}
