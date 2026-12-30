import SwiftUI

struct ContentView: View {
    @EnvironmentObject private var store: SettingsStore
    @State private var showSetup = false
    @State private var showScanner = false
    @State private var reloadToken = UUID()
    @State private var loadError: String?

    @State private var hostInput = ""
    @State private var tokenInput = ""

    var body: some View {
        ZStack {
            Color(red: 10/255, green: 6/255, blue: 7/255).ignoresSafeArea()

            if store.hasValidURL {
                DeckWebView(
                    urlString: store.savedURL,
                    hideBars: store.hideBars,
                    reloadToken: reloadToken,
                    onFail: { err in
                        loadError = err
                    }
                )
                .ignoresSafeArea()

                if let loadError {
                    VStack(spacing: 14) {
                        Text("Can't reach PC Deck")
                            .font(.headline)
                            .foregroundColor(.white)
                        Text(loadError)
                            .font(.caption)
                            .foregroundColor(.white.opacity(0.75))
                            .multilineTextAlignment(.center)
                            .padding(.horizontal)
                        HStack(spacing: 12) {
                            Button("Retry") {
                                self.loadError = nil
                                reloadToken = UUID()
                            }
                            .buttonStyle(.borderedProminent)
                            .tint(.red)

                            Button("Connection Settings") {
                                syncFields()
                                showSetup = true
                            }
                            .buttonStyle(.bordered)
                            .tint(.white)
                        }
                    }
                    .padding(22)
                    .background(Color(red: 23/255, green: 14/255, blue: 17/255).opacity(0.96))
                    .cornerRadius(16)
                    .overlay(RoundedRectangle(cornerRadius: 16).stroke(Color.red.opacity(0.5), lineWidth: 1))
                    .padding()
                }

                // Subtle bottom-left corner button to open settings or switch PCs
                VStack {
                    Spacer()
                    HStack {
                        Button {
                            syncFields()
                            showSetup = true
                        } label: {
                            Image(systemName: "gearshape.fill")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundColor(.white.opacity(0.55))
                                .padding(9)
                                .background(Color.black.opacity(0.35))
                                .clipShape(Circle())
                        }
                        .padding(.leading, 10)
                        .padding(.bottom, 6)
                        Spacer()
                    }
                }
            } else {
                setupCard
                    .padding(20)
            }
        }
        .onAppear {
            syncFields()
            store.applyDisplaySettings()
        }
        .sheet(isPresented: $showSetup) {
            NavigationView {
                ZStack {
                    Color(red: 10/255, green: 6/255, blue: 7/255).ignoresSafeArea()
                    ScrollView {
                        setupCard
                            .padding(20)
                    }
                }
                .navigationTitle("Phone Deck")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        if store.hasValidURL {
                            Button("Done") { showSetup = false }
                        }
                    }
                }
            }
            .preferredColorScheme(.dark)
        }
        .fullScreenCover(isPresented: $showScanner) {
            QRScannerView { scanned in
                loadError = nil
                store.savedURL = scanned.trimmingCharacters(in: .whitespacesAndNewlines)
                syncFields()
                store.applyDisplaySettings()
                reloadToken = UUID()
                showSetup = false
            }
        }
    }

    private var setupCard: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Connect to PC Deck")
                .font(.title3.bold())
                .foregroundColor(.white)
            Text("Scan the pairing QR code from Phone Deck Config on your PC, or enter the PC IP and token below.")
                .font(.footnote)
                .foregroundColor(.white.opacity(0.7))

            Button {
                showScanner = true
            } label: {
                Label("Scan QR Code", systemImage: "qrcode.viewfinder")
                    .font(.headline)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 12)
            }
            .buttonStyle(.borderedProminent)
            .tint(.red)

            VStack(spacing: 10) {
                TextField("PC IP or Pair URL (e.g. 192.168.1.50)", text: $hostInput)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.URL)
                    .padding(12)
                    .background(Color.black.opacity(0.45))
                    .cornerRadius(10)
                    .foregroundColor(.white)

                TextField("Pairing token", text: $tokenInput)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .padding(12)
                    .background(Color.black.opacity(0.45))
                    .cornerRadius(10)
                    .foregroundColor(.white)
            }

            VStack(alignment: .leading, spacing: 10) {
                Picker("Orientation", selection: Binding(
                    get: { store.orientation },
                    set: { store.orientation = $0 }
                )) {
                    ForEach(DeckOrientation.allCases) { ori in
                        Text(ori.label).tag(ori)
                    }
                }
                .pickerStyle(.segmented)

                Toggle("Keep screen awake", isOn: $store.keepAwake)
                    .tint(.red)
                    .foregroundColor(.white)
                    .onChange(of: store.keepAwake) { _ in store.applyDisplaySettings() }

                Toggle("Hide status bar & home indicator", isOn: $store.hideBars)
                    .tint(.red)
                    .foregroundColor(.white)
            }

            HStack(spacing: 12) {
                Button {
                    let built = store.buildPairURL(hostOrURL: hostInput, token: tokenInput)
                    guard !built.isEmpty else { return }
                    loadError = nil
                    store.savedURL = built
                    store.applyDisplaySettings()
                    reloadToken = UUID()
                    showSetup = false
                } label: {
                    Text("Connect")
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 10)
                }
                .buttonStyle(.borderedProminent)
                .tint(.red)

                if store.hasValidURL {
                    Button("Reload") {
                        loadError = nil
                        reloadToken = UUID()
                        showSetup = false
                    }
                    .buttonStyle(.bordered)
                    .tint(.white)
                }
            }
        }
        .padding(18)
        .background(Color(red: 23/255, green: 14/255, blue: 17/255))
        .cornerRadius(16)
        .overlay(RoundedRectangle(cornerRadius: 16).stroke(Color.white.opacity(0.12), lineWidth: 1))
    }

    private func syncFields() {
        let parsed = store.parsedHostAndToken()
        hostInput = parsed.host
        tokenInput = parsed.token
    }
}
