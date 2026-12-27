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
            .navigationTitle(account.isSignedIn ? "Computers" : "Zerux")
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
        return Form {
            Section {
                TextField("connect.example.com", text: $account.server)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.URL)
                    .submitLabel(.go)
                    .onSubmit(startSignIn)
                    .accessibilityLabel("Account server")
                Button(action: startSignIn) {
                    HStack {
                        Text("Sign in with Google")
                        Spacer()
                        if busy { ProgressView() }
                    }
                }
                .disabled(busy || account.server.trimmingCharacters(in: .whitespaces).isEmpty)
            } header: {
                Text("Account server")
            } footer: {
                VStack(alignment: .leading, spacing: 8) {
                    if let problem = account.problem { Text(problem).foregroundStyle(.red) }
                    Text("The same address and Google account as in Zerux on your computer, under Settings > Devices.")
                }
            }
            Section {
                Button("Pair with a code", systemImage: "qrcode.viewfinder", action: pair)
            } footer: {
                Text("For a computer you reach through Tailscale or your own server, without an account.")
            }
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
                if let number = listing.devices.first(where: { $0.id == listing.own })?.waiting {
                    waiting(number)
                } else {
                    let others = listing.devices.filter { $0.id != listing.own }
                    ForEach(others.filter { $0.waiting != nil }) { asks($0) }
                    let usable = others.filter { $0.waiting == nil && !$0.isPhone }
                    Section {
                        ForEach(usable) { row($0) }
                    } footer: {
                        if usable.isEmpty { Text("No computer is signed in yet. In Zerux on your computer, open Settings > Devices and sign in with the same Google account.") }
                    }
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

    private func waiting(_ number: String) -> some View {
        Section {
            VStack(spacing: 12) {
                Text(number)
                    .font(.system(size: 48, weight: .semibold, design: .monospaced))
                    .accessibilityLabel(number.map(String.init).joined(separator: " "))
                Text("Waiting for approval").font(.headline)
                Text("On a computer that is signed in already, open Settings > Devices and approve this iPhone. It shows the same number.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 16)
        }
    }

    private func asks(_ device: Account.Device) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 12) {
                Text("\(device.name) wants to join").font(.headline)
                Text("Approve only if it shows the number \(device.waiting ?? "").").font(.subheadline).foregroundStyle(.secondary)
                HStack {
                    Button("Refuse") { run { try await account.remove(device) } }.buttonStyle(.bordered)
                    Button("Approve") { run { try await account.approve(device) } }.buttonStyle(.borderedProminent)
                }
                .disabled(busy)
            }
            .padding(.vertical, 4)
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
        return device.url == nil ? "\(device.os), does not let other devices use it" : "\(device.os), online"
    }
}
