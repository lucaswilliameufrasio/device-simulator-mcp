import Foundation
import XCTest

final class DeviceRunnerUITests: XCTestCase {
    private var issues = [String]()
    private var isServing = false

    override func setUp() {
        super.setUp()
        continueAfterFailure = true
    }

    // XCTest reports failed input as test issues, not as thrown errors. Each one
    // becomes the answer to its command instead of failing the endless test.
    override func record(_ issue: XCTIssue) {
        guard isServing else {
            super.record(issue)
            return
        }
        issues.append(issue.compactDescription)
    }

    private func takeIssues() -> [String] {
        defer {
            issues.removeAll()
        }
        return issues
    }

    // An error that ends the server must still fail the test and reach the log.
    private func serve(_ body: (DeviceRunnerCommandServer) throws -> Void) throws {
        isServing = true
        defer {
            isServing = false
        }
        try body(server())
    }

    private func server() -> DeviceRunnerCommandServer {
        DeviceRunnerCommandServer(port: 39173, takeIssues: { [unowned self] in takeIssues() })
    }

    func testPersistentCommandServer() throws {
        try serve { try $0.run() }
    }

    func testFileCommandServer() throws {
        guard let mailbox = ProcessInfo.processInfo.environment["DEVICE_RUNNER_MAILBOX"],
              !mailbox.isEmpty,
              mailbox.count <= 128,
              mailbox.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "-") }),
              mailbox != ".",
              mailbox != ".." else {
            throw NSError(domain: "DeviceRunner", code: 1)
        }
        try serve { try $0.runFiles(mailbox: mailbox) }
    }
}
