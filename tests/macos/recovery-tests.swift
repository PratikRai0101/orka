import CryptoKit
import Foundation
import Security

@main
struct RecoveryTests {
    static func main() async throws {
        let files = FileManager.default
        let scratch = files.temporaryDirectory.appendingPathComponent("orka-recovery-tests-\(UUID().uuidString)")
        try files.createDirectory(at: scratch, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: scratch) }
        try policyTests(scratch)
        try await statusTests(scratch)
        try await rolloutTests(scratch)
        try lockTests(scratch)
        try updaterBuildTests(scratch)
        try launchTests(scratch)
        try await stagingTests(scratch)
        if CommandLine.arguments.count == 3, CommandLine.arguments[1] == "--plugin-app" {
            try await pluginMaintenanceTests(URL(fileURLWithPath: CommandLine.arguments[2]), scratch: scratch)
        } else if CommandLine.arguments.count == 2 {
            try await signedDrill(URL(fileURLWithPath: CommandLine.arguments[1]), scratch: scratch)
        }
        print("macOS recovery checks passed")
    }

    static func policyTests(_ scratch: URL) throws {
        let key = Curve25519.Signing.PrivateKey()
        let url = URL(string: "https://example.invalid/update.zip")!
        let feed = Feed(url: url, key: key.publicKey.rawRepresentation, directory: scratch)
        let now = Int64(Date().timeIntervalSince1970)
        let build = InstalledBuild(version: "0.3.0", dataEpoch: 1)
        let release = Release(version: "0.3.1", notes: "Test", url: url, sha256: String(repeating: "a", count: 64),
                              size: 42, architectures: [hostArchitecture()], minimumMacOS: "12.0.0", dataEpoch: 1)
        let first = Policy(schema: 1, sequence: 1, expires: now + 60, release: release, withdrawn: [], minimumVersion: "0.0.0")
        let withdrawn = Policy(schema: 1, sequence: 2, expires: now + 60, release: release,
                               withdrawn: [release.version], minimumVersion: "0.3.0")
        let expired = Policy(schema: 1, sequence: 3, expires: now - 1, release: release,
                             withdrawn: [], minimumVersion: "0.0.0")
        let undo = Policy(schema: 1, sequence: 3, expires: now + 60, release: release,
                          withdrawn: [], minimumVersion: "0.0.0")
        let original = try signed(first, key)
        try require(feed.candidate(feed.accept(original), current: build) == release, "verified update is offered")
        let oldData = InstalledBuild(version: "0.3.0", dataEpoch: 4)
        let currentData = InstalledBuild(version: "0.3.0", dataEpoch: 5)
        let storageUpdate = Release(version: "0.3.1", notes: "Session storage", url: url, sha256: release.sha256,
                                    size: 42, architectures: [hostArchitecture()], minimumMacOS: "12.0.0", dataEpoch: 5)
        let olderUpdate = Release(version: "0.3.1", notes: "Older data format", url: url, sha256: release.sha256,
                                  size: 42, architectures: [hostArchitecture()], minimumMacOS: "12.0.0", dataEpoch: 4)
        try require(feed.candidate(storageUpdate, policy: first, current: oldData) == storageUpdate, "the session storage data epoch can upgrade epoch 4")
        try require(feed.candidate(olderUpdate, policy: first, current: currentData) == nil, "epoch 5 rejects a lower-epoch build")

        try require(feed.accept(original).sequence == 1, "unchanged signed feed can be refreshed")
        try Data().write(to: scratch.appendingPathComponent("skipped-0.3.1"))
        try require(feed.candidate(first, current: build) == nil, "restored-away version is suppressed locally")
        try require(feed.candidate(feed.accept(signed(withdrawn, key)), current: build) == nil, "withdrawn release is suppressed")
        try require(feed.cached()?.withdrawn == [release.version], "withdrawal is available offline")
        try rejects { _ = try feed.accept(original) }
        try rejects { _ = try feed.accept(signed(expired, key)) }
        try rejects { _ = try feed.accept(signed(undo, key)) }
        try rejects { _ = try feed.accept(signed(first, Curve25519.Signing.PrivateKey())) }
        try require(feed.cached()?.sequence == 2, "rejected feeds leave accepted state intact")
        print("signed policy, expiry, replay, withdrawal, and local skip passed")
    }

    static func lockTests(_ scratch: URL) throws {
        let path = scratch.appendingPathComponent("running.lock")
        var shared: FileLock? = try FileLock(path, operation: LOCK_SH | LOCK_NB)
        try require(shared != nil, "shared runtime lock was acquired")
        try rejects { _ = try FileLock(path, operation: LOCK_EX | LOCK_NB) }
        shared = nil
        let exclusive = try FileLock(path, operation: LOCK_EX | LOCK_NB)
        try withExtendedLifetime(exclusive) {
            try rejects { _ = try FileLock(path, operation: LOCK_SH | LOCK_NB) }
        }
        print("runtime and installer mutual exclusion passed")
    }

    static func updaterBuildTests(_ scratch: URL) throws {
        let files = FileManager.default
        let app = scratch.appendingPathComponent("updater-build/Orka.app")
        let installation = try Installation(app: app, info: [:], supportDirectory: scratch)
        let cached = installation.updaterExecutable
        let bundled = installation.embeddedUpdater.appendingPathComponent("Contents/MacOS/orka-updater")
        for executable in [cached, bundled] {
            try files.createDirectory(at: executable.deletingLastPathComponent(), withIntermediateDirectories: true)
        }
        let currentBuild = Data("current updater".utf8)
        try Data("previous updater".utf8).write(to: cached)
        try currentBuild.write(to: bundled)
        try require(!installation.hasCurrentUpdaterBuild("0.3.15", embeddedVersion: "0.3.15"),
                    "a different updater at the same version must be replaced")
        try require(installation.hasCurrentUpdaterBuild("0.3.16", embeddedVersion: "0.3.15"),
                    "restoring an older app preserves a newer trusted updater")
        try currentBuild.write(to: cached)
        try require(installation.hasCurrentUpdaterBuild("0.3.15", embeddedVersion: "0.3.15"),
                    "matching version and executable can reuse the cached updater")
        try require(!installation.hasCurrentUpdaterBuild("0.3.14", embeddedVersion: "0.3.15"),
                    "an older updater must still be replaced")
        print("same-version updater replacement and recovery compatibility passed")
    }

    static func launchTests(_ scratch: URL) throws {
        for command in ["--orka-claude-worktree-plugin", "--orka-claude-worktree-hook", "--orka-open-session",
                        "--orka-sync", "--orka-version", "--orka-native-test"] {
            try require(Launcher.isHeadless(arguments: [command]),
                        "\(command) keeps standard input and output attached to the desktop process")
            try require(Launcher.isHeadless(arguments: ["--profile", "worktree-qa", command]),
                        "\(command) also runs headless with an explicit profile")
        }
        try require(!Launcher.isHeadless(arguments: ["--profile", "worktree-qa"]),
                    "a profile without a command still launches the desktop window")

        let session = UUID().uuidString
        let gui = try LaunchPreflight(arguments: ["123", session, "0"], parentPID: 123)
        try require(gui.pid == 123 && gui.session == session && !gui.bypass,
                    "GUI preflight identifies the actual desktop process and health session")
        for arguments in [["123", session], ["123", session, "0", "extra"], ["122", session, "0"],
                          ["1", session, "0"], ["invalid", session, "0"], ["123", "invalid", "0"],
                          ["123", session, "true"]] {
            try rejects { _ = try LaunchPreflight(arguments: arguments, parentPID: 123) }
        }
        let headless = try LaunchPreflight(arguments: ["123", "headless", "0"], parentPID: 123)
        let bypass = try LaunchPreflight(arguments: ["123", "headless", "1"], parentPID: 123)
        try require(headless.session == nil && bypass.bypass, "headless and explicit repair launches are recognized")

        let app = scratch.appendingPathComponent("launch/Orka.app")
        let contents = app.appendingPathComponent("Contents")
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        let metadata: [String: Any] = ["CFBundleIdentifier": desktopID, "CFBundleShortVersionString": "0.3.0",
                                       "OrkaUpdateDataEpoch": 1]
        try (metadata as NSDictionary).write(to: contents.appendingPathComponent("Info.plist"))
        let key = Curve25519.Signing.PrivateKey()
        let info: [String: Any] = ["OrkaUpdateTeam": "ABCDEFGHIJ", "OrkaUpdateFeed": "https://example.invalid/macos.json",
                                  "OrkaUpdatePublicKey": key.publicKey.rawRepresentation.base64EncodedString()]
        let installation = try Installation(app: app, info: info, supportDirectory: scratch)
        try require(prepareLaunch(installation, request: headless), "a new installation can start without cached policy")
        _ = CrashRecord.record(installation, version: "0.3.0")
        try require(prepareLaunch(installation, request: headless), "one abnormal exit does not suppress startup")
        _ = CrashRecord.record(installation, version: "0.3.0")
        try require(!prepareLaunch(installation, request: headless), "repeated crashes suppress headless startup")
        try require(prepareLaunch(installation, request: bypass), "an explicit repair launch bypasses crash suppression")
        try FileManager.default.removeItem(at: installation.state.appendingPathComponent("crashes-0.3.0.json"))

        let expires = Int64(Date().timeIntervalSince1970) + 60
        let minimum = Policy(schema: 1, sequence: 1, expires: expires, release: nil, withdrawn: [], minimumVersion: "0.3.1")
        _ = try installation.feed!.accept(signed(minimum, key))
        try require(!prepareLaunch(installation, request: headless), "a verified minimum version suppresses older startup")
        let withdrawn = Policy(schema: 1, sequence: 2, expires: expires - 120, release: nil,
                               withdrawn: ["0.3.0"], minimumVersion: "0.0.0")
        try signed(withdrawn, key).write(to: installation.state.appendingPathComponent("policy.json"))
        try require(!prepareLaunch(installation, request: headless), "cached withdrawal still protects offline startup")
        try require(prepareLaunch(installation, request: bypass), "an explicit repair launch bypasses withdrawal suppression")
        try require(!FileManager.default.fileExists(atPath: installation.state.appendingPathComponent("crashes-0.3.0.json").path),
                    "preflight does not record a crash for a blocked headless launch")
        print("desktop preflight validation, crash suppression, offline policy, and explicit repair launch passed")
    }

    static func stagingTests(_ scratch: URL) async throws {
        let files = FileManager.default
        let app = scratch.appendingPathComponent("staging/Orka.app")
        let contents = app.appendingPathComponent("Contents")
        try files.createDirectory(at: contents, withIntermediateDirectories: true)
        try (["CFBundleIdentifier": desktopID, "CFBundleShortVersionString": "0.3.0",
              "OrkaUpdateDataEpoch": 1] as NSDictionary).write(to: contents.appendingPathComponent("Info.plist"))
        let key = Curve25519.Signing.PrivateKey()
        let info: [String: Any] = ["OrkaUpdateTeam": "ABCDEFGHIJ", "OrkaUpdateFeed": "https://example.invalid/macos.json",
                                  "OrkaUpdatePublicKey": key.publicKey.rawRepresentation.base64EncodedString()]
        let archiveURL = URL(string: "https://example.invalid/Orka-0.3.1.zip")!
        let archiveBody = Data("not-a-real-signed-archive".utf8)
        let release = Release(version: "0.3.1", notes: "Auto stage", url: archiveURL,
                              sha256: String(repeating: "b", count: 64), size: archiveBody.count,
                              architectures: [hostArchitecture()], minimumMacOS: "12.0.0", dataEpoch: 1)
        let installation = try Installation(app: app, info: info, supportDirectory: scratch) {
            let configuration = URLSessionConfiguration.ephemeral
            configuration.protocolClasses = [PolicyProtocol.self]
            return URLSession(configuration: configuration)
        }
        try require(installation.stagedCandidate(for: release) == nil, "unstaged installation has no staged candidate")
        try files.createDirectory(at: installation.staged.appendingPathComponent("Contents"), withIntermediateDirectories: true)
        try (["CFBundleIdentifier": desktopID, "CFBundleShortVersionString": "0.3.1",
              "OrkaUpdateDataEpoch": 1] as NSDictionary).write(to: installation.staged.appendingPathComponent("Contents/Info.plist"))
        let metadata = StagedRelease(version: release.version, sha256: release.sha256, dataEpoch: release.dataEpoch)
        try JSONEncoder().encode(metadata).write(to: installation.stagedMetadata)
        try require(installation.stagedCandidate(for: release) == nil, "unsigned staged bundle is rejected")
        try files.removeItem(at: installation.staged)
        try files.createSymbolicLink(at: installation.staged, withDestinationURL: app)
        try require(installation.stagedCandidate(for: release) == nil, "symlinked staged bundle is rejected")
        try files.removeItem(at: installation.stagedDirectory)

        let expires = Int64(Date().timeIntervalSince1970) + 60
        let policy = Policy(schema: 1, sequence: 1, expires: expires, release: release, withdrawn: [], minimumVersion: "0.0.0")
        PolicyProtocol.response = try signed(policy, key)
        defer { PolicyProtocol.requests = []; PolicyProtocol.response = Data() }
        let offered = await status(for: installation)
        try require(offered.update == release && offered.stagedVersion == nil,
                    "status reports stagedVersion as nil when no verified staged bundle exists")

        let current = try InstalledBuild(at: app)
        let running = try FileLock(installation.runningLock, operation: LOCK_SH | LOCK_NB)
        defer { withExtendedLifetime(running) {} }
        do {
            let held = try FileLock(installation.state.appendingPathComponent("installer.lock"), operation: LOCK_EX | LOCK_NB)
            defer { withExtendedLifetime(held) {} }
            do {
                try await installation.prepare(release, replacing: current)
                throw TestFailure("prepare must fail when installer.lock is held")
            } catch let failure as TestFailure { throw failure } catch {}
        }

        let progress = ProgressLog()
        do {
            try await installation.prepare(release, replacing: current, progress: progress.record)
            throw TestFailure("prepare must reject an archive with a mismatched digest")
        } catch let failure as TestFailure { throw failure } catch {}
        try require(progress.events.contains { $0.phase == "downloading" } &&
                    progress.events.contains { $0.phase == "verifying" } &&
                    !progress.events.contains { $0.phase == "restarting" },
                    "prepare streams download and verification without entering restart")
        try require(!files.fileExists(atPath: installation.stagedDirectory.path),
                    "failed prepare does not leave a staged directory behind")
        print("staged bundle validation, lock handling, and prepare failure behavior passed")
    }

    static func statusTests(_ scratch: URL) async throws {
        let app = scratch.appendingPathComponent("status/Orka.app")
        let contents = app.appendingPathComponent("Contents")
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        let metadata: [String: Any] = ["CFBundleIdentifier": desktopID, "CFBundleShortVersionString": "0.3.0",
                                       "OrkaUpdateDataEpoch": 1]
        try (metadata as NSDictionary).write(to: contents.appendingPathComponent("Info.plist"))
        let key = Curve25519.Signing.PrivateKey()
        let info: [String: Any] = ["OrkaUpdateTeam": "ABCDEFGHIJ", "OrkaUpdateFeed": "https://example.invalid/macos.json?channel=desktop",
                                  "OrkaUpdatePublicKey": key.publicKey.rawRepresentation.base64EncodedString()]
        let installation = try Installation(app: app, info: info, supportDirectory: scratch) {
            let configuration = URLSessionConfiguration.ephemeral
            configuration.protocolClasses = [PolicyProtocol.self]
            return URLSession(configuration: configuration)
        }
        let release = Release(version: "0.3.0", notes: "Installed release notes", url: URL(string: "https://example.invalid/update.zip")!,
                              sha256: String(repeating: "a", count: 64), size: 42, architectures: [hostArchitecture()],
                              minimumMacOS: "12.0.0", dataEpoch: 1)
        let expires = Int64(Date().timeIntervalSince1970) + 60
        let policy = Policy(schema: 1, sequence: 1, expires: expires, release: release, withdrawn: [], minimumVersion: "0.0.0")
        PolicyProtocol.response = try signed(policy, key)
        defer { PolicyProtocol.requests = []; PolicyProtocol.response = Data() }
        let automatic = await status(for: installation)
        try require(automatic.update == nil && automatic.release == release && automatic.message == nil,
                    "a current installation exposes verified release notes without offering an update")
        let automaticQuery = URLComponents(url: PolicyProtocol.requests.last!.url!, resolvingAgainstBaseURL: false)!.queryItems!
        try require(!automaticQuery.contains { $0.name == "orka-check" }, "automatic checks preserve the feed URL")
        let manual = await status(for: installation, bypassCache: true)
        try require(manual.release == release, "a manual check still verifies and exposes release notes")
        let manualQuery = URLComponents(url: PolicyProtocol.requests.last!.url!, resolvingAgainstBaseURL: false)!.queryItems!
        try require(manualQuery.contains { $0.name == "orka-check" && $0.value?.isEmpty == false },
                    "a manual check bypasses cached CDN responses")
        try require(manualQuery.contains { $0.name == "channel" && $0.value == "desktop" },
                    "a manual check preserves configured feed query parameters")
        let withdrawn = Policy(schema: 1, sequence: 2, expires: expires, release: release,
                               withdrawn: [release.version], minimumVersion: "0.0.0")
        PolicyProtocol.response = try signed(withdrawn, key)
        let withdrawnStatus = await status(for: installation)
        try require(withdrawnStatus.release == nil && withdrawnStatus.update == nil,
                    "withdrawn releases are not displayed as current release notes")
        PolicyProtocol.response = Data("invalid signature envelope".utf8)
        let failed = await status(for: installation)
        try require(failed.message != nil && failed.release == nil && failed.update == nil && failed.supported != false,
                    "a failed feed check reports an error instead of a successful current-version result")
        let unsupported = try Installation(app: app, info: [:], supportDirectory: scratch)
        let unavailable = await status(for: unsupported)
        try require(unavailable.supported == false && unavailable.installedVersion == "0.3.0",
                    "unsupported builds remain distinguishable from a failed network check")
        print("manual cache bypass, verified current release notes, withdrawal, and status errors passed")
    }

    static func rolloutTests(_ scratch: URL) async throws {
        let app = scratch.appendingPathComponent("rollout/Orka.app")
        let contents = app.appendingPathComponent("Contents")
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        try (["CFBundleIdentifier": desktopID, "CFBundleShortVersionString": "0.3.0",
              "OrkaUpdateDataEpoch": 1] as NSDictionary).write(to: contents.appendingPathComponent("Info.plist"))
        let key = Curve25519.Signing.PrivateKey()
        let info: [String: Any] = ["OrkaUpdateTeam": "ABCDEFGHIJ", "OrkaUpdateFeed": "https://example.invalid/macos.json",
                                  "OrkaUpdatePublicKey": key.publicKey.rawRepresentation.base64EncodedString()]
        let keyMismatch = Curve25519.Signing.PrivateKey()
        let archive = URL(string: "https://github.com/quaylabshq/orka/releases/download/v0.4.0/Orka-update.zip")!
        let release = Release(version: "0.4.0", notes: "Early access", url: archive, sha256: String(repeating: "a", count: 64),
                              size: 42, architectures: ["arm64", "x86_64"], minimumMacOS: "12.0.0", dataEpoch: 1)
        let stable = Release(version: "0.3.1", notes: "Stable", url: archive, sha256: release.sha256, size: 42,
                             architectures: release.architectures, minimumMacOS: "12.0.0", dataEpoch: 1)
        let signedPolicy = { (sequence: Int, withdrawn: [String]) in
            try signed(Policy(schema: 1, sequence: sequence, expires: Int64(Date().timeIntervalSince1970) + 60,
                              release: stable, withdrawn: withdrawn, minimumVersion: "0.0.0"), key)
        }
        let reply = { (audience: String, signingKey: Curve25519.Signing.PrivateKey, offeredRelease: Release) in
            let payload = try JSONSerialization.data(withJSONObject: [
                "schema": 1, "purpose": "orka-desktop-rollout",
                "release": JSONSerialization.jsonObject(with: JSONEncoder().encode(offeredRelease))
            ])
            let manifest = SignedPolicy(payload: payload, signature: try signingKey.signature(for: payload))
            return try JSONSerialization.data(withJSONObject: [
                "audience": audience, "manifest": JSONSerialization.jsonObject(with: JSONEncoder().encode(manifest))
            ])
        }
        let feedSession = {
            let configuration = URLSessionConfiguration.ephemeral
            configuration.protocolClasses = [PolicyProtocol.self]
            return URLSession(configuration: configuration)
        }
        let approvalSession = {
            let configuration = URLSessionConfiguration.ephemeral
            configuration.protocolClasses = [RolloutProtocol.self]
            return URLSession(configuration: configuration)
        }
        let installation = try Installation(app: app, info: info, supportDirectory: scratch, makeSession: feedSession,
                                            rollout: Rollout(makeSession: approvalSession))
        defer {
            PolicyProtocol.response = Data()
            PolicyProtocol.requests = []
            RolloutProtocol.response = Data()
            RolloutProtocol.request = nil
        }
        PolicyProtocol.response = try signedPolicy(1, [])
        RolloutProtocol.response = try reply("early", key, release)
        var result = await status(for: installation)
        try require(result.update == stable, "an anonymous request never surfaces an early-access release")
        result = await status(for: installation, token: "cloud-account")
        try require(result.update == release && result.updateAudience == .early, "an eligible account sees its signed release")
        try require(RolloutProtocol.request?.value(forHTTPHeaderField: "Authorization") == "Bearer cloud-account",
                    "the rollout request authenticates only to the Cloud endpoint")
        try require(PolicyProtocol.requests.allSatisfy { $0.value(forHTTPHeaderField: "Authorization") == nil },
                    "the signed public feed never receives account credentials")
        RolloutProtocol.response = Data("{\"manifest\":null}".utf8)
        result = await status(for: installation, token: "cloud-account")
        try require(result.update == stable, "a removed or paused offer is not retained")
        RolloutProtocol.response = try reply("public", keyMismatch, release)
        result = await status(for: installation)
        try require(result.update == stable, "a forged approval cannot displace the signed public feed")
        RolloutProtocol.response = try reply("public", key, release)
        result = await status(for: installation)
        try require(result.update == release && result.updateAudience == .public, "an approved public release needs no session")
        let large = Release(version: release.version, notes: String(repeating: "\u{01}", count: 2400), url: archive,
                            sha256: release.sha256, size: release.size, architectures: release.architectures,
                            minimumMacOS: release.minimumMacOS, dataEpoch: release.dataEpoch)
        RolloutProtocol.response = try reply("public", key, large)
        try require(RolloutProtocol.response.count > 16_384, "JSON base64 expands the signed notes")
        result = await status(for: installation)
        try require(result.update == large, "the API envelope limit accommodates escaped notes")
        let incompatible = Release(version: "0.5.0", notes: "Needs a newer macOS", url: archive, sha256: release.sha256,
                                   size: release.size, architectures: release.architectures, minimumMacOS: "999.0.0", dataEpoch: 1)
        RolloutProtocol.authenticatedResponse = try reply("early", key, incompatible)
        result = await status(for: installation, token: "cloud-account")
        try require(result.update == large, "an incompatible preview preserves the compatible public approval")
        RolloutProtocol.authenticatedResponse = nil
        PolicyProtocol.response = try signedPolicy(2, [release.version])
        result = await status(for: installation, token: "cloud-account")
        try require(result.update == stable, "the signed global withdrawal overrides a rollout approval")
        print("rollout audience, credential isolation, tampered manifests, fallback, and withdrawal passed")
    }

    static func pluginMaintenanceTests(_ source: URL, scratch: URL) async throws {
        let app = scratch.appendingPathComponent("Orka.app")
        try run("/usr/bin/ditto", [source.path, app.path])
        let installation = try Installation(app: app, info: Bundle(url: app)!.infoDictionary!)
        defer { try? FileManager.default.removeItem(at: installation.state) }
        for command in [
            ["--orka-install-update", "0.0.0", String(repeating: "0", count: 64), "default"],
            ["--orka-prepare-update", "0.0.0", String(repeating: "0", count: 64)],
        ] {
            let unapproved = Process()
            unapproved.executableURL = installation.desktopExecutable
            unapproved.arguments = command
            let approvalError = Pipe()
            unapproved.standardInput = FileHandle.nullDevice
            unapproved.standardOutput = FileHandle.nullDevice
            unapproved.standardError = approvalError
            try unapproved.run()
            let message = String(decoding: approvalError.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            unapproved.waitUntilExit()
            try require(unapproved.terminationStatus == 1 && message == "Approve this update from the Orka sidebar.",
                        "an external native invocation cannot become a trusted updater parent")
        }
        let plugin = Process()
        plugin.executableURL = app.appendingPathComponent("Contents/MacOS/\(launcherName)")
        plugin.arguments = ["--orka-plugin"]
        let input = Pipe()
        let output = Pipe()
        plugin.standardInput = input
        plugin.standardOutput = output
        plugin.standardError = FileHandle.nullDevice
        try plugin.run()
        defer { if plugin.isRunning { plugin.terminate(); plugin.waitUntilExit() } }
        try input.fileHandleForWriting.write(contentsOf: Data("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n".utf8))
        let response = output.fileHandleForReading.availableData
        let reply = try JSONSerialization.jsonObject(with: response) as? [String: Any]
        try require(reply?["id"] as? Int == 1, "plugin serves requests before maintenance")
        try rejects { _ = try FileLock(installation.runningLock, operation: LOCK_EX | LOCK_NB) }
        let maintenance = try FileLock(installation.maintenanceLock, operation: LOCK_EX | LOCK_NB)
        defer { withExtendedLifetime(maintenance) {} }
        for _ in 0..<20 {
            if !plugin.isRunning { break }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        try require(!plugin.isRunning, "an idle plugin must exit for installation instead of holding the runtime lock")
        try require(plugin.terminationStatus == 0, "plugin exits cleanly for maintenance")
        let exclusive = try FileLock(installation.runningLock, operation: LOCK_EX | LOCK_NB)
        withExtendedLifetime(exclusive) {}
        print("real plugin requests, idle maintenance exit, and runtime lock release passed")
    }

    static func signedDrill(_ work: URL, scratch: URL) async throws {
        let files = FileManager.default
        let copy = scratch.appendingPathComponent("installation")
        try run("/usr/bin/ditto", [work.appendingPathComponent("installation/Orka.app").path, copy.appendingPathComponent("Orka.app").path])
        let app = copy.appendingPathComponent("Orka.app")
        var info = Bundle(url: app)!.infoDictionary!
        if let trust = NSDictionary(contentsOf: work.appendingPathComponent("trust.plist")) {
            info["OrkaUpdateFeed"] = trust["OrkaUpdateFeed"]
            info["OrkaUpdatePublicKey"] = trust["OrkaUpdatePublicKey"]
        }
        let root = try Data(contentsOf: work.appendingPathComponent("tls.der"))
        let installation = try Installation(app: app, info: info, supportDirectory: scratch.appendingPathComponent("isolated-support")) {
            let config = URLSessionConfiguration.ephemeral
            config.timeoutIntervalForRequest = 2
            config.timeoutIntervalForResource = 10
            return URLSession(configuration: config, delegate: TestTLS(root: root), delegateQueue: nil)
        }
        let feed = installation.feed!
        let current = try InstalledBuild(at: app)
        let release = try await feed.refresh().release!
        try installation.verify(app)
        try installation.verify(installation.embeddedUpdater, id: recoveryID)
        try installation.provisionUpdater()
        try installation.verify(installation.updater, id: recoveryID)
        try require(helperVersion(installation.updater) == helperVersion(installation.embeddedUpdater),
                    "newer embedded helper replaces the older installed helper")
        try require(installation.updater != installation.embeddedUpdater, "the updater is installed outside the replaced bundle")
        try require(Bundle(url: installation.updater)?.object(forInfoDictionaryKey: "LSUIElement") as? Bool == true,
                    "the provisioned updater is a background app")
        try rejects { try installation.verifyDesktopCaller(getpid()) }
        let held = work.appendingPathComponent("downloads/revoke-after-download")
        let marker = scratch.appendingPathComponent("sqlite-and-outbox-sentinel")
        try Data("local workspace data".utf8).write(to: marker)
        try Data().write(to: installation.state.appendingPathComponent("healthy-\(current.version)"))
        try Data().write(to: work.appendingPathComponent("downloads/corrupt-download"))
        do {
            try await installation.install(release, replacing: current)
            throw TestFailure("tampered archive must be rejected")
        } catch let failure as TestFailure { throw failure }
        catch { print("tampered archive refused: \(error.localizedDescription)") }
        try require(InstalledBuild(at: app) == current, "tampered update must leave the installed app in place")
        try Data().write(to: held)
        do {
            try await installation.install(release, replacing: current)
            throw TestFailure("withdrawing during download must stop installation")
        } catch let failure as TestFailure { throw failure }
        catch { print("mid-download withdrawal refused: \(error.localizedDescription)") }
        try require(InstalledBuild(at: app) == current, "refused update must leave the installed app in place")
        try require(feed.cached()?.withdrawn.contains(release.version) == true, "withdrawal was observed before replacement")
        let hotfix = work.appendingPathComponent("downloads/hotfix.json")
        let manifest = work.appendingPathComponent("downloads/macos.json")
        try files.removeItem(at: manifest)
        try files.moveItem(at: hotfix, to: manifest)
        let approved = try await feed.refresh().release!
        let prepareProgress = ProgressLog()
        try await installation.prepare(approved, replacing: current, progress: prepareProgress.record)
        let prepareEvents = prepareProgress.events
        try require(prepareEvents.first?.phase == "downloading", "prepare begins with download before verification")
        try require(prepareEvents.contains { $0.phase == "downloading" && ($0.downloadedBytes ?? 0) > 0 },
                    "real HTTPS prepare download emits byte progress")
        try require(prepareEvents.last?.phase == "verifying", "prepare ends after verification without restarting")
        let stagedStatus = await status(for: installation)
        try require(stagedStatus.stagedVersion == approved.version, "status reports stagedVersion for a verified staged update")
        let progress = ProgressLog()
        try await installation.install(approved, replacing: current, progress: progress.record)
        let events = progress.events
        try require(!events.contains { $0.phase == "downloading" }, "install reuses the verified staged bundle without re-downloading")
        try require(events.contains { $0.phase == "verifying" } && events.last?.phase == "restarting",
                    "verification and restart progress run when installing a staged update")
        try require(!files.fileExists(atPath: installation.stagedDirectory.path),
                    "staged update directory is removed after installation")
        let installed = try InstalledBuild(at: app)
        try require(installed.version == approved.version, "hotfix replaced Orka at the same path")
        try installation.provisionUpdater()
        try installation.verify(installation.updater, id: recoveryID)
        try require(helperVersion(installation.updater) == helperVersion(installation.embeddedUpdater),
                    "hotfix provisions the newer embedded helper")
        try require(installation.restoreCandidate(current: installed) == current, "verified original remains available")
        try files.removeItem(at: manifest)
        try await installation.restore(current, replacing: installed)
        try require(InstalledBuild(at: app) == current, "offline restore returned to the known-good version")
        try require(String(contentsOf: marker, encoding: .utf8) == "local workspace data", "restore preserved files outside app bundle")
        print("Developer ID signatures, independent helper, verified HTTPS download, hotfix, and offline restore passed")
    }

    static func signed(_ policy: Policy, _ key: Curve25519.Signing.PrivateKey) throws -> Data {
        let payload = try JSONEncoder().encode(policy)
        return try JSONEncoder().encode(SignedPolicy(payload: payload, signature: key.signature(for: payload)))
    }

    static func helperVersion(_ app: URL) -> String? {
        NSDictionary(contentsOf: app.appendingPathComponent("Contents/Info.plist"))?["CFBundleVersion"] as? String
    }

    static func require(_ predicate: @autoclosure () throws -> Bool, _ message: String) throws {
        if try !predicate() { throw TestFailure(message) }
    }

    static func rejects(_ block: () throws -> Void) throws {
        do { try block() }
        catch { return }
        throw TestFailure("operation unexpectedly succeeded")
    }
}

final class PolicyProtocol: URLProtocol {
    static var response = Data()
    static var requests: [URLRequest] = []

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        Self.requests.append(request)
        let response = HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: nil, headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Self.response)
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

final class RolloutProtocol: URLProtocol {
    static var response = Data()
    static var request: URLRequest?
    static var authenticatedResponse: Data?

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        Self.request = request
        let http = HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: nil, headerFields: nil)!
        client?.urlProtocol(self, didReceive: http, cacheStoragePolicy: .notAllowed)
        let body = request.value(forHTTPHeaderField: "Authorization") == nil ? Self.response : Self.authenticatedResponse ?? Self.response
        client?.urlProtocol(self, didLoad: body)
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

struct TestFailure: LocalizedError {
    let errorDescription: String?
    init(_ detail: String) { errorDescription = detail }
}

final class ProgressLog {
    private let lock = NSLock()
    private var values: [UpdateProgress] = []

    func record(_ progress: UpdateProgress) {
        lock.lock()
        defer { lock.unlock() }
        values.append(progress)
    }

    var events: [UpdateProgress] {
        lock.lock()
        defer { lock.unlock() }
        return values
    }
}

final class TestTLS: NSObject, URLSessionTaskDelegate {
    let root: Data
    init(root: Data) { self.root = root }

    func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        verify(challenge, completionHandler: completionHandler)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        verify(challenge, completionHandler: completionHandler)
    }

    private func verify(_ challenge: URLAuthenticationChallenge,
                        completionHandler: (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        if let trust = challenge.protectionSpace.serverTrust, let certificate = SecCertificateCreateWithData(nil, root as CFData) {
            SecTrustSetAnchorCertificates(trust, [certificate] as CFArray)
            SecTrustSetAnchorCertificatesOnly(trust, true)
            var error: CFError?
            if SecTrustEvaluateWithError(trust, &error) {
                completionHandler(.useCredential, URLCredential(trust: trust))
                return
            }
            FileHandle.standardError.write(Data("Loopback trust evaluation: \(String(describing: error))\n".utf8))
        }
        completionHandler(.cancelAuthenticationChallenge, nil)
    }
}
