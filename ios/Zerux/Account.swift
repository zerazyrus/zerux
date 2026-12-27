import AuthenticationServices
import CryptoKit
import Security
import UIKit

/// The user's account on their account server, and the computers signed in to it.
@MainActor @Observable
final class Account: NSObject, ASWebAuthenticationPresentationContextProviding {
    struct Device: Decodable, Identifiable {
        let id: String
        let name: String
        let os: String
        let online: Bool
        /// The number both screens show, while this one has still to be let in.
        let waiting: String?
        /// Where others open it, while it lets them.
        let url: URL?

        var isPhone: Bool { os.hasPrefix("iOS") }
    }

    struct Listing: Decodable {
        let email: String
        let own: String
        let devices: [Device]
    }

    struct Problem: LocalizedError {
        let errorDescription: String?
        init(_ text: String) { errorDescription = text }
    }

    /// The address as typed, or as it was last used.
    var server = UserDefaults.standard.string(forKey: "server") ?? ""
    private(set) var isSignedIn = Token.read() != nil
    private(set) var listing: Listing?
    /// Why the list may be an old one.
    private(set) var problem: String?
    @ObservationIgnored private var session: ASWebAuthenticationSession?

    // MARK: Signing in

    /// False when the user turned back.
    func signIn() async throws -> Bool {
        guard let base = address() else { throw Problem("Enter the address of your account server, like connect.example.com.") }
        let (verifier, mark) = (Self.random(), Self.random())
        let challenge = Data(SHA256.hash(data: Data(verifier.utf8))).base64URL
        let page = base.appending(path: "signin").appending(queryItems: [.init(name: "challenge", value: challenge), .init(name: "state", value: mark)])
        guard let back = try await browse(page) else { return false }
        let items = URLComponents(url: back, resolvingAgainstBaseURL: false)?.queryItems ?? []
        let said = Dictionary(items.map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { first, _ in first })
        guard said["state"] == mark else { throw Problem("This sign-in is no longer valid. Try again.") }
        guard let code = said["code"] else {
            if said["error"] == "cancelled" { return false }
            throw Problem(said["error"] == "not_allowed" ? "This Google account may not use that account server." : "Google did not confirm the account. Try again.")
        }
        struct Fetch: Encodable { let code, verifier, environmentId, name, os: String }
        struct Fetched: Decodable { let token: String }
        let device = UIDevice.current
        let fetch = Fetch(code: code, verifier: verifier, environmentId: Self.phone, name: device.name, os: "iOS \(device.systemVersion)")
        let fetched: Fetched = try await call(base, "token", post: try JSONEncoder().encode(fetch))
        try Token.write(fetched.token)
        server = base.absoluteString.replacing("https://", with: "").trimmingCharacters(in: ["/"])
        UserDefaults.standard.set(server, forKey: "server")
        (isSignedIn, listing, problem) = (true, nil, nil)
        return true
    }

    /// Google refuses a page inside an app; this is the browser's own.
    private func browse(_ page: URL) async throws -> URL? {
        try await withCheckedThrowingContinuation { done in
            let session = ASWebAuthenticationSession(url: page, callbackURLScheme: "zerux") { url, error in
                if let error, (error as? ASWebAuthenticationSessionError)?.code != .canceledLogin {
                    done.resume(throwing: error)
                } else {
                    done.resume(returning: url)
                }
            }
            session.presentationContextProvider = self
            self.session = session
            // Not started, it still reports why.
            session.start()
        }
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first ?? ASPresentationAnchor()
    }

    func signOut() async {
        // Without an answer it is signed out here all the same; a computer can remove it there.
        let _: Nothing? = try? await ask("signout", post: Data())
        forget(nil)
    }

    private func forget(_ why: String?) {
        Token.remove()
        (isSignedIn, listing, problem) = (false, nil, why)
    }

    // MARK: The computers

