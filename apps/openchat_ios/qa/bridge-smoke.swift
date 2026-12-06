import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

typealias RustHandle = OpaquePointer

enum SmokeError: Error, CustomStringConvertible {
    case failed(String)
    var description: String {
        switch self { case .failed(let message): return message }
    }
}

func require(_ condition: @autoclosure () -> Bool, _ message: String) throws {
    if !condition() { throw SmokeError.failed(message) }
}

func rustString(_ pointer: UnsafeMutablePointer<CChar>?) throws -> String {
    guard let pointer else { throw SmokeError.failed("Rust returned a null string") }
    defer { weiyi_core_free_string(pointer) }
    return String(cString: pointer)
}

func openDatabase(path: String, key: [UInt8]) -> RustHandle? {
    path.withCString { pathPointer in
        key.withUnsafeBufferPointer { keyBuffer in
            openchat_ios_open(pathPointer, keyBuffer.baseAddress, keyBuffer.count)
        }
    }
}

func step(_ handle: RustHandle, action: String, values: [String: Any] = [:]) throws -> [String: Any] {
    let event: [String: Any] = ["action": action, "values": values]
    let data = try JSONSerialization.data(withJSONObject: event, options: [.sortedKeys])
    let raw = try data.withUnsafeBytes { bytes -> String in
        guard let base = bytes.baseAddress else { throw SmokeError.failed("empty event") }
        return String(decoding: UnsafeBufferPointer(start: base.assumingMemoryBound(to: UInt8.self), count: bytes.count), as: UTF8.self)
    }
    let response = try raw.withCString { eventPointer in
        try rustString(openchat_ios_step(handle, eventPointer))
    }
    guard let object = try JSONSerialization.jsonObject(with: Data(response.utf8)) as? [String: Any] else {
        throw SmokeError.failed("Rust returned non-object JSON for (action)")
    }
    return object
}

func qrModules(_ code: String) throws -> (width: Int, modules: Data)? {
    guard let pointer = code.withCString({ openchat_ios_qr_modules($0) }) else { return nil }
    let json = try rustString(pointer)
    guard let payload = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
          let width = payload["width"] as? Int,
          let encoded = payload["modules_b64"] as? String,
          let modules = Data(base64Encoded: encoded) else {
        throw SmokeError.failed("malformed QR modules payload")
    }
    return (width, modules)
}

func qrRead(_ pixels: Data?, width: Int, height: Int) throws -> String? {
    guard let pixels else {
        guard let result = openchat_ios_qr_read(nil, width, height) else { return nil }
        return try rustString(result)
    }
    return try pixels.withUnsafeBytes { bytes in
        let pointer = bytes.baseAddress?.assumingMemoryBound(to: UInt8.self)
        guard let result = openchat_ios_qr_read(pointer, width, height) else { return nil }
        return try rustString(result)
    }
}

func run() throws {
    let fileManager = FileManager.default
    let root = fileManager.temporaryDirectory.appendingPathComponent("openchat-ios-bridge-\(UUID().uuidString)", isDirectory: true)
    try fileManager.createDirectory(at: root, withIntermediateDirectories: true)
    defer { try? fileManager.removeItem(at: root) }

    let database = root.appendingPathComponent("openchat.sqlite").path
    let correctKey = [UInt8](repeating: 0x5a, count: 32)
    let wrongKey = [UInt8](repeating: 0xa5, count: 32)

    guard let first = openDatabase(path: database, key: correctKey) else {
        throw SmokeError.failed("iOS open failed for a fresh SQLCipher database")
    }
    let onboarding = try step(first, action: "start")
    try require(onboarding["route"] as? String == "onboarding", "fresh database did not enter onboarding")
    let created = try step(first, action: "people.identity.create", values: ["display_name": "Swift Host"])
    try require(created["route"] as? String == "me", "identity creation did not return the profile view")
    let background = try step(first, action: "background")
    try require(background["route"] as? String == "background", "background event did not hide the view")
    openchat_ios_close(first)

    try require(openDatabase(path: database, key: wrongKey) == nil, "wrong SQLCipher key opened the database")

    guard let second = openDatabase(path: database, key: correctKey) else {
        throw SmokeError.failed("correct key could not reopen the persisted database")
    }
    let messages = try step(second, action: "start")
    try require(messages["route"] as? String == "messages", "persisted identity did not return to messages")
    let locked = try step(second, action: "open", values: ["route": "privacy"])
    try require(locked["auth"] as? Bool == true, "protected privacy route did not request authentication")
    let unlocked = try step(second, action: "auth_ok")
    try require(unlocked["route"] as? String == "privacy" && unlocked["auth"] as? Bool != true, "auth_ok did not unlock privacy route")
    let protectedBackground = try step(second, action: "background")
    try require(protectedBackground["route"] as? String == "background", "protected background did not return background view")
    let reauth = try step(second, action: "resume")
    try require(reauth["auth"] as? Bool == true, "resume did not re-lock the protected route")
    openchat_ios_close(second)

    let invite = "weiyi:v1:invite:test-only-swift-host"
    guard let qr = try qrModules(invite) else { throw SmokeError.failed("valid invite QR was rejected") }
    try require(qr.width > 0 && qr.modules.count == qr.width * qr.width, "QR module dimensions are inconsistent")
    let scale = 4
    let side = (qr.width + 8) * scale
    var image = Data(repeating: 255, count: side * side)
    image.withUnsafeMutableBytes { bytes in
        let output = bytes.bindMemory(to: UInt8.self)
        for y in 0..<(qr.width * scale) {
            for x in 0..<(qr.width * scale) {
                output[(y + 16) * side + x + 16] = qr.modules[(y / scale) * qr.width + x / scale] == 0 ? 255 : 0
            }
        }
    }
    let decoded = try qrRead(image, width: side, height: side)
    try require(decoded == invite, "QR round-trip did not preserve the invite code")
    let emptyQR = try qrModules("")
    try require(emptyQR == nil, "empty QR code was accepted")
    let oversizeQR = try qrModules("weiyi:v1:invite:" + String(repeating: "a", count: 20_000))
    try require(oversizeQR == nil, "oversize QR code was accepted")
    let nullPixels = try qrRead(nil, width: 1, height: 1)
    try require(nullPixels == nil, "null QR pixels were accepted")
    let onePixel = Data([255])
    let oversizeImage = try qrRead(onePixel, width: 2_049, height: 1)
    try require(oversizeImage == nil, "oversize QR dimensions were accepted")

    print("PASS: iOS C ABI host smoke (open/create/persist/background/wrong-key/protected-flow/QR/bounds)")
}

do {
    try run()
} catch {
    fputs("FAIL: \(error)\n", stderr)
    exit(1)
}
