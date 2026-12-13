import Foundation
import Security

enum Pairing {
  enum Failure: Error, CustomStringConvertible {
    case missing, invalid, conflict, keychain(OSStatus)

    var description: String {
      switch self {
      case .missing: return "Import the original pairing key before opening Soundhop."
      case .invalid: return "The pairing key must contain exactly 32 bytes."
      case .conflict:
        return "The supplied key differs from the one in Keychain. Neither was changed."
      case .keychain(let code):
        return "Check access to your login keychain and reopen Soundhop (\(code))."
      }
    }
  }

  // Use the login keychain for this locally signed, non-sandboxed app.
  private static let query: [String: Any] = [
    kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: "dev.d3oxy.Soundhop",
    kSecAttrAccount as String: "pairing-v1",
  ]

  static func load() throws -> Data {
    var lookup = query
    lookup[kSecReturnData as String] = true
    lookup[kSecMatchLimit as String] = kSecMatchLimitOne
    var result: CFTypeRef?
    let status = SecItemCopyMatching(lookup as CFDictionary, &result)
    if status == errSecItemNotFound { throw Failure.missing }
    guard status == errSecSuccess else { throw Failure.keychain(status) }
    guard let key = result as? Data, key.count == 32 else { throw Failure.invalid }
    return key
  }

  // Import only through stdin so the secret never appears in argv or logs.
  static func importKey(_ key: Data) throws {
    guard key.count == 32 else { throw Failure.invalid }
    var item = query
    item[kSecAttrLabel as String] = "Soundhop pairing key"
    item[kSecValueData as String] = key
    let status = SecItemAdd(item as CFDictionary, nil)
    guard status == errSecSuccess || status == errSecDuplicateItem else {
      throw Failure.keychain(status)
    }
    guard try load() == key else { throw Failure.conflict }
  }
}
