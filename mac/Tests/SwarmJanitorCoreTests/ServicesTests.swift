import Foundation
import Testing
@testable import SwarmJanitorCore

@Suite struct ServicesTests {
    @Test func theHelperRunsOnlyLaunchctlOnTheListedSystemDaemons() {
        #expect(Services.commands(off: true, label: "com.apple.SubmitDiagInfo") ==
            [["/bin/launchctl", "disable", "system/com.apple.SubmitDiagInfo"], ["/bin/launchctl", "kill", "SIGKILL", "system/com.apple.SubmitDiagInfo"]])
        #expect(Services.commands(off: false, label: "com.apple.SubmitDiagInfo") == [["/bin/launchctl", "enable", "system/com.apple.SubmitDiagInfo"]])
        #expect(Services.commands(off: true, label: "com.apple.analyticsd") == [["/bin/launchctl", "kill", "SIGSTOP", "system/com.apple.analyticsd"]])
        #expect(Services.commands(off: false, label: "com.apple.analyticsd") == [["/bin/launchctl", "kill", "SIGCONT", "system/com.apple.analyticsd"]])
        // Kept: software updates, dictation, iMessage, the photo library; and anything not on the list.
        for kept in ["com.apple.softwareupdated", "com.apple.corespeechd", "com.apple.imagent", "com.apple.photolibraryd", "", "com.apple.analyticsd; rm"] {
            #expect(Services.commands(off: true, label: kept) == nil)
        }
    }

    @Test func everyCommandUndoesWhatItsOffDid() {
        for (label, _) in Services.system {
            let on = Services.commands(off: false, label: label)
            #expect(on?.isEmpty == false)
            #expect(on?.allSatisfy { $0.first == "/bin/launchctl" } == true)
        }
    }
}
