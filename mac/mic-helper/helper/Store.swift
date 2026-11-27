// SPDX-License-Identifier: AGPL-3.0-or-later
// Paired devices: the id, a name, and the device key. The app keeps the keys in the login Keychain (ADR 0010).

import Foundation
import Security
import os

struct PairedDevice {
    let id: Data
    let name: String
    let key: Data
}

protocol PairedStore {
    func load() -> [PairedDevice]
    func add(_ device: PairedDevice) -> Bool
    func remove(id: Data)
}

/// For tests: nothing is written anywhere.
final class MemoryStore: PairedStore {
    private var devices: [PairedDevice] = []

    func load() -> [PairedDevice] { devices }

    func add(_ device: PairedDevice) -> Bool {
        devices.removeAll { $0.id == device.id }
        devices.append(device)
        return true
    }

    func remove(id: Data) { devices.removeAll { $0.id == id } }
}

/// One generic password item per device: account = device id (hex), data = key, comment = name.
final class KeychainStore: PairedStore {
    private let service = "org.remotemic.helper"
    private let log = Logger(subsystem: "org.remotemic.helper", category: "keychain")

    private func query(_ account: String? = nil) -> [CFString: Any] {
        var q: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: service]
        if let account { q[kSecAttrAccount] = account }
        return q
    }

    func load() -> [PairedDevice] {
        // The file keychain cannot return the data of many items at once: list them, then read each.
        var q = query()
        q[kSecMatchLimit] = kSecMatchLimitAll
        q[kSecReturnAttributes] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &result)
        guard status == errSecSuccess, let items = result as? [[CFString: Any]] else {
            if status != errSecItemNotFound { log.error("listing paired devices: \(status)") }
            return []
        }
        return items.compactMap { item in
            guard let account = item[kSecAttrAccount] as? String, let id = Data(hex: account) else { return nil }
            var one = query(account)
            one[kSecReturnData] = true
            var data: CFTypeRef?
            let status = SecItemCopyMatching(one as CFDictionary, &data)
            guard status == errSecSuccess, let key = data as? Data, key.count == 32 else {
                log.error("reading a paired device: \(status)")
                return nil
            }
            return PairedDevice(id: id, name: item[kSecAttrComment] as? String ?? "device", key: key)
        }
    }

    func add(_ device: PairedDevice) -> Bool {
        remove(id: device.id)
        var q = query(device.id.hex)
        q[kSecAttrLabel] = "Remote Mic: \(device.name)"
        q[kSecAttrComment] = device.name
        q[kSecValueData] = device.key
        let status = SecItemAdd(q as CFDictionary, nil)
        if status != errSecSuccess { log.error("saving a paired device: \(status)") }
        return status == errSecSuccess
    }

    func remove(id: Data) {
        let status = SecItemDelete(query(id.hex) as CFDictionary)
        if status != errSecSuccess && status != errSecItemNotFound { log.error("removing a paired device: \(status)") }
    }
}
