import AppKit
import WebKit

// Each window owns one helper and one ephemeral WebKit store. Never place
// the session key in launch arguments, on the clipboard or in a URL.
@MainActor
final class Desktop: NSObject, NSApplicationDelegate, WKNavigationDelegate {
    private let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1160, height: 800),
                                  styleMask: [.titled, .closable, .resizable, .miniaturizable],
                                  backing: .buffered, defer: true)
    private let binary = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/jiandu")
    private var root = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".jiandu")
    private var process: Process?
    private var pipe: Pipe?
    private var origin: URL?
    private var web: WKWebView?
    private let testing = CommandLine.arguments.dropFirst().first == "--smoke-test"

    func applicationDidFinishLaunching(_ notification: Notification) {
        if testing {
            guard CommandLine.arguments.count == 3, CommandLine.arguments[2].hasPrefix("/") else { exit(2) }
            root = URL(fileURLWithPath: CommandLine.arguments[2])
        } else if let saved = UserDefaults.standard.url(forKey: "memoryFolder"), saved.isFileURL {
            root = saved
        }
        let menu = NSMenu()
        let application = NSMenu()
        application.addItem(withTitle: "关于 Jiandu", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        application.addItem(.separator())
        application.addItem(withTitle: "退出 Jiandu", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        menu.addItem(withTitle: "", action: nil, keyEquivalent: "").submenu = application
        let file = NSMenu(title: "记忆")
        for (label, action, key) in [
            ("选择记忆目录…", #selector(choose), "o"),
            ("使用默认目录", #selector(useDefault), ""),
            ("重新载入", #selector(reload), "r"),
            ("复制 MCP 配置", #selector(copyConfiguration), "k")
        ] {
            file.addItem(withTitle: label, action: action, keyEquivalent: key).target = self
        }
        file.addItem(.separator())
        file.addItem(withTitle: "关闭窗口", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        menu.addItem(withTitle: "", action: nil, keyEquivalent: "").submenu = file
        let edit = NSMenu(title: "编辑")
        for (label, action, key) in [
            ("剪切", "cut:", "x"), ("复制", "copy:", "c"), ("粘贴", "paste:", "v"), ("全选", "selectAll:", "a")
        ] {
            edit.addItem(withTitle: label, action: Selector(action), keyEquivalent: key)
        }
        menu.addItem(withTitle: "", action: nil, keyEquivalent: "").submenu = edit
        NSApp.mainMenu = menu

        window.title = "Jiandu"
        window.minSize = NSSize(width: 700, height: 500)
        window.isReleasedWhenClosed = false
        window.center()
        if !testing {
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
        reload()
    }

    @objc private func choose() {
        let panel = NSOpenPanel()
        panel.message = "选择 Jiandu 使用的记忆目录（MCP 配置中的 --data-dir）。仅浏览，不导入或移动文件。"
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.showsHiddenFiles = true
        panel.directoryURL = root
        guard panel.runModal() == .OK, let url = panel.url else { return }
        root = url
        UserDefaults.standard.set(url, forKey: "memoryFolder")
        reload()
    }

    @objc private func useDefault() {
        UserDefaults.standard.removeObject(forKey: "memoryFolder")
        root = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".jiandu")
        reload()
    }

    @objc private func copyConfiguration() {
        let server: [String: Any] = ["command": binary.path, "args": ["--data-dir", root.path]]
        guard let data = try? JSONSerialization.data(withJSONObject: ["mcpServers": ["jiandu": server]],
                                                      options: [.prettyPrinted, .withoutEscapingSlashes]) else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(String(decoding: data, as: UTF8.self), forType: .string)
        window.subtitle = "已复制 MCP 配置 · " + root.path
    }

    private func stop() {
        web?.stopLoading()
        web?.navigationDelegate = nil
        web = nil
        origin = nil
        process?.terminationHandler = nil
        try? pipe?.fileHandleForWriting.close()
        pipe = nil
        process = nil
    }

    private func fail() {
        stop()
        if testing { exit(1) }
        window.contentView = nil
        let alert = NSAlert()
        alert.messageText = "无法打开 Jiandu 本地控制台"
        alert.informativeText = "请检查应用是否完整，或在「记忆」菜单中重新选择记忆目录。"
        alert.addButton(withTitle: "重新载入")
        alert.addButton(withTitle: "选择记忆目录…")
        alert.addButton(withTitle: "退出")
        alert.beginSheetModal(for: window) { result in
            switch result {
            case .alertFirstButtonReturn: self.reload()
            case .alertSecondButtonReturn: self.choose()
            default: NSApp.terminate(nil)
            }
        }
    }

    @objc private func reload() {
        stop()
        window.subtitle = root.path
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = self
        web = view
        window.contentView = view
        let child = Process()
        let input = Pipe()
        let output = Pipe()
        let key = UUID().uuidString.replacingOccurrences(of: "-", with: "")
        child.executableURL = binary
        child.arguments = ["desktop-ui", "--data-dir", root.path]
        child.standardInput = input
        child.standardOutput = output
        child.terminationHandler = { child in
            DispatchQueue.main.async {
                if self.process === child { self.fail() }
            }
        }
        process = child
        pipe = input
        do {
            try child.run()
            try input.fileHandleForWriting.write(contentsOf: Data(key.utf8))
        } catch {
            fail()
            return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 15) {
            if self.process === child && self.origin == nil { self.fail() }
        }
        DispatchQueue.global().async {
            var line = Data()
            while line.count < 128, let byte = try? output.fileHandleForReading.read(upToCount: 1),
                  byte.first != 10 { line.append(byte) }
            let message = String(decoding: line, as: UTF8.self)
            DispatchQueue.main.async {
                guard self.process === child else { return }
                let prefix = "Jiandu console: http://127.0.0.1:"
                guard message.hasPrefix(prefix), message.last == "/",
                      let port = UInt16(message.dropFirst(prefix.count).dropLast()), port > 0,
                      let url = URL(string: "http://127.0.0.1:\(port)/"),
                      let cookie = HTTPCookie(properties: [
                        .name: "jiandu", .value: key, .domain: "127.0.0.1", .path: "/", .discard: "TRUE"
                      ]) else { self.fail(); return }
                config.websiteDataStore.httpCookieStore.setCookie(cookie) {
                    guard self.process === child else { return }
                    self.origin = url
                    view.load(URLRequest(url: url))
                }
            }
        }
    }

    func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let origin, let url = action.request.url, action.targetFrame?.isMainFrame == true,
              url.scheme == origin.scheme, url.host == origin.host, url.port == origin.port,
              url.path == "/" else { decisionHandler(.cancel); return }
        decisionHandler(.allow)
    }

    func webView(_ view: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        if web === view && (error as NSError).code != NSURLErrorCancelled { fail() }
    }

    func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
        if testing { checkConsole(view, attempts: 100) }
    }

    private func checkConsole(_ view: WKWebView, attempts: Int) {
        let script = "document.getElementById('result-count').textContent === '0 / 0 条' && document.getElementById('data-dir').textContent"
        view.evaluateJavaScript(script) { result, _ in
            if result as? String == self.root.path {
                print("Jiandu.app loaded the selected empty store in WebKit")
                NSApp.terminate(nil)
            } else if attempts > 0 {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
                    self.checkConsole(view, attempts: attempts - 1)
                }
            } else { self.fail() }
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ notification: Notification) { stop() }
}

@main
struct Jiandu {
    @MainActor static func main() {
        let app = NSApplication.shared
        let desktop = Desktop()
        app.delegate = desktop
        app.setActivationPolicy(.regular)
        withExtendedLifetime(desktop) { app.run() }
    }
}
