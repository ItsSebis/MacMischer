import Foundation
import Security

/// PINs per server ID, kept in the Keychain (this device only).
enum PinStore {
    private static let service = "MacMischerRemote.pin"

    static func get(_ serverID: String) -> String? {
        var query = base(serverID)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func set(_ pin: String, for serverID: String) {
        delete(serverID)
        var item = base(serverID)
        item[kSecValueData as String] = Data(pin.utf8)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(item as CFDictionary, nil)
    }

    static func delete(_ serverID: String) {
        SecItemDelete(base(serverID) as CFDictionary)
    }

    private static func base(_ serverID: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: serverID]
    }
}