    func refresh() async {
        guard isSignedIn else { return }
        do {
            let listing: Listing = try await ask("computers")
            // Signed out while it was on its way.
            if isSignedIn { (self.listing, problem) = (listing, nil) }
        } catch where !Task.isCancelled {
            if isSignedIn { problem = error.localizedDescription }
        } catch {}
    }

    /// The link that signs this phone in to the computer, once.
    func link(to device: Device) async throws -> URL {
        struct Way: Decodable { let url: URL; let code: String }
        let way: Way = try await ask("computers/\(device.id)/connect", post: Data())
        guard let link = Computer.link(in: "\(way.url.absoluteString)/pair#token=\(way.code)") else { throw Problem.unexpected }
        return link
    }

    func approve(_ device: Device) async throws {
        let _: Nothing = try await ask("computers/\(device.id)/approve", post: Data())
        await refresh()
    }

    func remove(_ device: Device) async throws {
        let _: Nothing = try await ask("computers/\(device.id)/remove", post: Data())
        await refresh()
    }

    // MARK: Asking the server

    private struct Nothing: Decodable {}

    private func address() -> URL? {
        let typed = server.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URL(string: typed.contains("://") ? typed : "https://\(typed)"), let host = url.host(), !host.isEmpty,
              Computer.isSafe(url) else { return nil }
        return Computer.home(of: url)
    }

    private func ask<Answer: Decodable>(_ path: String, post body: Data? = nil) async throws -> Answer {
        guard let base = address(), let token = Token.read() else { throw Problem("This iPhone is not signed in.") }
        do {
            return try await call(base, path, post: body, token: token)
        } catch is SignedOut {
            forget("This iPhone was signed out of the account. Sign in again to use it.")
            throw Problem("This iPhone was signed out of the account.")
        }
    }

    private struct SignedOut: Error {}
    private struct Refused: Decodable { let error: String }

    private func call<Answer: Decodable>(_ base: URL, _ path: String, post body: Data?, token: String? = nil) async throws -> Answer {
        var request = URLRequest(url: base.appending(path: "api/\(path)"), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            request.httpMethod = "POST"
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        let (data, response): (Data, URLResponse)
        do {
            (data, response) = try await URLSession.shared.data(for: request)
        } catch {
            throw Problem("The account server does not answer. Check its address and the network.")
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401, token != nil { throw SignedOut() }
        guard (200 ..< 300).contains(status) else {
            throw (try? JSONDecoder().decode(Refused.self, from: data)).map { Problem($0.error) } ?? .unexpected
        }
        do {
            return try JSONDecoder().decode(Answer.self, from: data.isEmpty ? Data("{}".utf8) : data)
        } catch {
            throw Problem.unexpected
        }
    }

    private static func random() -> String {
        SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }.base64URL
    }

    /// Tells the account that it is the same phone when it signs in again.
    private static var phone: String {
        if let known = UserDefaults.standard.string(forKey: "phone") { return known }
        let new = UUID().uuidString
        UserDefaults.standard.set(new, forKey: "phone")
        return new
    }
}

private extension Account.Problem {
    static var unexpected: Self { Self("The account server gave an unexpected answer.") }
}

private extension Data {
    var base64URL: String {
        base64EncodedString().replacing("+", with: "-").replacing("/", with: "_").replacing("=", with: "")
    }
}

/// What signs this phone in at the account server, in the keychain and on this phone only.
private enum Token {
    private static let place: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: "net.thezera.zerux.account", kSecAttrAccount: "token"]

    static func read() -> String? {
        var found: CFTypeRef?
        guard SecItemCopyMatching(place.merging([kSecReturnData: true]) { $1 } as CFDictionary, &found) == errSecSuccess else { return nil }
        return (found as? Data).flatMap { String(data: $0, encoding: .utf8) }
    }

    static func write(_ token: String) throws {
        remove()
        let item = place.merging([kSecValueData: Data(token.utf8), kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]) { $1 }
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else { throw Account.Problem("The keychain did not keep the sign-in (\(status)).") }
    }

    static func remove() { SecItemDelete(place as CFDictionary) }
}
