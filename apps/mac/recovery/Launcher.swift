import AppKit
import Foundation

#if !ORKA_RECOVERY_TESTS
@main
#endif
struct Launcher {
    @MainActor
    static func main() {
        let bundle = Bundle.main
        var arguments = Array(CommandLine.arguments.dropFirst())
        let helper = bundle.bundleIdentifier == recoveryID
        do {
            let app: URL
            if helper {
                guard arguments.count >= 2, ["--orka-recover", "--orka-update-watch", "--orka-install-update", "--orka-prepare-update"].contains(arguments[0]),
                      arguments[1].hasPrefix("/") else { exit(1) }
                app = URL(fileURLWithPath: arguments.remove(at: 1), isDirectory: true)
            } else {
                app = bundle.bundleURL
            }
            let installation = try Installation(app: app, info: bundle.infoDictionary ?? [:], rollout: Rollout())
            if helper && canonicalPath(bundle.bundleURL) != canonicalPath(installation.updater) { exit(1) }
            switch arguments.first {
            case "--orka-launch-preflight" where !helper:
                let request = try LaunchPreflight(arguments: Array(arguments.dropFirst()), parentPID: getppid())
                exit(try prepareLaunch(installation, request: request) ? 0 : 2)
            case "--orka-update-status" where !helper:
                Task {
                    let token = arguments.contains("--rollout-session") ? readRolloutToken() : nil
                    let status = await status(for: installation, bypassCache: arguments.contains("--fresh"), token: token)
                    if let data = try? JSONEncoder().encode(status) { FileHandle.standardOutput.write(data) }
                    exit(0)
                }
                dispatchMain()
            case "--orka-prepare-update" where arguments.count == 3 ||
                (arguments.count == 4 && arguments.last == "--rollout-session"):
                if !helper {
                    try installation.provisionUpdater()
                    try replaceProcess(with: installation.updaterExecutable, arguments: [arguments[0], app.path] + arguments.dropFirst())
                }
                try prepareApprovedUpdate(installation, version: arguments[1], sha256: arguments[2],
                                          useRolloutSession: arguments.count == 4)
            case "--orka-install-update" where arguments.count == 4 ||
                (arguments.count == 5 && arguments.last == "--rollout-session"):
                if !helper {
                    try installation.provisionUpdater()
                    try replaceProcess(with: installation.updaterExecutable, arguments: [arguments[0], app.path] + arguments.dropFirst())
                }
                try installApprovedUpdate(installation, version: arguments[1], sha256: arguments[2], profile: arguments[3],
                                          useRolloutSession: arguments.count == 5)
            case "--orka-recover" where helper, "--orka-builtin-recovery" where !helper:
                let lock = try FileLock(installation.state.appendingPathComponent("recovery-window.lock"), operation: LOCK_EX | LOCK_NB)
                let delegate = RecoveryWindow(installation: installation)
                let application = NSApplication.shared
                application.delegate = delegate
                application.setActivationPolicy(.accessory)
                withExtendedLifetime((delegate, lock)) { application.run() }
            case "--orka-update-watch" where arguments.count == 4:
                guard let pid = pid_t(arguments[1]), pid > 1,
                      versionParts(arguments[2]) != nil, UUID(uuidString: arguments[3]) != nil else { exit(1) }
                LaunchHealth(installation: installation, session: arguments[3], version: arguments[2]).watch(pid: pid)
            default:
                guard !helper else { exit(1) }
                try launch(installation, arguments: arguments)
            }
        } catch {
            FileHandle.standardError.write(Data("\(error.localizedDescription)\n".utf8))
            exit(1)
        }
    }

    static func isHeadless(arguments: [String]) -> Bool {
        let command = arguments.dropFirst(arguments.first == "--profile" ? 2 : 0).first
        return [
            "--orka-agent", "--orka-plugin", "--orka-open-session", "--orka-sync", "--orka-version",
            "--orka-doctor", "--orka-hook", "--orka-claude-worktree-hook", "--orka-claude-worktree-plugin",
            "--orka-context", "--orka-native-test", "--orka-test", "--orka-clean-session-blobs",
        ].contains(command ?? "")
    }

    private static func launch(_ installation: Installation, arguments: [String]) throws {
        if isHeadless(arguments: arguments) {
            try replaceProcess(with: installation.desktopExecutable, arguments: arguments)
        }
        try installation.openDesktop(arguments: arguments)
    }
}

struct LaunchPreflight {
    let pid: pid_t
    let session: String?
    let bypass: Bool

    init(arguments: [String], parentPID: pid_t) throws {
        guard arguments.count == 3, let pid = pid_t(arguments[0]), pid > 1, pid == parentPID,
              arguments[1] == "headless" || (arguments[1].count == 36 && UUID(uuidString: arguments[1]) != nil),
              ["0", "1"].contains(arguments[2]) else {
            throw UpdateError("Invalid Orka launch preflight.")
        }
        self.pid = pid
        session = arguments[1] == "headless" ? nil : arguments[1]
        bypass = arguments[2] == "1"
    }
}

