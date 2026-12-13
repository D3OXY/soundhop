import Foundation
import Security

enum Pairing {
  struct PC: Hashable {
    let ip: UInt32
    let name: String

    var address: String {
      [24, 16, 8, 0].map { String((ip >> $0) & 255) }.joined(separator: ".")
    }
  }

  static func nearby() -> [PC] {
    var pcs = Array(repeating: NearbyPC(), count: 16)
    let capacity = pcs.count
    let count = sh_discover(&pcs, capacity)
    return pcs.prefix(count).map { pc in
      let name = withUnsafeBytes(of: pc.name) { bytes in
        String(decoding: bytes.prefix(while: { $0 != 0 }), as: UTF8.self)
      }
      return PC(ip: pc.ip, name: name)
    }.sorted { ($0.name, $0.ip) < ($1.name, $1.ip) }
  }

  enum Failure: Error, CustomStringConvertible {
    case invalid, network, unavailable, mismatch, unconfirmed
    case keychain(OSStatus)

    var description: String {
      switch self {
      case .invalid: return "Couldn’t verify the new key in Keychain. Pair again."
      case .keychain(let code): return "Check access to your login keychain (\(code))."
      case .network: return "Check local network access and try again."
      case .unavailable:
        return "No PC replied. Open a new code and check your LAN or Tailscale connection."
      case .mismatch: return "That code didn’t match. Check the code on your PC."
      case .unconfirmed: return "Windows didn’t confirm. Generate a new code and try again."
      }
    }
  }

  private static let query: [String: Any] = [
    kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: "dev.d3oxy.Soundhop",
    kSecAttrAccount as String: "pairing-v1",
  ]

  static func load() throws -> Data? {
    var lookup = query
    lookup[kSecReturnData as String] = true
    lookup[kSecMatchLimit as String] = kSecMatchLimitOne
    var result: CFTypeRef?
    let status = SecItemCopyMatching(lookup as CFDictionary, &result)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess else { throw Failure.keychain(status) }
    guard let key = result as? Data, key.count == 32 else { throw Failure.invalid }
    return key
  }

  static func address(_ text: String) -> UInt32? {
    if text.isEmpty { return 0 }
    var addr = in_addr()
    guard inet_pton(AF_INET, text, &addr) == 1 else { return nil }
    let ip = UInt32(bigEndian: addr.s_addr)
    guard ip >> 24 > 0, ip >> 24 < 224, ip >> 24 != 127 else { return nil }
    return ip
  }

  static func pair(code: String, ip: UInt32, selected: PC?) throws -> Data {
    let digits = Array(code.utf8)
    guard digits.count == 8 else { throw Failure.mismatch }
    // Check Keychain access before asking the PC to replace an existing pair.
    let updating = try load() != nil
    var key = Data(count: 32)
    let result = key.withUnsafeMutableBytes { bytes in
      sh_pair(
        digits, selected?.ip ?? ip, selected != nil, bytes.bindMemory(to: UInt8.self).baseAddress)
    }
    switch result {
    case 0: break
    case 2: throw Failure.unavailable
    case 3: throw Failure.mismatch
    case 4: throw Failure.unconfirmed
    default: throw Failure.network
    }
    let status: OSStatus
    if updating {
      status = SecItemUpdate(query as CFDictionary, [kSecValueData as String: key] as CFDictionary)
    } else {
      var item = query
      item[kSecAttrLabel as String] = "Soundhop pairing key"
      item[kSecValueData as String] = key
      status = SecItemAdd(item as CFDictionary, nil)
    }
    guard status == errSecSuccess else { throw Failure.keychain(status) }
    guard try load() == key else { throw Failure.invalid }
    return key
  }
}
