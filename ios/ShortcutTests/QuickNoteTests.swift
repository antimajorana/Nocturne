import XCTest

// Run against the installed simulator bundle. The independent runner must
// neither reinstall Nocturne nor replace the library made by sim_smoke.sh.
final class QuickNoteTests: XCTestCase {
    @MainActor
    func testWarmLaunch() throws {
        let app = XCUIApplication(bundleIdentifier: "io.github.antimajorana.nocturne")
        XCTAssertNotEqual(app.state, .notRunning, "The Inbox smoke session must still be running")
        app.activate()
        try openQuickNote(in: app)
    }

    @MainActor
    func testColdLaunch() throws {
        let app = XCUIApplication(bundleIdentifier: "io.github.antimajorana.nocturne")
        if app.state != .notRunning {
            app.terminate()
        }
        XCTAssertTrue(app.wait(for: .notRunning, timeout: 10))
        try openQuickNote(in: app)
    }

    @MainActor
    private func openQuickNote(in app: XCUIApplication) throws {
        let url = try XCTUnwrap(URL(string: "nocturne://quick-note"))
        app.open(url)

        // On first use, iPadOS can ask SpringBoard to confirm the destination.
        // Leave unrelated alerts untouched, including any privacy prompts.
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let alert = springboard.alerts.firstMatch
        if alert.waitForExistence(timeout: 5) {
            let named = alert.label.contains("Nocturne")
                || alert.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Nocturne")).firstMatch.exists
            guard named, alert.buttons["Open"].exists else {
                XCTFail("Unexpected system prompt while opening Quick Note")
                return
            }
            alert.buttons["Open"].tap()
        }
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 25))
    }
}
