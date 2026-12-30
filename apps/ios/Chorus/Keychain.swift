import Foundation
import Security

enum Keychain {
    private static var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "app.chorus.mobile",
         kSecAttrAccount as String: "pairedMac"]
    }

    struct Failure: LocalizedError {
        var errorDescription: String? { "เข้าถึงพวงกุญแจไม่ได้ โปรดปลดล็อกเครื่องแล้วลองอีกครั้ง" }
    }

    static func load() throws -> Pairing? {
        var request = query
        request[kSecReturnData as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = result as? Data,
              let pairing = try? JSONDecoder().decode(Pairing.self, from: data) else { throw Failure() }
        return pairing
    }

    static func save(_ pairing: Pairing) throws {
        var item = query
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        let data = try JSONEncoder().encode(pairing)
        item[kSecValueData as String] = data
        let status = SecItemAdd(item as CFDictionary, nil)
        if status == errSecDuplicateItem {
            let values = [kSecValueData as String: data]
            guard SecItemUpdate(query as CFDictionary, values as CFDictionary) == errSecSuccess else { throw Failure() }
        } else if status != errSecSuccess { throw Failure() }
    }

    static func remove() throws {
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure() }
    }
}
