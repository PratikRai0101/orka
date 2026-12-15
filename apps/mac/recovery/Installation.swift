import AppKit
import Foundation
import Security

let desktopID = "com.relay.portable-workspace"
let recoveryID = "com.relay.portable-workspace.recovery"
let launcherName = "portable-workspace-mac"
let desktopName = "orka-desktop"

struct InstalledBuild: Equatable {
    let version: String
    let dataEpoch: Int

    init(at url: URL) throws {
        let plist = url.appendingPathComponent("Contents/Info.plist")
        guard let metadata = NSDictionary(contentsOf: plist), metadata["CFBundleIdentifier"] as? String == desktopID,
              let version = metadata["CFBundleShortVersionString"] as? String, versionParts(version) != nil,
              let epoch = metadata["OrkaUpdateDataEpoch"] as? Int, epoch > 0 else {
            throw UpdateError("Couldn’t read the installed Orka version.")
        }
        self.version = version
        dataEpoch = epoch
    }
}

struct StagedRelease: Codable, Equatable {
    let version: String
    let sha256: String
    let dataEpoch: Int
}

struct Installation {
    let app: URL
    let state: URL
    let team: String
    let feed: Feed?
    let rollout: Rollout?
    let files = FileManager.default
    let makeSession: () -> URLSession

    init(app: URL, info: [String: Any], supportDirectory: URL? = nil,
         makeSession: @escaping () -> URLSession = networkSession, rollout: Rollout? = nil) throws {
        self.rollout = rollout
        self.makeSession = makeSession
        let parent = canonicalPath(app.deletingLastPathComponent())
        self.app = URL(fileURLWithPath: "\(parent)/\(app.lastPathComponent)", isDirectory: true)
        let support = try supportDirectory ?? FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                                  appropriateFor: nil, create: true)
        state = support.appendingPathComponent("com.orka.updates", isDirectory: true)
            .appendingPathComponent(digest(Data(self.app.path.utf8)), isDirectory: true)
        let configuredTeam = info["OrkaUpdateTeam"] as? String ?? ""
        team = configuredTeam.range(of: "^[A-Z0-9]{10}$", options: .regularExpression) == nil ? "" : configuredTeam
        try files.createDirectory(at: state, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        if let address = info["OrkaUpdateFeed"] as? String, let url = URL(string: address), isHTTPS(url),
           let encoded = info["OrkaUpdatePublicKey"] as? String, let key = Data(base64Encoded: encoded),
           key.count == 32, !team.isEmpty {
            feed = Feed(url: url, key: key, directory: state, makeSession: makeSession)
        } else {
            feed = nil
        }
    }

    var runningLock: URL { state.appendingPathComponent("running.lock") }
    var maintenanceLock: URL { state.appendingPathComponent("maintenance.lock") }
    var previous: URL { state.appendingPathComponent("Previous/Orka.app") }
    var stagedDirectory: URL { state.appendingPathComponent("Staged", isDirectory: true) }
    var staged: URL { stagedDirectory.appendingPathComponent("Orka.app") }
    var stagedMetadata: URL { stagedDirectory.appendingPathComponent("release.json") }

    func stagedCandidate(for release: Release) -> URL? {
        guard (try? stagedDirectory.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              let data = try? Data(contentsOf: stagedMetadata),
              let metadata = try? JSONDecoder().decode(StagedRelease.self, from: data),
              metadata == StagedRelease(version: release.version, sha256: release.sha256, dataEpoch: release.dataEpoch),
              (try? staged.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              (try? InstalledBuild(at: staged)) == InstalledBuild(version: release.version, dataEpoch: release.dataEpoch),
              (try? verify(staged)) != nil else { return nil }
        return staged
    }

    func signingRequirement(id: String) throws -> SecRequirement {
        let rule = "anchor apple generic and identifier \"\(id)\" and certificate leaf[subject.OU] = \"\(team)\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
        var requirement: SecRequirement?
        guard !team.isEmpty, SecRequirementCreateWithString(rule as CFString, [], &requirement) == errSecSuccess,
              let requirement else { throw UpdateError("This build does not have an Orka release signing identity.") }
        return requirement
    }

    func verify(_ url: URL, id: String = desktopID) throws {
        let requirement = try signingRequirement(id: id)
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code,
              SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode), requirement) == errSecSuccess else {
            throw UpdateError("The app does not have a valid Orka Developer ID signature.")
        }
    }

