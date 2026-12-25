import Foundation
import Testing
@testable import SwarmJanitorCore

private final class FakePort: HelperPort, @unchecked Sendable {
    var outcome: HelperOutcome
    var sent: [HelperRequest] = []
    init(_ outcome: HelperOutcome) { self.outcome = outcome }
    func send(_ request: HelperRequest) -> HelperOutcome { sent.append(request); return outcome }
}

@Suite struct AppFlagsTests {
    static let requests: [(flag: String, args: [String], request: HelperRequest)] = [
        ("--spotlight-add", ["/tmp/example/code"], .spotlightAdd(["/tmp/example/code"])),
        ("--services-off", ["com.apple.analyticsd"], .servicesOff(["com.apple.analyticsd"])),
        ("--services-on", ["com.apple.analyticsd"], .servicesOn(["com.apple.analyticsd"])),
        ("--fseventsd-restart", [], .fseventsdRestart),
    ]

    @Test func eachFlagPassesItsRequestToTheHelper() {
        for (flag, args, request) in Self.requests {
            #expect(AppFlags.parse([flag] + args) == .request(request))
            let port = FakePort(.done)
            #expect(AppFlags.run(request, via: port) == 0)
            #expect(port.sent == [request])
        }
    }

    @Test func eachFlagExits69WhenTheHelperIsOff() {
        for (_, _, request) in Self.requests { #expect(AppFlags.run(request, via: FakePort(.off)) == 69) }
        #expect(AppFlags.helperOff == 69)
    }

    @Test func aFailedHelperExits1AndNoFlagOpensTheWindow() {
        #expect(AppFlags.run(.fseventsdRestart, via: FakePort(.failed)) == 1)
        #expect(AppFlags.parse([]) == .window)
        #expect(AppFlags.parse(["-psn_0_1234"]) == .window)
    }

    @Test func aRequestNamingNothingAsksTheHelperNothing() {
        let port = FakePort(.off)
        #expect(AppFlags.run(.spotlightAdd([]), via: port) == 0)
        #expect(port.sent.isEmpty)
    }
}

@Suite struct DashboardTests {
    @Test func theWindowReadsMadeUpAnswersWithNoEngine() {
        let reading = Dashboard.read { $0 == "/v1/state" ? Dashboard.madeUpState : nil }
        guard case .state(let s) = reading else { Issue.record("not a state"); return }
        #expect(s.verdict == "cool" && s.disk.low == false)
        #expect(Dashboard.headline(reading) == "Your Mac is cool")
        #expect(Dashboard.lines(reading) == ["31 percent of the disk is free", "Memory pressure: normal", "CPU at 12 percent"])
    }

    @Test func noAnswerAndAnOddAnswerAreNamed() {
        #expect(Dashboard.read { _ in nil } == .engineOff)
        #expect(Dashboard.read { _ in Data("{}".utf8) } == .unreadable)
        #expect(Dashboard.lines(.engineOff).isEmpty)
    }

    @Test func onlyAnOkAnswerHasABody() {
        #expect(UnixSocket.body(of: Data("HTTP/1.0 200 OK\r\n\r\n{\"a\":1}".utf8)) == Data("{\"a\":1}".utf8))
        #expect(UnixSocket.body(of: Data("HTTP/1.0 400 Bad\r\n\r\n{}".utf8)) == nil)
    }
}
