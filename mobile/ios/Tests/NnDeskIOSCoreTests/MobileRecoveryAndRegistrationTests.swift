// @author kongweiguang

import Foundation
import XCTest
@testable import NnDeskIOSCore

/// 移动端注册策略、远端变更门禁与解码恢复快照的跨平台纯逻辑回归测试。
final class MobileRecoveryAndRegistrationTests: XCTestCase {
    func testRegistrationModeNormalizationAndRecoveryCopy() {
        XCTAssertEqual(RegistrationMode.from(" OPEN "), .open)
        XCTAssertEqual(RegistrationMode.from("invite_only"), .invite)
        XCTAssertEqual(RegistrationMode.from("registration_disabled"), .closed)
        XCTAssertEqual(RegistrationMode.from("future-mode"), .unknown)
        XCTAssertTrue(RegistrationPolicy.recoveryMessage(code: RegistrationPolicy.inviteCodeInvalid, detail: "bad").contains("邀请码无效"))
        XCTAssertTrue(RegistrationPolicy.recoveryMessage(code: RegistrationPolicy.registrationClosed, detail: "closed").contains("已关闭注册"))
    }

    @MainActor
    func testRegistrationPolicyIsScopedToTheProbedServerUrl() {
        let store = ConsoleStore(backend: nil)
        store.serverUrlDraft = "https://desk.example.com/"
        store.registrationState = RegistrationPolicyState(
            normalizedUrl: "https://desk.example.com",
            mode: .invite,
            errorCode: RegistrationPolicy.inviteCodeInvalid,
            generation: store.registrationState.generation
        )
        XCTAssertEqual(store.effectiveRegistrationMode, .invite)
        XCTAssertEqual(store.effectiveRegistrationErrorCode, RegistrationPolicy.inviteCodeInvalid)

        store.inviteCodeDraft = "secret"
        store.serverUrlDraft = "https://other.example.com"
        XCTAssertEqual(store.effectiveRegistrationMode, .unknown)
        XCTAssertNil(store.effectiveRegistrationErrorCode)
        XCTAssertTrue(store.inviteCodeDraft.isEmpty)
        XCTAssertEqual(store.registrationState.mode, .unknown)
        XCTAssertNil(store.registrationState.errorCode)

        store.inviteCodeDraft = "keep-for-same-server"
        store.serverUrlDraft = "https://other.example.com/"
        XCTAssertEqual(store.inviteCodeDraft, "keep-for-same-server")
    }

    @MainActor
    func testSupersededProbeCompletionCannotOverwriteCurrentServerPolicy() async {
        let gate = ProbeGate()
        let backend = MockMobileBackend()
        backend.probeHandler = { url in await gate.wait(for: url) }
        let store = ConsoleStore(backend: backend)

        store.serverUrlDraft = "https://old.example.com"
        let oldTask = Task { await store.probeServer() }
        await waitForProbeRequests(gate, 1)
        store.serverUrlDraft = "https://new.example.com"
        let newTask = Task { await store.probeServer() }
        await waitForProbeRequests(gate, 2)

        await gate.resume(url: "https://new.example.com", mode: "open")
        await newTask.value
        await gate.resume(url: "https://old.example.com", mode: "invite")
        await oldTask.value

        XCTAssertEqual(store.registrationState.normalizedUrl, "https://new.example.com")
        XCTAssertEqual(store.registrationState.mode, .open)
        XCTAssertNil(store.registrationState.errorCode)
    }

    @MainActor
    func testOpenRegistrationOmitsInviteWhileLegacyPolicyRetainsIt() async {
        let backend = MockMobileBackend()
        let store = ConsoleStore(backend: backend)
        store.serverUrlDraft = "https://open.example.com"
        store.registrationState = RegistrationPolicyState(
            normalizedUrl: "https://open.example.com",
            mode: .open,
            generation: store.registrationState.generation
        )
        store.usernameDraft = "user"
        store.passwordDraft = "password"
        store.inviteCodeDraft = "must-not-be-sent"
        let openRegistered = await store.registerAccount()
        XCTAssertTrue(openRegistered)
        XCTAssertEqual(backend.registrationInviteCodes.count, 1)
        XCTAssertNil(backend.registrationInviteCodes[0])

        store.serverUrlDraft = "https://legacy.example.com"
        store.registrationState = RegistrationPolicyState(
            normalizedUrl: "https://legacy.example.com",
            mode: .unknown,
            generation: store.registrationState.generation
        )
        store.usernameDraft = "user"
        store.passwordDraft = "password"
        store.inviteCodeDraft = "legacy-code"
        let legacyRegistered = await store.registerAccount()
        XCTAssertTrue(legacyRegistered)
        XCTAssertEqual(backend.registrationInviteCodes.count, 2)
        XCTAssertEqual(backend.registrationInviteCodes[1], "legacy-code")
    }

    @MainActor
    func testAuthInvalidatesInflightProbeAndKeepsRegistrationGeneration() async {
        let gate = ProbeGate()
        let backend = MockMobileBackend()
        backend.probeHandler = { url in await gate.wait(for: url) }
        let store = ConsoleStore(backend: backend)
        store.serverUrlDraft = "https://auth.example.com"
        let probeTask = Task { await store.probeServer() }
        await waitForProbeRequests(gate, 1)

        store.usernameDraft = "user"
        store.passwordDraft = "password"
        let loggedIn = await store.loginAccount()
        XCTAssertTrue(loggedIn)
        let authGeneration = store.registrationState.generation
        XCTAssertEqual(store.registrationState.mode, .unknown)
        XCTAssertFalse(store.isProbingServer)

        await gate.resume(url: "https://auth.example.com", mode: "invite")
        await probeTask.value
        XCTAssertEqual(store.registrationState.generation, authGeneration)
        XCTAssertEqual(store.registrationState.mode, .unknown)
        XCTAssertNil(store.serverProbe)
        XCTAssertFalse(store.isProbingServer)
    }

