import XCTest

// sim_smoke.sh owns both URL launches and checks the pages in Nocturne's
// container. This separate runner only interacts with SpringBoard. Asking
// XCTest to launch Nocturne directly can block until the prompt is dismissed.
final class QuickNoteTests: XCTestCase {
    @MainActor
    func testQuickNoteConfirmation() throws {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let folder = try FileManager.default.url(
            for: .documentDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        )
        let done = folder.appendingPathComponent("finished")
        try Data().write(to: folder.appendingPathComponent("ready"), options: .atomic)

        let deadline = Date().addingTimeInterval(180)
        while Date() < deadline {
            if FileManager.default.fileExists(atPath: done.path) {
                return
            }
            let alert = springboard.alerts.firstMatch
            if alert.exists {
                let named = alert.label.contains("Nocturne")
                    || alert.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Nocturne")).firstMatch.exists
                guard named, alert.buttons["Open"].exists else {
                    XCTFail("Unexpected system prompt while opening Quick Note")
                    return
                }
                alert.buttons["Open"].tap()
                let dismissed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: alert)
                wait(for: [dismissed], timeout: 10)
            }
            Thread.sleep(forTimeInterval: 0.3)
        }
        XCTFail("Timed out waiting for the two Quick Note file checks")
    }
}
