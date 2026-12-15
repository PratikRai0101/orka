import Foundation

for path in CommandLine.arguments.dropFirst() {
    guard let bundle = Bundle(path: path),
          bundle.bundleIdentifier == "com.relay.portable-workspace",
          bundle.object(forInfoDictionaryKey: "CFBundleName") as? String == "Thencee",
          bundle.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String == "Thencee",
          let types = bundle.infoDictionary?["CFBundleURLTypes"] as? [[String: Any]],
          types.contains(where: { ($0["CFBundleURLSchemes"] as? [String])?.contains("orka") == true })
    else { fatalError("Incorrect app identity or name in \(path)") }

    let finderName = FileManager.default.displayName(atPath: path)
    guard ["Thencee", "Thencee.app"].contains(finderName) else {
        fatalError("Finder displays \(finderName) for \(path)")
    }
}