    @MainActor
    func testProbeInvalidatesInflightAuthAndClearsBusyState() async {
        let gate = LoginGate()
        let backend = MockMobileBackend()
        backend.loginHandler = { url, username, password in
            await gate.wait(url: url, username: username, password: password)
        }
        let store = ConsoleStore(backend: backend)
        store.serverUrlDraft = "https://race.example.com"
        store.usernameDraft = "user"
        store.passwordDraft = "password"
        let authTask = Task { await store.loginAccount() }
        await waitForLoginRequests(gate, 1)
        XCTAssertTrue(store.isAccountBusy)

        let probeTask = Task { await store.probeServer() }
        await probeTask.value
        let probeGeneration = store.registrationState.generation
        XCTAssertFalse(store.isAccountBusy)
        XCTAssertEqual(store.registrationState.mode, .open)

        await gate.resume()
        let staleLoginResult = await authTask.value
        XCTAssertFalse(staleLoginResult)
        XCTAssertEqual(store.registrationState.generation, probeGeneration)
        XCTAssertEqual(store.registrationState.mode, .open)
        XCTAssertFalse(store.account.signedIn)
        XCTAssertFalse(store.isAccountBusy)
    }

    @MainActor
    func testVideoRecoveryRetryIsSingleFlight() async throws {
        let backend = MockMobileBackend()
        let store = RemoteSessionStore(backend: backend)
        let connected = await store.connect(SessionConnectRequest(ticketOrEndpoint: "retry-peer"))
        XCTAssertTrue(connected)
        let client = try XCTUnwrap(backend.lastSessionClient)
        client.retryVideoCompatibilityDelayMs = 80

        let first = Task { await store.retryVideoCompatibility() }
        await waitForRetryCount(client, 1)
        XCTAssertTrue(store.isRetryingVideoRecovery)
        let duplicate = Task { await store.retryVideoCompatibility() }
        await first.value
        await duplicate.value

        XCTAssertEqual(client.retryVideoCompatibilityCallCount, 1)
        XCTAssertFalse(store.isRetryingVideoRecovery)
    }

    func testRemoteMutationGateRequiresFullControlAndNonViewOnlyMode() {
        var snapshot = SessionSnapshot()
        XCTAssertTrue(snapshot.canMutateRemote)
        snapshot.interactionMode = .viewOnly
        XCTAssertFalse(snapshot.canMutateRemote)
        snapshot.interactionMode = .mousePointer
        snapshot.grantedFullControl = false
        XCTAssertFalse(snapshot.canMutateRemote)
    }

    func testVideoRecoverySnapshotFieldsHaveSafeDefaults() {
        let snapshot = SessionSnapshot()
        XCTAssertEqual(snapshot.videoRecoveryStage, 0)
        XCTAssertNil(snapshot.activeDecoderName)
        XCTAssertNil(snapshot.videoStallWarning)
    }
}

private actor ProbeGate {
    private var continuations: [String: CheckedContinuation<ServerProbeSnapshot, Never>] = [:]
    private var requests: [String: Int] = [:]

    var requestCount: Int { requests.values.reduce(0, +) }

    func wait(for url: String) async -> ServerProbeSnapshot {
        requests[url, default: 0] += 1
        return await withCheckedContinuation { continuation in
            continuations[url] = continuation
        }
    }

    func resume(url: String, mode: String) {
        let snapshot = ServerProbeSnapshot(
            latencyMs: 10,
            serverVersion: "test",
            registrationMode: mode,
            relayStatus: "active"
        )
        continuations.removeValue(forKey: url)?.resume(returning: snapshot)
    }
}

private actor LoginGate {
    private var continuation: CheckedContinuation<AccountSnapshot, Never>?
    private var requests = 0
    private var lastURL = ""

    var requestCount: Int { requests }

    func wait(url: String, username: String, password: String) async -> AccountSnapshot {
        requests += 1
        lastURL = url
        return await withCheckedContinuation { continuation in
            self.continuation = continuation
        }
    }

    func resume() {
        continuation?.resume(returning: AccountSnapshot(
            signedIn: true,
            username: "user",
            serverUrl: lastURL,
            syncSummary: "已同步"
        ))
        continuation = nil
    }
}

private func waitForLoginRequests(_ gate: LoginGate, _ expected: Int) async {
    for _ in 0..<200 {
        if await gate.requestCount >= expected { return }
        await Task.yield()
    }
    XCTFail("Timed out waiting for \(expected) login requests")
}

private func waitForRetryCount(_ client: MockRemoteSessionClient, _ expected: Int) async {
    for _ in 0..<200 {
        if client.retryVideoCompatibilityCallCount >= expected { return }
        await Task.yield()
    }
    XCTFail("Timed out waiting for \(expected) video recovery retries")
}

private func waitForProbeRequests(_ gate: ProbeGate, _ expected: Int) async {
    for _ in 0..<200 {
        if await gate.requestCount >= expected { return }
        await Task.yield()
    }
    XCTFail("Timed out waiting for \(expected) probe requests")
}