    func restoreCandidate(current: InstalledBuild) -> InstalledBuild? {
        guard let policy = feed?.cached(), let backup = try? InstalledBuild(at: previous),
              backup.version != current.version, backup.dataEpoch == current.dataEpoch,
              policy.allows(backup.version), !CrashRecord.load(self, version: backup.version).repeated,
              (try? verify(previous)) != nil else { return nil }
        return backup
    }

    func refreshOffer(current: InstalledBuild, bypassCache: Bool = false, token: String? = nil) async throws
        -> (Policy, UpdateOffer?) {
        guard let feed else { throw UpdateError("Updates are unavailable for this build.") }
        async let rolloutOffer = try? rollout?.offer(key: feed.key, token: token)
        let policy = try await feed.refresh(bypassCache: bypassCache)
        func eligible(_ offer: UpdateOffer) -> Bool {
            (policy.release.map { compareVersion(offer.release.version, $0.version) == .orderedDescending } ?? true) &&
                feed.candidate(offer.release, policy: policy, current: current) != nil
        }
        if let offer = await rolloutOffer {
            if eligible(offer) { return (policy, offer) }
            if offer.audience == .early, let publicOffer = try? await rollout?.offer(key: feed.key, token: nil),
               eligible(publicOffer) { return (policy, publicOffer) }
        }
        return (policy, feed.candidate(policy, current: current).map { UpdateOffer(release: $0) })
    }

    func prepare(_ release: Release, replacing current: InstalledBuild, token: String? = nil,
                 progress: @escaping (UpdateProgress) -> Void = { _ in }) async throws {
        guard feed != nil else { throw UpdateError("Updates are unavailable for this build.") }
        let transaction = try FileLock(state.appendingPathComponent("installer.lock"), operation: LOCK_EX | LOCK_NB)
        defer { withExtendedLifetime(transaction) {} }
        if stagedCandidate(for: release) != nil { return }
        let fresh = try stateStagingDirectory(prefix: ".staged-")
        defer { try? files.removeItem(at: fresh) }
        _ = try await downloadAndExtract(release, into: fresh, progress: progress)
        let (_, offer) = try await refreshOffer(current: current, bypassCache: true, token: token)
        guard offer?.release == release else {
            throw UpdateError("This update changed or is no longer available. Check for updates again.")
        }
        let metadata = StagedRelease(version: release.version, sha256: release.sha256, dataEpoch: release.dataEpoch)
        try JSONEncoder().encode(metadata).write(to: fresh.appendingPathComponent("release.json"), options: .atomic)
        try publishDirectory(fresh, to: stagedDirectory, errorMessage: "Orka couldn’t save the downloaded update.")
    }

    func install(_ release: Release, replacing current: InstalledBuild, token: String? = nil,
                 progress: @escaping (UpdateProgress) -> Void = { _ in }) async throws {
        guard let feed else { throw UpdateError("Updates are unavailable for this build.") }
        let transaction = try FileLock(state.appendingPathComponent("installer.lock"), operation: LOCK_EX | LOCK_NB)
        defer { withExtendedLifetime(transaction) {} }
        let staging = try stagingDirectory()
        defer { try? files.removeItem(at: staging) }
        let next: URL
        if let ready = stagedCandidate(for: release),
           let copied = try? stagePrepared(ready, into: staging, matching: release, progress: progress) {
            next = copied
        } else {
            next = try await downloadAndExtract(release, into: staging, progress: progress)
        }
        let scope = productScope
        progress(UpdateProgress(phase: "restarting"))
        try await replace(with: next, current: current, keepPrevious: true) {
            let (_, offer) = try await refreshOffer(current: current, bypassCache: true, token: token)
            guard offer?.release == release else {
                throw UpdateError("This update has changed or been withdrawn. Check for updates again.")
            }
        } validateCached: {
            guard let policy = feed.cached(),
                  feed.candidate(release, policy: policy, current: current) == release,
                  policy.release.map({ $0 == release || compareVersion(release.version, $0.version) == .orderedDescending }) ?? true,
                  policy.expires > Int64(Date().timeIntervalSince1970) else {
                throw UpdateError("This update is no longer available. Check for updates again.")
            }
        }
        try? files.removeItem(at: stagedDirectory)
        recordOutcome("desktop_update_installed", version: release.version, scope: scope)
    }