func prepareLaunch(_ installation: Installation, request: LaunchPreflight) throws -> Bool {
    let current = try InstalledBuild(at: installation.app)
    let withdrawn = installation.feed?.cached()?.allows(current.version) == false
    if !request.bypass && (withdrawn || CrashRecord.load(installation, version: current.version).repeated) {
        if request.session != nil { try openRecovery(installation) }
        return false
    }
    if let session = request.session {
        let arguments = [String(request.pid), current.version, session]
        do {
            try installation.updaterProcess("--orka-update-watch", arguments: arguments).run()
        } catch {
            let watcher = Process()
            watcher.executableURL = installation.app.appendingPathComponent("Contents/MacOS/\(launcherName)")
            watcher.arguments = ["--orka-update-watch"] + arguments
            watcher.standardInput = FileHandle.nullDevice
            watcher.standardOutput = FileHandle.nullDevice
            watcher.standardError = FileHandle.nullDevice
            try watcher.run()
        }
    }
    return true
}

struct UpdateStatus: Encodable {
    let installedVersion: String
    var update: Release?
    var updateAudience: RolloutAudience?
    var stagedVersion: String?
    var release: Release?
    var message: String?
    var supported: Bool?
}

func status(for installation: Installation, bypassCache: Bool = false, token: String? = nil) async -> UpdateStatus {
    guard let current = try? InstalledBuild(at: installation.app) else {
        return UpdateStatus(installedVersion: "Unknown", message: "Orka Recovery couldn’t read the installed version.")
    }
    guard installation.feed != nil else {
        return UpdateStatus(installedVersion: current.version, message: "Updates are unavailable for this build.", supported: false)
    }
    do {
        let (policy, offer) = try await installation.refreshOffer(current: current, bypassCache: bypassCache, token: token)
        let release = policy.release.flatMap { release in
            release.version == current.version && policy.allows(release.version) ? release : nil
        }
        let stagedVersion = offer.flatMap { installation.stagedCandidate(for: $0.release) != nil ? $0.release.version : nil }
        return UpdateStatus(installedVersion: current.version, update: offer?.release, updateAudience: offer?.audience,
                            stagedVersion: stagedVersion, release: release)
    } catch {
        return UpdateStatus(installedVersion: current.version, message: "Couldn’t verify the update feed. Try again when you’re online.")
    }
}

func openRecovery(_ installation: Installation) throws {
    do {
        try installation.updaterProcess("--orka-recover").run()
    } catch {
        try installation.openDesktop(arguments: ["--orka-builtin-recovery"])
    }
}

@MainActor
final class RecoveryWindow: NSObject, NSApplicationDelegate {
    let installation: Installation
    private var progress: NSWindow?

    init(installation: Installation) {
        self.installation = installation
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApplication.shared.activate(ignoringOtherApps: true)
        showProgress("Checking for Orka updates…")
        Task { await review() }
    }

    private func showProgress(_ title: String) {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 135), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.title = "Update Orka"
        let label = NSTextField(labelWithString: title)
        let indicator = NSProgressIndicator()
        indicator.isIndeterminate = true
        indicator.startAnimation(nil)
        let stack = NSStackView(views: [label, indicator])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 14
        stack.translatesAutoresizingMaskIntoConstraints = false
        if let content = window.contentView {
            content.addSubview(stack)
            NSLayoutConstraint.activate([
                stack.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 24),
                stack.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
                stack.centerYAnchor.constraint(equalTo: content.centerYAnchor),
                indicator.widthAnchor.constraint(equalTo: stack.widthAnchor),
            ])
        }
        window.center()
        window.makeKeyAndOrderFront(nil)
        progress = window
    }

    private func review() async {
        let update = await status(for: installation)
        progress?.orderOut(nil)
        do {
            let current = try InstalledBuild(at: installation.app)
            let previous = installation.restoreCandidate(current: current)
            let alert = NSAlert()
            alert.messageText = "Orka couldn’t keep running"
            var detail = "Installed version: \(current.version)."
            if let release = update.update {
                detail += "\n\nOrka \(release.version) is available."
            }
            if let previous { detail += "\n\nYou can restore Orka \(previous.version) from this Mac." }
            if let message = update.message { detail += "\n\n\(message)" }
            else if update.update == nil { detail += "\n\nNo compatible update is available." }
            alert.informativeText = detail
            var choices: [() async throws -> Void] = []
            if let release = update.update {
                alert.addButton(withTitle: "Install fix \(release.version)")
                choices.append {
                    self.showProgress("Installing Orka \(release.version)…")
                    try await self.installation.install(release, replacing: current)
                    self.openOrka()
                }
            }
            if let previous {
                alert.addButton(withTitle: "Restore \(previous.version)")
                choices.append {
                    self.showProgress("Restoring Orka \(previous.version)…")
                    try await self.installation.restore(previous, replacing: current)
                    self.openOrka()
                }
            }
            alert.addButton(withTitle: "Try Opening Orka")
            choices.append { self.openOrka(bypass: true) }
            let cancel = alert.addButton(withTitle: "Later")
            cancel.keyEquivalent = "\u{1b}"
            let choice = alert.runModal().rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
            if choices.indices.contains(choice) { try await choices[choice]() }
        } catch {
            progress?.orderOut(nil)
            message("Couldn’t update Orka", error.localizedDescription)
        }
        exit(0)
    }

    private func openOrka(bypass: Bool = false) {
        try? installation.openDesktop(arguments: bypass ? ["--orka-try-launch"] : [])
    }
}

func message(_ title: String, _ detail: String) {
    let alert = NSAlert()
    alert.messageText = title
    alert.informativeText = detail
    alert.runModal()
}
