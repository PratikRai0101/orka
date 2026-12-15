import AppKit
import Foundation
import Security

private let updaterExecutablePath = "Contents/MacOS/orka-updater"

extension Installation {
    var embeddedUpdater: URL { app.appendingPathComponent("Contents/Helpers/Orka Updater.app") }
    var updater: URL { state.appendingPathComponent("Orka Updater.app") }
    var updaterExecutable: URL { updater.appendingPathComponent(updaterExecutablePath) }
    var desktopExecutable: URL { app.appendingPathComponent("Contents/MacOS/\(desktopName)") }

    func provisionUpdater() throws {
        if hasTrustedUpdater() { return }
        let lock = try FileLock(state.appendingPathComponent("updater.lock"), operation: LOCK_EX)
        try withExtendedLifetime(lock) {
            if hasTrustedUpdater() { return }
            try verify(embeddedUpdater, id: recoveryID)
            let stage = state.appendingPathComponent(".updater-\(UUID().uuidString)")
            defer { try? files.removeItem(at: stage) }
            try run("/usr/bin/ditto", [embeddedUpdater.path, stage.path])
            try verify(stage, id: recoveryID)
            if files.fileExists(atPath: updater.path) || (try? files.destinationOfSymbolicLink(atPath: updater.path)) != nil {
                guard renamex_np(stage.path, updater.path, UInt32(RENAME_SWAP)) == 0 else {
                    throw UpdateError("Couldn’t prepare the background updater.")
                }
            } else {
                try files.moveItem(at: stage, to: updater)
            }
        }
    }

    private func hasTrustedUpdater() -> Bool {
        guard (try? updater.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              (try? verify(updater, id: recoveryID)) != nil,
              let info = NSDictionary(contentsOf: updater.appendingPathComponent("Contents/Info.plist")),
              let embeddedInfo = NSDictionary(contentsOf: embeddedUpdater.appendingPathComponent("Contents/Info.plist")),
              let version = info["CFBundleVersion"] as? String,
              let embeddedVersion = embeddedInfo["CFBundleVersion"] as? String else { return false }
        return info["OrkaUpdateFeed"] as? String == feed?.url.absoluteString
            && info["OrkaUpdatePublicKey"] as? String == feed?.key.base64EncodedString()
            && hasCurrentUpdaterBuild(version, embeddedVersion: embeddedVersion)
    }

    func hasCurrentUpdaterBuild(_ version: String, embeddedVersion: String) -> Bool {
        switch compareVersion(version, embeddedVersion) {
        case .orderedAscending:
            return false
        case .orderedDescending:
            return true
        case .orderedSame:
            return files.contentsEqual(atPath: updaterExecutable.path,
                                       andPath: embeddedUpdater.appendingPathComponent(updaterExecutablePath).path)
        }
    }

    func updaterProcess(_ mode: String, arguments: [String] = []) throws -> Process {
        try provisionUpdater()
        let process = Process()
        process.executableURL = updaterExecutable
        process.arguments = [mode, app.path] + arguments
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        return process
    }

    func verifyDesktopCaller(_ pid: pid_t) throws {
        let invalid = UpdateError("Approve this update from the Orka sidebar.")
        var path = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        guard pid > 1, proc_pidpath(pid, &path, UInt32(path.count)) > 0,
              canonicalPath(URL(fileURLWithPath: String(cString: path))) == desktopExecutable.path,
              let requirement = try? signingRequirement(id: desktopID) else { throw invalid }
        var caller: SecCode?
        let attributes = [kSecGuestAttributePid as String: NSNumber(value: pid)] as CFDictionary
        guard SecCodeCopyGuestWithAttributes(nil, attributes, [], &caller) == errSecSuccess, let caller,
              SecCodeCheckValidity(caller, [], requirement) == errSecSuccess else { throw invalid }
    }

    func openDesktop(arguments: [String] = []) throws {
        let forwarded = arguments.isEmpty ? [] : ["--args"] + arguments
        try run("/usr/bin/open", ["-n", "-a", app.path] + forwarded)
    }
}

@MainActor
func prepareApprovedUpdate(_ installation: Installation, version: String, sha256: String,
                           useRolloutSession: Bool) throws -> Never {
    let caller = getppid()
    try installation.verifyDesktopCaller(caller)
    let token = useRolloutSession ? readRolloutToken() : nil
    signal(SIGPIPE, SIG_IGN)
    let application = NSApplication.shared
    application.setActivationPolicy(.prohibited)
    Task {
        do {
            let current = try InstalledBuild(at: installation.app)
            let (_, offer) = try await installation.refreshOffer(current: current, bypassCache: true, token: token)
            guard let release = offer?.release, release.version == version, release.sha256 == sha256 else {
                throw UpdateError("This update changed or is no longer available. Check for updates again.")
            }
            try await installation.prepare(release, replacing: current, token: token, progress: { progress in
                if let data = try? JSONEncoder().encode(progress) {
                    try? FileHandle.standardOutput.write(contentsOf: data + Data("\n".utf8))
                }
            })
            exit(0)
        } catch {
            FileHandle.standardError.write(Data("\(error.localizedDescription)\n".utf8))
            exit(1)
        }
    }
    application.run()
    exit(1)
}

@MainActor
func installApprovedUpdate(_ installation: Installation, version: String, sha256: String, profile: String,
                           useRolloutSession: Bool) throws -> Never {
    let caller = getppid()
    try installation.verifyDesktopCaller(caller)
    let token = useRolloutSession ? readRolloutToken() : nil
    signal(SIGPIPE, SIG_IGN)
    let application = NSApplication.shared
    application.setActivationPolicy(.prohibited)
    Task {
        do {
            let current = try InstalledBuild(at: installation.app)
            let (_, offer) = try await installation.refreshOffer(current: current, bypassCache: true, token: token)
            guard let release = offer?.release, release.version == version, release.sha256 == sha256 else {
                throw UpdateError("This update changed or is no longer available. Review the available update again.")
            }
            try await installation.install(release, replacing: current, token: token, progress: { progress in
                if let data = try? JSONEncoder().encode(progress) {
                    try? FileHandle.standardOutput.write(contentsOf: data + Data("\n".utf8))
                }
            })
            try installation.openDesktop(arguments: ["--profile", profile])
            exit(0)
        } catch {
            if kill(caller, 0) == 0 {
                FileHandle.standardError.write(Data("\(error.localizedDescription)\n".utf8))
            } else {
                application.setActivationPolicy(.accessory)
                application.activate(ignoringOtherApps: true)
                let alert = NSAlert()
                alert.messageText = "Couldn’t finish updating Orka"
                alert.informativeText = error.localizedDescription
                alert.addButton(withTitle: "Open Orka")
                alert.addButton(withTitle: "Later")
                if alert.runModal() == .alertFirstButtonReturn {
                    try? installation.openDesktop(arguments: ["--profile", profile])
                }
            }
            exit(1)
        }
    }
    application.run()
    exit(1)
}

func replaceProcess(with executable: URL, arguments: [String]) throws -> Never {
    let path = executable.path
    var argv = ([path] + arguments).map { strdup($0) }
    argv.append(nil)
    execv(path, &argv)
    for value in argv { free(value) }
    throw UpdateError("Couldn’t start Orka.")
}