    private func stagePrepared(_ ready: URL, into staging: URL, matching release: Release,
                               progress: @escaping (UpdateProgress) -> Void) throws -> URL {
        progress(UpdateProgress(phase: "verifying"))
        let next = staging.appendingPathComponent("Orka.app")
        do {
            try run("/usr/bin/ditto", [ready.path, next.path])
            try verify(next)
            try run("/usr/sbin/spctl", ["--assess", "--type", "execute", next.path])
            guard try InstalledBuild(at: next) == InstalledBuild(version: release.version, dataEpoch: release.dataEpoch) else {
                throw UpdateError("The downloaded app does not match the approved release.")
            }
            return next
        } catch {
            try? files.removeItem(at: next)
            throw error
        }
    }

    private func downloadAndExtract(_ release: Release, into staging: URL,
                                    progress: @escaping (UpdateProgress) -> Void) async throws -> URL {
        let session = makeSession()
        defer { session.finishTasksAndInvalidate() }
        progress(UpdateProgress(phase: "downloading", downloadedBytes: 0, totalBytes: release.size))
        let download = UpdateDownload(size: release.size, progress: progress)
        let (archive, response) = try await download.download(from: release.url, using: session)
        defer { try? files.removeItem(at: archive) }
        try checkResponse(response)
        progress(UpdateProgress(phase: "verifying"))
        let size = try archive.resourceValues(forKeys: [.fileSizeKey]).fileSize
        guard size == release.size, digest(try Data(contentsOf: archive, options: .mappedIfSafe)) == release.sha256 else {
            throw UpdateError("The downloaded update failed verification.")
        }
        try run("/usr/bin/ditto", ["-x", "-k", archive.path, staging.path])
        let next = staging.appendingPathComponent("Orka.app")
        try verify(next)
        try run("/usr/sbin/spctl", ["--assess", "--type", "execute", next.path])
        guard try InstalledBuild(at: next) == InstalledBuild(version: release.version, dataEpoch: release.dataEpoch) else {
            throw UpdateError("The downloaded app does not match the approved release.")
        }
        return next
    }

    private func recordOutcome(_ event: String, version: String, scope: String?) {
        guard let scope, scope.range(of: "^[a-f0-9]{64}$", options: .regularExpression) != nil else { return }
        let record: [String: Any] = ["event": event, "version": version, "scope": scope, "at": Int(Date().timeIntervalSince1970)]
        try? JSONSerialization.data(withJSONObject: record).write(to: state.appendingPathComponent("product-outcome.json"), options: .atomic)
    }

    private var productScope: String? {
        try? String(contentsOf: state.appendingPathComponent("product-scope"), encoding: .utf8)
    }

    func restore(_ approved: InstalledBuild, replacing current: InstalledBuild) async throws {
        let scope = productScope
        var completed = false
        defer {
            recordOutcome(completed ? "desktop_recovery_completed" : "desktop_recovery_failed",
                          version: completed ? approved.version : current.version, scope: scope)
        }
        let transaction = try FileLock(state.appendingPathComponent("installer.lock"), operation: LOCK_EX | LOCK_NB)
        defer { withExtendedLifetime(transaction) {} }
        if let feed { _ = try? await feed.refresh(bypassCache: true) }
        guard restoreCandidate(current: current) == approved else {
            throw UpdateError("The previous version is no longer safe to restore.")
        }
        let staging = try stagingDirectory()
        defer { try? files.removeItem(at: staging) }
        let next = staging.appendingPathComponent("Orka.app")
        try run("/usr/bin/ditto", [previous.path, next.path])
        try verify(next)
        guard try InstalledBuild(at: next) == approved else {
            throw UpdateError("The previous version has changed. Review the update again.")
        }
        try await replace(with: next, current: current, keepPrevious: false, refreshPolicy: {}) {
            guard restoreCandidate(current: current) == approved else {
                throw UpdateError("The previous version is no longer safe to restore.")
            }
            try Data().write(to: state.appendingPathComponent("skipped-\(current.version)"), options: .atomic)
        }
        completed = true
    }

