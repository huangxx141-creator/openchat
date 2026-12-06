import Foundation
import LocalAuthentication
import Security

enum VaultError: Error {
    case passcode, keyUnavailable, storage

    var message: String {
        switch self {
        case .passcode: return "请先在 iPhone 设置中启用锁屏密码，解锁后重试。"
        case .keyUnavailable: return "无法读取此设备的数据库密钥。已有记录未被删除或重建。"
        case .storage: return "无法打开受保护的本机数据库。请解锁设备并检查可用空间。"
        }
    }
}

enum DeviceVault {
    static func open() throws -> OpaquePointer {
        guard LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else {
            throw VaultError.passcode
        }
        let fm = FileManager.default
        var dir = try fm.url(for: .applicationSupportDirectory, in: .userDomainMask,
                             appropriateFor: nil, create: true).appendingPathComponent("OpenChat", isDirectory: true)
        let protection: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.complete]
        try fm.createDirectory(at: dir, withIntermediateDirectories: true, attributes: protection)
        try fm.setAttributes(protection, ofItemAtPath: dir.path)
        var attrs = URLResourceValues()
        attrs.isExcludedFromBackup = true
        try dir.setResourceValues(attrs)
        let db = dir.appendingPathComponent("chat.db")
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "im.openchat.ios.preview.sqlcipher",
            kSecAttrAccount as String: "local-database-v1",
            kSecAttrSynchronizable as String: false
        ]
        var read = query
        read[kSecReturnData as String] = true
        read[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(read as CFDictionary, &result)
        var key: Data
        switch status {
        case errSecSuccess:
            guard let found = result as? Data, found.count == 32 else { throw VaultError.keyUnavailable }
            key = found
            result = nil
        case errSecItemNotFound:
            // fileExists hides I/O errors. Only an enumerated empty store can get a new key.
            guard try fm.contentsOfDirectory(atPath: dir.path).isEmpty else { throw VaultError.keyUnavailable }
            key = Data(count: 32)
            let generated = key.withUnsafeMutableBytes { (b: UnsafeMutableRawBufferPointer) in
                SecRandomCopyBytes(kSecRandomDefault, b.count, b.baseAddress!)
            }
            guard generated == errSecSuccess else { throw VaultError.storage }
            var insert = query
            insert[kSecAttrAccessible as String] = kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly
            insert[kSecValueData as String] = key
            let added = SecItemAdd(insert as CFDictionary, nil)
            guard added == errSecSuccess else {
                key.resetBytes(in: 0..<key.count)
                if !LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) { throw VaultError.passcode }
                throw VaultError.keyUnavailable
            }
        default:
            throw VaultError.keyUnavailable
        }
        defer { key.resetBytes(in: 0..<key.count) }
        let handle = key.withUnsafeBytes { bytes in
            db.path.withCString { openchat_ios_open($0, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count) }
        }
        guard let handle else { throw VaultError.storage }
        return handle
    }
}

// The handle never leaves this queue. A pending background close precedes any reopen.
final class CoreSession {
    private let queue = DispatchQueue(label: "im.openchat.ios.core", qos: .userInitiated)
    private var handle: OpaquePointer?
    private var route = "", pageID = ""
    private var lastSend: (revision: Int, draft: String)?

    private func step(_ action: String, _ values: [String: Any]) throws -> [String: Any] {
        guard let handle else { throw VaultError.storage }
        let raw = try JSONSerialization.data(withJSONObject: ["action": action, "values": values])
        guard let text = String(data: raw, encoding: .utf8),
              let reply = text.withCString({ openchat_ios_step(handle, $0) }) else { throw VaultError.storage }
        defer { weiyi_core_free_string(reply) }
        guard let page = try JSONSerialization.jsonObject(with: Data(bytes: reply, count: strlen(reply))) as? [String: Any]
        else { throw VaultError.storage }
        return page
    }

    func event(_ action: String, _ values: [String: Any], revision: Int,
               completion: @escaping (Result<[String: Any], Error>) -> Void) {
        queue.async {
            let result = Result {
                if action == "start", self.handle == nil { self.handle = try DeviceVault.open() }
                let page = try self.step(action, values)
                self.route = page["route"] as? String ?? ""
                self.pageID = page["id"] as? String ?? ""
                if page["clear_inputs"] as? Bool == true, let draft = values["draft"] as? String {
                    self.lastSend = (revision, draft)
                }
                return page
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func didDisplaySend(_ revision: Int) {
        queue.async {
            if self.lastSend?.revision == revision { self.lastSend = nil }
        }
    }

    func suspend(_ values: [String: Any], displayedRoute: String, displayedID: String, displayedRevision: Int,
                 completion: @escaping () -> Void) {
        queue.async {
            if let handle = self.handle {
                // UIKit can background before a pending navigation/send reply is painted.
                // Never file the previous chat's draft under the destination, or restore a sent draft.
                var fields: [String: Any] = [:]
                fields["draft"] = backgroundDraft(values["draft"] as? String, displayedRoute: displayedRoute,
                    displayedID: displayedID, displayedRevision: displayedRevision, workerRoute: self.route,
                    workerID: self.pageID, lastSend: self.lastSend)
                _ = try? self.step("background", fields)
                openchat_ios_close(handle)
                self.handle = nil
            }
            self.route = ""; self.pageID = ""; self.lastSend = nil
            DispatchQueue.main.async(execute: completion)
        }
    }
}
