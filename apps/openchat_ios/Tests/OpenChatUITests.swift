import UIKit
import XCTest

final class OpenChatUITests: XCTestCase {
    func testSuspendDoesNotMisfileOrResurrectDraft() {
        func saved(_ text: String, _ conversation: String, _ painted: Int) -> String? {
            backgroundDraft(text, displayedRoute: "chat", displayedID: "a", displayedRevision: painted,
                            workerRoute: "chat", workerID: conversation, lastSend: (2, "已发"))
        }
        XCTAssertNil(saved("私聊草稿", "b", 1))
        XCTAssertEqual(saved("已发", "a", 1), "")
        XCTAssertEqual(saved("新内容", "a", 1), "新内容")
        XCTAssertEqual(saved("已发", "a", 3), "已发")
    }
    @MainActor func testColdLaunchRequiresPasscodeOrShowsRealRustPage() {
        let app = XCUIApplication()
        app.launch()
        let locked = app.staticTexts["请先在 iPhone 设置中启用锁屏密码，解锁后重试。"]
        let setup = app.buttons["创建身份"]
        let inbox = app.buttons["tab_messages"]
        let condition = NSPredicate { _, _ in locked.exists || setup.exists || inbox.exists }
        let appears = XCTNSPredicateExpectation(predicate: condition, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [appears], timeout: 20), .completed)
        if locked.exists {
            XCTAssertTrue(app.buttons["重试"].exists)
            XCTAssertFalse(inbox.exists)
            XCTAssertFalse(setup.exists)
        }
    }

    @MainActor func testFreshSimulatorCreatesIdentityAndReopens() throws {
        #if targetEnvironment(simulator)
        let app = XCUIApplication()
        app.launch()
        if app.buttons["创建身份"].waitForExistence(timeout: 6) {
            let nickname = app.textFields["input:display_name"]
            nickname.tap()
            nickname.typeText("OpenChat-QA")
            app.buttons["创建身份"].tap()
        } else {
            if app.buttons["重试"].exists { throw XCTSkip("Simulator did not provide a passcode-backed Keychain; no weaker key is substituted.") }
            let me = app.buttons["tab_me"]
            guard me.waitForExistence(timeout: 10) else { return XCTFail("Neither onboarding nor the passcode gate appeared.") }
            me.tap()
            guard app.staticTexts["昵称：OpenChat-QA"].waitForExistence(timeout: 5) else {
                throw XCTSkip("Leave any existing non-QA identity unchanged.")
            }
        }
        XCTAssertTrue(app.staticTexts["昵称：OpenChat-QA"].waitForExistence(timeout: 15))
        let fingerprint = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "本机安全指纹：")).firstMatch
        let before = fingerprint.label
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["tab_me"].waitForExistence(timeout: 15))
        app.buttons["tab_me"].tap()
        XCTAssertTrue(app.staticTexts["昵称：OpenChat-QA"].waitForExistence(timeout: 10))
        XCTAssertTrue(before.count > "本机安全指纹：".count && before == fingerprint.label, "Local identity changed after relaunch.")
        #else
        throw XCTSkip("This test only creates synthetic identities on a dedicated Simulator.")
        #endif
    }

    @MainActor func testGroupRendererFixture() {
        let chat = ChatViewController { _, _ in }
        let frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        let window = UIWindow(frame: frame)
        window.rootViewController = chat
        window.isHidden = false
        defer { window.isHidden = true }
        var items: [[String: Any]] = []
        for (i, line) in ["周六的散步改到下午三点，好吗？", "三点可以，还是公园北门见。", "收到，我会带上地图。"].enumerated() {
            items.append(["type": "message", "text": line, "mine": i == 1, "avatar_text": ["林", "我", "周"][i],
                          "detail": ["小林", "2/2 台成员设备已收到", "小周"][i], "params": ["message_id": String(i)]])
        }
        items.append(["type": "input", "key": "draft", "multiline": true, "min_lines": 1])
        items.append(["type": "button", "text": "发送", "action": "chat.send"])
        chat.display(["route": "chat", "id": "fixture-only", "title": "周末散步", "items": items])
        chat.view.frame = frame
        window.layoutIfNeeded()
        chat.view.layoutIfNeeded()
        func rows(_ view: UIView) -> [UIView] { [view] + view.subviews.flatMap(rows) }
        guard let scroll = rows(chat.view).compactMap({ $0 as? UIScrollView }).first,
              let bubble = rows(chat.view).first(where: { $0.accessibilityIdentifier == "message:1" }) else {
            return XCTFail("Missing synthetic conversation or bubble")
        }
        XCTAssertTrue(scroll.bounds.intersects(bubble.convert(bubble.bounds, to: scroll)))
        let image = UIGraphicsImageRenderer(bounds: frame).image { chat.view.layer.render(in: $0.cgContext) }
        XCTAssertGreaterThan(image.size.height, 800)
        let attachment = XCTAttachment(image: image)
        attachment.name = "OpenChat-iOS-group-synthetic"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    @MainActor func testRendererKeepsDraftAndMessageAnchorOnPrepend() throws {
        let chat = ChatViewController { _, _ in }
        // The keyboard layout guide needs a window to establish a phone-sized viewport.
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = chat
        window.isHidden = false
        defer { window.isHidden = true }
        func walk(_ node: UIView) -> [UIView] { [node] + node.subviews.flatMap(walk) }
        func show(_ first: Int) {
            var items: [[String: Any]] = [["type": "text", "text": "测试群"],
                ["type": "button", "text": "更早的消息", "action": "chat.more_messages"]]
            for n in first...60 {
                items.append(["type": "message", "text": "消息 \(n)", "mine": false,
                              "message_id": "m\(n)", "params": ["message_id": "m\(n)"]])
            }
            items.append(["type": "input", "key": "draft", "multiline": true])
            chat.display(["route": "chat", "id": "synthetic", "title": "测试群", "items": items])
            window.layoutIfNeeded()
        }
        show(30)
        let rows = walk(chat.view)
        let draft = try XCTUnwrap(rows.compactMap { $0 as? UITextView }.first)
        let scroll = try XCTUnwrap(rows.compactMap { $0 as? UIScrollView }.first { !($0 is UITextView) })
        func row(_ id: Int) throws -> UIView {
            try XCTUnwrap(walk(chat.view).first { $0.accessibilityIdentifier == "message:m\(id)" })
        }
        func viewportY(_ view: UIView) -> CGFloat { view.convert(view.bounds, to: window).minY }
        let latest = try row(60)
        XCTAssertTrue(scroll.bounds.intersects(latest.convert(latest.bounds, to: scroll)))
        scroll.setContentOffset(.zero, animated: false)
        let y = viewportY(try row(30))
        draft.text = "尚未发送"
        draft.selectedRange = NSRange(location: 2, length: 1)
        show(10)
        let after = try XCTUnwrap(walk(chat.view).compactMap { $0 as? UITextView }.first)
        XCTAssertTrue(draft === after)
        XCTAssertEqual(chat.values()["draft"] as? String, "尚未发送")
        XCTAssertEqual(after.selectedRange, NSRange(location: 2, length: 1))
        XCTAssertEqual(viewportY(try row(30)), y, accuracy: 2)
        after.setMarkedText("zhong", selectedRange: NSRange(location: 5, length: 0))
        let composing = try XCTUnwrap(after.markedTextRange)
        XCTAssertEqual(after.text(in: composing), "zhong")
        show(9)
        let restored = try XCTUnwrap(after.markedTextRange)
        XCTAssertEqual(after.text(in: restored), "zhong")
        after.unmarkText()
    }
}
