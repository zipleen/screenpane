// SPDX-License-Identifier: AGPL-3.0-or-later
// Remote Mic: the menu bar app that receives a device's microphone and feeds the virtual microphone.

import AppKit
import ServiceManagement
import SwiftUI

@main
struct RemoteMicApp {
    @MainActor static func main() {
        let app = NSApplication.shared
        let delegate = AppDelegate()
        app.delegate = delegate
        app.setActivationPolicy(.accessory)
        app.run()
    }
}

/// This Mac's id in pairings: random, made once. Not a secret.
private func helperID() -> Data {
    let key = "helperID"
    if let saved = UserDefaults.standard.data(forKey: key), saved.count == 16 { return saved }
    let id = Proto.random(16)
    UserDefaults.standard.set(id, forKey: key)
    return id
}

private final class PairingModel: ObservableObject {
    @Published var device = ""
    @Published var host = ""
    @Published var code = ""
    @Published var secondsLeft = 0
    @Published var message = ""
}

private struct PairingView: View {
    @ObservedObject var model: PairingModel
    let allow: () -> Void
    let close: () -> Void

    var body: some View {
        VStack(spacing: 14) {
            if !model.message.isEmpty {
                Text(model.message).font(.headline)
                Button("Close", action: close).keyboardShortcut(.defaultAction)
            } else if model.code.isEmpty {
                Text("“\(model.device)” wants to be a microphone of this Mac")
                    .font(.headline)
                    .multilineTextAlignment(.center)
                Text("From \(model.host). Allow only a device of yours that you are connecting now.")
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                HStack {
                    Button("Deny", action: close).keyboardShortcut(.cancelAction)
                    Button("Allow", action: allow)
                }
            } else {
                Text("Type this code on “\(model.device)”").font(.headline)
                Text(model.code)
                    .font(.system(size: 44, weight: .semibold, design: .monospaced))
                Text("The code works once, for \(model.secondsLeft) more seconds.")
                    .foregroundStyle(.secondary)
                Button("Cancel", action: close).keyboardShortcut(.cancelAction)
            }
        }
        .padding(28)
        .frame(width: 440)
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate, NSWindowDelegate {
    private let buffer = JitterBuffer()
    private lazy var microphone = makeVirtualMic(buffer: buffer)
    private lazy var server = Server(store: KeychainStore(), helperID: helperID(), buffer: buffer, sink: microphone)
    private var statusItem: NSStatusItem!
    private var timer: Timer?
    private var pairingWindow: NSWindow?
    private let model = PairingModel()
    private var startError: String?

    func applicationDidFinishLaunching(_ notification: Notification) {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        let menu = NSMenu()
        menu.delegate = self
        statusItem.menu = menu
        server.onPairing = { [weak self] event in
            MainActor.assumeIsolated { self?.pairing(event) }
        }
        do {
            try server.start()
        } catch {
            startError = "\(error)"
        }
        setIcon("mic")
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        server.stop()
    }

    private func setIcon(_ name: String) {
        let image = NSImage(systemSymbolName: name, accessibilityDescription: "Remote Mic")
        image?.isTemplate = true
        statusItem.button?.image = image
    }

    private func tick() {
        let s = server.snapshot()
        setIcon(s.activeDevice == nil ? "mic" : "mic.fill")
        if let left = s.pairingSecondsLeft { model.secondsLeft = left }
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        let s = server.snapshot()
        menu.removeAllItems()
        func info(_ text: String) {
            let item = NSMenuItem(title: text, action: nil, keyEquivalent: "")
            item.isEnabled = false
            menu.addItem(item)
        }
        if let startError {
            info("Not listening: \(startError)")
        } else if let device = s.activeDevice {
            info("Receiving from \(device) (\(s.activeHost ?? "?"))")
            info(s.micInUse ? "An app is using the microphone" : "No app is using the microphone")
            info("Buffer \(s.buffer.bufferedMs) ms, \(s.lost) of \(s.received + s.lost) frames lost")
        } else {
            info("No device connected")
        }
        if s.activeDevice == nil {
            info("“Remote Microphone” appears when a device connects")
        } else {
            info(s.micReady ? "“Remote Microphone” is there (\(microphone.kind))"
                 : "The virtual microphone does not work (see README)")
        }
        menu.addItem(.separator())
        let devices = NSMenuItem(title: "Paired Devices", action: nil, keyEquivalent: "")
        let list = NSMenu()
        if s.devices.isEmpty {
            list.addItem(NSMenuItem(title: "None", action: nil, keyEquivalent: ""))
        }
        for d in s.devices {
            let entry = item("Remove “\(d.name)” (\(d.id.prefix(3).hex))", #selector(remove(_:)))
            entry.representedObject = d.id
            list.addItem(entry)
        }
        devices.submenu = list
        menu.addItem(devices)
        let login = item("Start at Login", #selector(toggleLogin))
        login.state = SMAppService.mainApp.status == .enabled ? .on : .off
        menu.addItem(login)
        menu.addItem(.separator())
        menu.addItem(item("Quit Remote Mic", #selector(quit)))
    }

    private func item(_ title: String, _ action: Selector) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        item.target = self
        return item
    }

    private func pairing(_ event: Server.PairingEvent) {
        switch event {
        case .request(let name, let host):
            model.device = name
            model.host = host
            model.code = ""
            model.message = ""
            showPairing()
        case .paired(let name):
            model.code = ""
            model.message = "Paired with “\(name)”."
        case .ended(let why):
            model.code = ""
            model.message = why
        }
    }

    private func showPairing() {
        if pairingWindow == nil {
            let view = PairingView(model: model,
                                   allow: { [weak self] in self?.allowPairing() },
                                   close: { [weak self] in self?.pairingWindow?.close() })
            let window = NSWindow(contentViewController: NSHostingController(rootView: view))
            window.title = "Remote Mic"
            window.styleMask = [.titled, .closable]
            window.isReleasedWhenClosed = false
            window.level = .floating
            window.delegate = self
            window.center()
            pairingWindow = window
        }
        NSApp.activate()
        pairingWindow?.makeKeyAndOrderFront(nil)
    }

    private func allowPairing() {
        if let code = server.answer(allow: true) {
            model.secondsLeft = Int(Server.pairingSeconds)
            model.code = Proto.display(code: code)
        } else {
            model.message = "The request is gone."
        }
    }

    /// Closing the window denies or cancels an open request.
    func windowWillClose(_ notification: Notification) {
        if model.message.isEmpty {
            if model.code.isEmpty {
                server.answer(allow: false)
            } else {
                server.cancelPairing()
            }
        }
        model.code = ""
        pairingWindow = nil
    }

    @objc private func remove(_ sender: NSMenuItem) {
        if let id = sender.representedObject as? Data { server.removeDevice(id: id) }
    }

    @objc private func toggleLogin() {
        do {
            if SMAppService.mainApp.status == .enabled {
                try SMAppService.mainApp.unregister()
            } else {
                try SMAppService.mainApp.register()
            }
        } catch {
            let alert = NSAlert()
            alert.messageText = "Could not change Start at Login"
            alert.informativeText = error.localizedDescription
            alert.runModal()
        }
    }

    @objc private func quit() {
        NSApp.terminate(nil)
    }
}