    private func replace(with next: URL, current: InstalledBuild, keepPrevious: Bool,
                         refreshPolicy: () async throws -> Void, validateCached: () throws -> Void) async throws {
        let maintenance = try FileLock(maintenanceLock, operation: LOCK_EX | LOCK_NB)
        defer { withExtendedLifetime(maintenance) {} }
        try await refreshPolicy()
        await MainActor.run {
            for running in NSRunningApplication.runningApplications(withBundleIdentifier: desktopID)
                where running.processIdentifier != getpid() && running.bundleURL.map(canonicalPath) == app.path {
                _ = running.terminate()
            }
        }
        let deadline = DispatchTime.now() + .seconds(30)
        var locked: FileLock?
        repeat {
            locked = try? FileLock(runningLock, operation: LOCK_EX | LOCK_NB)
            if locked == nil { try await Task.sleep(nanoseconds: 200_000_000) }
        } while locked == nil && DispatchTime.now() < deadline
        guard let locked else { throw UpdateError("Quit Orka and finish any running sync, then try again.") }
        defer { withExtendedLifetime(locked) {} }
        guard try InstalledBuild(at: app) == current,
              try app.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == false else {
            throw UpdateError("The installed app changed during this update. Review the update again.")
        }
        var backup: URL?
        defer { if let backup { try? files.removeItem(at: backup) } }
        if keepPrevious, LaunchHealth.isHealthy(self, version: current.version),
           !CrashRecord.load(self, version: current.version).repeated,
           feed?.cached()?.allows(current.version) == true, (try? verify(app)) != nil {
            backup = try stagePrevious()
        }
        try await refreshPolicy()
        let policyLock = try FileLock(state.appendingPathComponent("policy.lock"), operation: LOCK_SH)
        try withExtendedLifetime(policyLock) {
            try validateCached()
            guard renamex_np(next.path, app.path, UInt32(RENAME_SWAP)) == 0 else {
                throw UpdateError("macOS couldn’t replace Orka. Check that you can write to its Applications folder.")
            }
            if let backup, feed?.cached()?.allows(current.version) == true {
                try? publishPrevious(backup)
            }
        }
    }

    private func stagingDirectory() throws -> URL {
        let parent = app.deletingLastPathComponent()
        let prefix = ".orka-update-\(state.lastPathComponent.prefix(12))-"
        for entry in (try? files.contentsOfDirectory(at: parent, includingPropertiesForKeys: nil)) ?? [] {
            let name = entry.lastPathComponent
            if name.hasPrefix(prefix), UUID(uuidString: String(name.dropFirst(prefix.count))) != nil {
                try? files.removeItem(at: entry)
            }
        }
        let dir = parent.appendingPathComponent("\(prefix)\(UUID().uuidString)")
        do { try files.createDirectory(at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700]) }
        catch { throw UpdateError("Orka needs write access to its Applications folder to install updates.") }
        return dir
    }

    private func stagePrevious() throws -> URL {
        let fresh = state.appendingPathComponent(".previous-\(UUID().uuidString)")
        try files.createDirectory(at: fresh, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        do {
            let copy = fresh.appendingPathComponent("Orka.app")
            try run("/usr/bin/ditto", [app.path, copy.path])
            try verify(copy)
            return fresh
        } catch {
            try? files.removeItem(at: fresh)
            throw error
        }
    }

    private func stateStagingDirectory(prefix: String) throws -> URL {
        for entry in (try? files.contentsOfDirectory(at: state, includingPropertiesForKeys: nil)) ?? [] {
            let name = entry.lastPathComponent
            if name.hasPrefix(prefix), UUID(uuidString: String(name.dropFirst(prefix.count))) != nil {
                try? files.removeItem(at: entry)
            }
        }
        let fresh = state.appendingPathComponent("\(prefix)\(UUID().uuidString)")
        try files.createDirectory(at: fresh, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        return fresh
    }

    private func publishDirectory(_ fresh: URL, to destination: URL, errorMessage: String) throws {
        if files.fileExists(atPath: destination.path) || (try? files.destinationOfSymbolicLink(atPath: destination.path)) != nil {
            guard renamex_np(fresh.path, destination.path, UInt32(RENAME_SWAP)) == 0 else {
                throw UpdateError(errorMessage)
            }
        } else {
            try files.moveItem(at: fresh, to: destination)
        }
    }

    private func publishPrevious(_ fresh: URL) throws {
        try publishDirectory(fresh, to: previous.deletingLastPathComponent(),
                             errorMessage: "Orka couldn’t save a copy of the previous version.")
    }
}

extension InstalledBuild {
    init(version: String, dataEpoch: Int) {
        self.version = version
        self.dataEpoch = dataEpoch
    }
}

func run(_ executable: String, _ arguments: [String]) throws {
    let child = Process()
    child.executableURL = URL(fileURLWithPath: executable)
    child.arguments = arguments
    child.standardOutput = FileHandle.nullDevice
    child.standardError = FileHandle.nullDevice
    try child.run()
    child.waitUntilExit()
    guard child.terminationStatus == 0 else { throw UpdateError("macOS couldn’t prepare the Orka update.") }
}

func canonicalPath(_ url: URL) -> String {
    guard let path = realpath(url.path, nil) else { return url.standardizedFileURL.path }
    defer { free(path) }
    return String(cString: path)
}
