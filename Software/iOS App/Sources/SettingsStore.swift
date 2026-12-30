import Foundation
import SwiftUI
import UIKit

enum DeckOrientation: String, CaseIterable, Identifiable {
    case landscape
    case auto
    case portrait

    var id: String { rawValue }

    var label: String {
        switch self {
        case .landscape: return "Landscape"
        case .auto: return "Auto"
        case .portrait: return "Portrait"
        }
    }

    var mask: UIInterfaceOrientationMask {
        switch self {
        case .landscape: return .landscape
        case .auto: return .allButUpsideDown
        case .portrait: return .portrait
        }
    }
}

final class SettingsStore: ObservableObject {
    @AppStorage("deck_url") var savedURL: String = ""
    @AppStorage("deck_orientation") var orientationRaw: String = DeckOrientation.landscape.rawValue
    @AppStorage("deck_keep_awake") var keepAwake: Bool = true
    @AppStorage("deck_hide_bars") var hideBars: Bool = true

    var orientation: DeckOrientation {
        get { DeckOrientation(rawValue: orientationRaw) ?? .landscape }
        set {
            orientationRaw = newValue.rawValue
            applyDisplaySettings()
            objectWillChange.send()
        }
    }

    var hasValidURL: Bool {
        let trimmed = savedURL.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.hasPrefix("http://") || trimmed.hasPrefix("https://")
    }

    func parsedHostAndToken() -> (host: String, token: String) {
        guard let comps = URLComponents(string: savedURL) else {
            return ("", "")
        }
        let host = comps.host ?? ""
        let token = comps.queryItems?.first(where: { $0.name == "t" })?.value ?? ""
        return (host, token)
    }

    func buildPairURL(hostOrURL: String, token: String) -> String {
        let clean = hostOrURL.trimmingCharacters(in: .whitespacesAndNewlines)
        let tok = token.trimmingCharacters(in: .whitespacesAndNewlines)
        if clean.lowercased().hasPrefix("http://") || clean.lowercased().hasPrefix("https://") {
            return clean
        }
        if clean.isEmpty { return "" }
        let encoded = tok.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? tok
        return "http://\(clean):8765/pair?t=\(encoded)"
    }

    func applyDisplaySettings() {
        UIApplication.shared.isIdleTimerDisabled = keepAwake && hasValidURL
        AppDelegate.orientationLock = orientation.mask
        if #available(iOS 16.0, *) {
            for scene in UIApplication.shared.connectedScenes {
                if let ws = scene as? UIWindowScene {
                    ws.requestGeometryUpdate(.iOS(interfaceOrientations: orientation.mask)) { _ in }
                    ws.windows.first?.rootViewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
                }
            }
        } else {
            let target: UIInterfaceOrientation = orientation == .portrait ? .portrait : .landscapeRight
            UIDevice.current.setValue(target.rawValue, forKey: "orientation")
            UIViewController.attemptRotationToDeviceOrientation()
        }
    }
}
