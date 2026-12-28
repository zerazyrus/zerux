import SwiftUI

/// Signs in with Google and lists the computers of the account; or pairs with one by a code.
struct ComputersView: View {
    let account: Account
    let open: (URL) -> Void
    let pair: () -> Void
    @State private var busy = false
    @State private var connecting: String?
    @State private var failure: String?

    var body: some View {
        NavigationStack {
            Group {
                if account.isSignedIn { computers } else { signIn }
            }
            .navigationTitle(account.isSignedIn ? "Environments" : "")
        }
        .alert("That did not work", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {} message: { Text(failure ?? "") }
    }

    private func run(_ action: @escaping () async throws -> Void) {
        busy = true
        Task {
            do { try await action() } catch { failure = error.localizedDescription }
            (busy, connecting) = (false, nil)
        }
    }

    // MARK: Signed out

    private var signIn: some View {
        @Bindable var account = account
        return ScrollView {
            VStack(spacing: 16) {
                Text("Welcome to Zerux").font(.largeTitle.bold())
                Text("Sign in once to connect to all your computers.").foregroundStyle(.secondary)
                if account.asksServer {
                    TextField("connect.example.com", text: $account.server)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .submitLabel(.go)
                        .onSubmit(startSignIn)
                        .accessibilityLabel("Account server")
                        .padding(14)
                        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 14))
                        .padding(.top, 16)
                }
                if let problem = account.problem { Text(problem).font(.footnote).foregroundStyle(.red) }
                Button(action: startSignIn) {
                    ZStack {
                        Text("Sign in").opacity(busy ? 0 : 1)
                        if busy { ProgressView() }
                    }
                    .font(.headline)
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .controlSize(.large)
                .disabled(busy || account.server.trimmingCharacters(in: .whitespaces).isEmpty)
                .padding(.top, 16)
                Button(action: pair) { Text("Pair with a code").underline() }.foregroundStyle(.secondary)
            }
            .multilineTextAlignment(.center)
            .padding(.horizontal, 28)
            .containerRelativeFrame(.vertical)
        }
    }

    private func startSignIn() {
        guard !busy else { return }
        run { _ = try await account.signIn() }
    }

    // MARK: Signed in

    private var computers: some View {
        List {
            if let problem = account.problem {
                Section { Label(problem, systemImage: "wifi.exclamationmark").foregroundStyle(.secondary) }
            }
            if let listing = account.listing {
                let computers = listing.devices.filter { $0.id != listing.own && !$0.isPhone }
                Section {
                    ForEach(computers) { row($0) }
                } footer: {
                    if computers.isEmpty { Text("No environments yet. In Zerux on your computer, open Settings and sign in to Zerux Connect with the same Google account.") }
                }
            } else if account.problem == nil {
                ProgressView().frame(maxWidth: .infinity).listRowBackground(Color.clear)
            }
        }
        .toolbar {
            Menu("Account", systemImage: "person.crop.circle") {
                Section(account.listing?.email ?? "") {
                    Button("Pair with a code", systemImage: "qrcode.viewfinder", action: pair)
                    Button("Sign out", systemImage: "rectangle.portrait.and.arrow.right", role: .destructive) { run { await account.signOut() } }
                }
            }
        }
        .refreshable { await account.refresh() }
        .task {
            while !Task.isCancelled {
                await account.refresh()
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }

    private func row(_ device: Account.Device) -> some View {
        Button {
            connecting = device.id
            run { open(try await account.link(to: device)) }
        } label: {
            HStack(spacing: 14) {
                Image(systemName: device.os == "macOS" ? "laptopcomputer" : "desktopcomputer").font(.title3).frame(width: 32)
                VStack(alignment: .leading, spacing: 2) {
                    Text(device.name)
                    Text(status(of: device)).font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer()
                if connecting == device.id { ProgressView() } else if usable(device) {
                    Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.tertiary)
                }
            }
            .contentShape(.rect)
        }
        .foregroundStyle(.primary)
        .disabled(busy || !usable(device))
    }

    private func usable(_ device: Account.Device) -> Bool { device.online && device.url != nil }

    private func status(of device: Account.Device) -> String {
        if !device.online { return "\(device.os), offline" }
        return device.url == nil ? "\(device.os), not published" : "\(device.os), online"
    }
}
