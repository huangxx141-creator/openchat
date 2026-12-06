import UIKit
import UniformTypeIdentifiers
import ObjectiveC

/// UIKit shell for the Rust mobile presentation contract.
///
/// The controller deliberately owns no domain state. It renders the JSON view
/// returned by `weiyi-ffi`, and sends user intent back through `onEvent`.
public final class ChatViewController: UIViewController {
    public var onScan: ((@escaping (String) -> Void) -> Void)?
    public var onNotifications: (() -> Void)?
    public var qrImage: ((String) -> UIImage?)?

    private let onEvent: (String, [String: Any]) -> Void
    private let rootStack = UIStackView()
    private let headerStack = UIStackView()
    private let headerTopStack = UIStackView()
    private let backButton = UIButton(type: .system)
    private let titleLabel = UILabel()
    private let noticeLabel = UILabel()
    private let scrollView = UIScrollView()
    private let bodyStack = UIStackView()
    private let composerStack = UIStackView()
    private let tabStack = UIStackView()
    private var tabButtons: [String: UIButton] = [:]
    private var inputFields: [String: UIView] = [:]
    private var checkFields: [String: UISwitch] = [:]

    private var route = ""
    private var pageID = ""
    private var isRoot = false
    private var renderedItems: [[String: Any]] = []
    private var dateFormatter: DateFormatter?
    private var timeFormatter: DateFormatter?

    public init(onEvent: @escaping (String, [String: Any]) -> Void) {
        self.onEvent = onEvent
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    public override func loadView() {
        view = UIView()
        view.backgroundColor = .systemBackground
        view.tintColor = UIColor { $0.userInterfaceStyle == .dark
            ? UIColor(red: 0.46, green: 0.85, blue: 0.77, alpha: 1)
            : UIColor(red: 0.09, green: 0.40, blue: 0.37, alpha: 1) }
        buildShell()
    }

    private func buildShell() {
        rootStack.axis = .vertical
        rootStack.spacing = 0
        rootStack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(rootStack)
        NSLayoutConstraint.activate([
            rootStack.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            rootStack.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
            rootStack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            rootStack.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor)
        ])

        headerStack.axis = .vertical
        headerStack.spacing = 3
        headerStack.isLayoutMarginsRelativeArrangement = true
        headerStack.layoutMargins = UIEdgeInsets(top: 16, left: 20, bottom: 10, right: 20)
        titleLabel.font = .preferredFont(forTextStyle: .title2)
        titleLabel.adjustsFontForContentSizeCategory = true
        titleLabel.numberOfLines = 0
        noticeLabel.font = .preferredFont(forTextStyle: .footnote)
        noticeLabel.adjustsFontForContentSizeCategory = true
        noticeLabel.textColor = .secondaryLabel
        noticeLabel.numberOfLines = 0
        headerTopStack.axis = .horizontal
        headerTopStack.alignment = .center
        headerTopStack.spacing = 8
        backButton.setImage(UIImage(systemName: "chevron.backward"), for: .normal)
        backButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        backButton.widthAnchor.constraint(equalToConstant: 44).isActive = true
        backButton.accessibilityLabel = "返回上一页"
        backButton.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            self.send("back", values: self.values())
        }, for: .touchUpInside)
        headerTopStack.addArrangedSubview(backButton)
        headerTopStack.addArrangedSubview(titleLabel)
        titleLabel.setContentHuggingPriority(.defaultLow, for: .horizontal)
        titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        headerStack.addArrangedSubview(headerTopStack)
        headerStack.addArrangedSubview(noticeLabel)
        rootStack.addArrangedSubview(headerStack)

        bodyStack.axis = .vertical
        bodyStack.spacing = 8
        bodyStack.alignment = .fill
        bodyStack.isLayoutMarginsRelativeArrangement = true
        bodyStack.layoutMargins = UIEdgeInsets(top: 4, left: 20, bottom: 24, right: 20)
        bodyStack.translatesAutoresizingMaskIntoConstraints = false
        scrollView.alwaysBounceVertical = true
        scrollView.keyboardDismissMode = .interactive
        scrollView.addSubview(bodyStack)
        NSLayoutConstraint.activate([
            bodyStack.leadingAnchor.constraint(equalTo: scrollView.contentLayoutGuide.leadingAnchor),
            bodyStack.trailingAnchor.constraint(equalTo: scrollView.contentLayoutGuide.trailingAnchor),
            bodyStack.topAnchor.constraint(equalTo: scrollView.contentLayoutGuide.topAnchor),
            bodyStack.bottomAnchor.constraint(equalTo: scrollView.contentLayoutGuide.bottomAnchor),
            bodyStack.widthAnchor.constraint(equalTo: scrollView.frameLayoutGuide.widthAnchor)
        ])
        rootStack.addArrangedSubview(scrollView)

        composerStack.axis = .horizontal
        composerStack.alignment = .bottom
        composerStack.spacing = 6
        composerStack.isLayoutMarginsRelativeArrangement = true
        composerStack.layoutMargins = UIEdgeInsets(top: 4, left: 12, bottom: 4, right: 12)
        composerStack.isHidden = true
        rootStack.addArrangedSubview(composerStack)

        tabStack.axis = .horizontal
        tabStack.distribution = .fillEqually
        tabStack.spacing = 2
        tabStack.isHidden = true
        for (label, target, icon) in [("消息", "messages", "bubble.left.and.bubble.right"),
                                     ("联系人", "contacts", "person.2"), ("我", "me", "person.crop.circle")] {
            let button = UIButton(type: .system)
            var config = UIButton.Configuration.plain()
            config.title = label
            config.image = UIImage(systemName: icon)
            config.imagePlacement = .top
            config.imagePadding = 2
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var copy = attrs; copy.font = UIFont.preferredFont(forTextStyle: .caption1); return copy
            }
            button.configuration = config
            button.titleLabel?.adjustsFontForContentSizeCategory = true
            button.titleLabel?.numberOfLines = 1
            button.accessibilityLabel = label
            button.accessibilityIdentifier = "tab_\(target)"
            button.accessibilityTraits = [.button]
            button.heightAnchor.constraint(greaterThanOrEqualToConstant: 52).isActive = true
            button.addAction(UIAction { [weak self] _ in
                guard let self else { return }
                self.send("open", values: self.values(merging: ["route": target]))
            }, for: .touchUpInside)
            tabStack.addArrangedSubview(button)
            tabButtons[target] = button
        }
        rootStack.addArrangedSubview(tabStack)
    }

    /// Renders one Rust mobile page. Calling this repeatedly on the same page
    /// reuses input controls so the IME composing range and draft survive.
    public func display(_ page: [String: Any]) {
        loadViewIfNeeded()
        let nextRoute = page["route"] as? String ?? ""
        let nextID = page["id"] as? String ?? ""
        let samePage = route == nextRoute && pageID == nextID
        let clearInputs = page["clear_inputs"] as? Bool ?? false
        let oldAnchor = samePage ? captureAnchor() : nil
        let wasAtLatest = samePage && isAtLatest()
        let oldInputFields = samePage ? inputFields : [:]
        let oldChecks = samePage ? checkFields : [:]

        route = nextRoute
        pageID = nextID
        isRoot = page["root"] as? Bool ?? false
        titleLabel.text = page["title"] as? String ?? "OpenChat"
        noticeLabel.text = page["notice"] as? String ?? ""
        noticeLabel.isHidden = noticeLabel.text?.isEmpty ?? true
        tabStack.isHidden = route == "onboarding" || route.isEmpty
        backButton.isHidden = isRoot || route.isEmpty || route == "onboarding"
        updateTabSelection()

        var items = pageItems(page["items"])
        if route == "chat" { items = addDateSeparators(to: items) }
        renderedItems = items
        inputFields = [:]
        checkFields = [:]
        clearStack(bodyStack, preserving: oldInputFields)
        clearStack(composerStack, preserving: oldInputFields)

        var usedInputs = oldInputFields
        var usedChecks = oldChecks
        for (index, item) in items.enumerated() {
            let itemView = renderItem(item, index: index, inputPool: &usedInputs, checkPool: &usedChecks)
            itemView.accessibilityIdentifier = itemKey(item, index: index)
            let isComposer = composerItem(item)
            let target = isComposer ? composerStack : bodyStack
            target.addArrangedSubview(itemView)
            if isComposer, item["type"] as? String == "input" {
                itemView.setContentHuggingPriority(.defaultLow, for: .horizontal)
                itemView.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            }
        }
        for stale in usedInputs.values { stale.removeFromSuperview() }
        composerStack.isHidden = composerStack.arrangedSubviews.isEmpty
        let largeText = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        composerStack.axis = largeText ? .vertical : .horizontal
        composerStack.alignment = largeText ? .fill : .bottom
        if clearInputs {
            for control in inputFields.values {
                if let field = control as? UITextField { field.text = "" }
                if let field = control as? UITextView { field.text = "" }
            }
        }

        view.layoutIfNeeded()
        let shouldGoLatest = route == "chat" && (!samePage || (oldAnchor != nil && !containsAnchor(oldAnchor!.key)))
        if let anchor = oldAnchor, !shouldGoLatest, !wasAtLatest, let current = findView(key: anchor.key) {
            let y = current.frame.minY - anchor.offset
            scrollView.setContentOffset(CGPoint(x: 0, y: max(-scrollView.adjustedContentInset.top, y)), animated: false)
        } else if shouldGoLatest || wasAtLatest {
            scrollToLatest()
        }
    }

    /// Returns the current form values, including draft text and checkboxes.
    public func values() -> [String: Any] { values(merging: [:]) }

    private func values(merging extra: [String: Any]) -> [String: Any] {
        var result: [String: Any] = [:]
        for (key, control) in inputFields {
            if let field = control as? UITextField { result[key] = field.text ?? "" }
            if let field = control as? UITextView { result[key] = field.text ?? "" }
        }
        for (key, check) in checkFields { result[key] = check.isOn }
        for (key, value) in extra { result[key] = value }
        return result
    }

    private func send(_ action: String, values: [String: Any]) {
        guard !action.isEmpty else { return }
        onEvent(action, values)
    }

    private func renderItem(_ item: [String: Any], index: Int,
                            inputPool: inout [String: UIView],
                            checkPool: inout [String: UISwitch]) -> UIView {
        let type = item["type"] as? String ?? "text"
        let key = item["key"] as? String ?? "input_\(index)"
        switch type {
        case "input":
            let multiline = item["multiline"] as? Bool ?? false
            let reused = inputPool[key] != nil
            let control = inputPool.removeValue(forKey: key) ?? makeInput(item, multiline: multiline)
            configureInput(control, item: item, multiline: multiline, isNew: !reused)
            inputFields[key] = control
            return control
        case "check":
            let reused = checkPool[key] != nil
            let check = checkPool.removeValue(forKey: key) ?? UISwitch()
            if !reused { check.setOn(item["checked"] as? Bool ?? false, animated: false) }
            check.accessibilityLabel = item["text"] as? String ?? key
            let row = UIStackView(arrangedSubviews: [check, label(item["text"] as? String ?? key, style: .body)])
            row.axis = .horizontal
            row.spacing = 10
            row.alignment = .center
            row.isLayoutMarginsRelativeArrangement = true
            row.layoutMargins = UIEdgeInsets(top: 4, left: 0, bottom: 4, right: 0)
            checkFields[key] = check
            return row
        case "button":
            return actionButton(item)
        case "scan":
            return scanButton(item)
        case "copy":
            return copyButton(item)
        case "qr":
            return qrView(item["value"] as? String ?? "")
        case "message":
            return messageView(item)
        case "date_separator":
            let view = label(item["text"] as? String ?? "", style: .footnote)
            view.textAlignment = .center
            view.textColor = .secondaryLabel
            view.accessibilityIdentifier = itemKey(item, index: index)
            return view
        case "notification_access":
            let button = baseButton(item["text"] as? String ?? "系统通知设置")
            button.addAction(UIAction { [weak self] _ in
                self?.onNotifications?()
            }, for: .touchUpInside)
            return button
        default:
            return label(item["text"] as? String ?? "", style: .body)
        }
    }

    private func makeInput(_ item: [String: Any], multiline: Bool) -> UIView {
        if multiline {
            let textView = UITextView()
            textView.font = .preferredFont(forTextStyle: .body)
            textView.adjustsFontForContentSizeCategory = true
            textView.backgroundColor = .secondarySystemBackground
            textView.layer.cornerRadius = 8
            textView.textContainerInset = UIEdgeInsets(top: 9, left: 8, bottom: 9, right: 8)
            textView.isScrollEnabled = true
            textView.autocorrectionType = .default
            let minLines = max(1, item["min_lines"] as? Int ?? 3)
            let lineHeight = textView.font?.lineHeight ?? 20
            textView.heightAnchor.constraint(equalToConstant: lineHeight * CGFloat(minLines) + 18).isActive = true
            return textView
        }
        let field = UITextField()
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.borderStyle = .roundedRect
        field.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        return field
    }

    private func configureInput(_ control: UIView, item: [String: Any], multiline: Bool, isNew: Bool) {
        // Reassigning UITextInputTraits can restart a live input method even on the same view.
        guard isNew else { return }
        let labelText = item["label"] as? String ?? item["key"] as? String ?? ""
        let sensitive = item["sensitive"] as? Bool ?? item["secret"] as? Bool ?? false
        if let field = control as? UITextField {
            field.placeholder = labelText
            field.isSecureTextEntry = item["secret"] as? Bool ?? false
            field.autocorrectionType = sensitive ? .no : .default
            field.spellCheckingType = sensitive ? .no : .default
            field.smartDashesType = sensitive ? .no : .default
            field.smartQuotesType = sensitive ? .no : .default
            field.smartInsertDeleteType = sensitive ? .no : .default
            field.textContentType = nil
        } else if let field = control as? UITextView {
            field.accessibilityLabel = labelText
            field.isSecureTextEntry = item["secret"] as? Bool ?? false
            field.autocorrectionType = sensitive ? .no : .default
            field.spellCheckingType = sensitive ? .no : .default
            field.smartDashesType = sensitive ? .no : .default
            field.smartQuotesType = sensitive ? .no : .default
            field.smartInsertDeleteType = sensitive ? .no : .default
            field.textContentType = nil
            field.textContainer.lineFragmentPadding = 0
        }
        let value = item["value"] as? String ?? ""
        if let field = control as? UITextField { field.text = value }
        if let field = control as? UITextView { field.text = value }
    }

    private func actionButton(_ item: [String: Any]) -> UIButton {
        let button = baseButton(item["text"] as? String ?? "操作")
        if let action = item["action"] as? String,
           let symbol = ["chat.send": "arrow.up.circle.fill", "chat.save_draft": "square.and.arrow.down"][action] {
            var config = UIButton.Configuration.plain()
            config.image = UIImage(systemName: symbol)
            config.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 24)
            button.configuration = config
            button.accessibilityLabel = item["text"] as? String
            button.widthAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        }
        button.accessibilityIdentifier = itemKey(item, index: 0)
        button.addAction(UIAction { [weak self, weak button] _ in
            guard let self else { return }
            let fire = { self.sendItem(item) }
            if let question = item["confirm"] as? String, !question.isEmpty {
                let alert = UIAlertController(title: nil, message: question, preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "取消", style: .cancel))
                alert.addAction(UIAlertAction(title: "确认", style: .default) { _ in fire() })
                self.present(alert, animated: true)
            } else {
                fire()
            }
            button?.accessibilityValue = ""
        }, for: .touchUpInside)
        return button
    }

    private func baseButton(_ text: String) -> UIButton {
        let button = UIButton(type: .system)
        var config = UIButton.Configuration.plain()
        config.title = text
        config.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 12)
        config.titleLineBreakMode = .byWordWrapping
        button.configuration = config
        button.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        button.titleLabel?.adjustsFontForContentSizeCategory = true
        button.titleLabel?.numberOfLines = 0
        button.titleLabel?.textAlignment = .center
        button.layer.cornerRadius = 8
        button.backgroundColor = .secondarySystemBackground
        return button
    }

    private func scanButton(_ item: [String: Any]) -> UIButton {
        let button = baseButton(item["text"] as? String ?? "扫描")
        button.accessibilityHint = "扫描邀请二维码"
        button.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            let key = item["key"] as? String ?? "invite_code"
            self.onScan? { [weak self] code in
                guard let self, let field = self.inputFields[key] else { return }
                if let text = field as? UITextField { text.text = code }
                if let text = field as? UITextView { text.text = code }
            }
        }, for: .touchUpInside)
        return button
    }

    private func copyButton(_ item: [String: Any]) -> UIButton {
        let button = baseButton(item["text"] as? String ?? "复制")
        button.accessibilityHint = "复制到剪贴板"
        button.addAction(UIAction { [weak self, weak button] _ in
            self?.setPrivateClipboard(item["value"] as? String ?? "")
            button?.accessibilityValue = "已复制"
        }, for: .touchUpInside)
        return button
    }

    private func qrView(_ value: String) -> UIView {
        guard let image = qrImage?(value) else {
            let fallback = label("二维码暂不可用", style: .footnote)
            fallback.textAlignment = .center
            return fallback
        }
        let imageView = UIImageView(image: image)
        imageView.contentMode = .scaleAspectFit
        imageView.accessibilityLabel = "邀请二维码"
        imageView.heightAnchor.constraint(equalToConstant: 240).isActive = true
        imageView.widthAnchor.constraint(equalToConstant: 240).isActive = true
        let container = UIView()
        container.addSubview(imageView)
        imageView.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            imageView.centerXAnchor.constraint(equalTo: container.centerXAnchor),
            imageView.topAnchor.constraint(equalTo: container.topAnchor),
            imageView.bottomAnchor.constraint(equalTo: container.bottomAnchor)
        ])
        return container
    }

    private func messageView(_ item: [String: Any]) -> UIView {
        let mine = item["mine"] as? Bool ?? false
        let bubble = UIStackView()
        bubble.axis = .vertical
        bubble.spacing = 3
        bubble.alignment = .fill
        bubble.isLayoutMarginsRelativeArrangement = true
        bubble.layoutMargins = UIEdgeInsets(top: 8, left: 12, bottom: 8, right: 12)
        bubble.backgroundColor = mine ? UIColor.systemGreen.withAlphaComponent(0.16) : .secondarySystemBackground
        bubble.layer.cornerRadius = 8
        let body = label(item["text"] as? String ?? "", style: .body)
        let detailText = messageDetail(item)
        let detail = label(detailText, style: .footnote)
        detail.textColor = .secondaryLabel
        bubble.addArrangedSubview(body)
        bubble.addArrangedSubview(detail)

        let avatar = label(item["avatar_text"] as? String ?? "成", style: .footnote)
        avatar.textAlignment = .center
        avatar.textColor = .white
        avatar.backgroundColor = mine ? .systemGreen : .systemGray
        avatar.layer.cornerRadius = 18
        avatar.layer.masksToBounds = true
        avatar.widthAnchor.constraint(equalToConstant: 36).isActive = true
        avatar.heightAnchor.constraint(equalToConstant: 36).isActive = true
        let space = UIView()
        space.isAccessibilityElement = false
        let row = MessageRow(arrangedSubviews: mine ? [space, bubble, avatar] : [avatar, bubble, space])
        row.axis = .horizontal
        row.alignment = .center
        row.spacing = 6
        row.distribution = .fill
        row.layoutMargins = UIEdgeInsets(top: 3, left: 0, bottom: 3, right: 0)
        row.isLayoutMarginsRelativeArrangement = true
        bubble.widthAnchor.constraint(lessThanOrEqualTo: row.widthAnchor, multiplier: 0.77).isActive = true
        bubble.setContentHuggingPriority(.defaultHigh, for: .horizontal)
        space.setContentHuggingPriority(.fittingSizeLevel, for: .horizontal)
        let tap = UITapGestureRecognizer(target: self, action: #selector(messageTapped(_:)))
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(messageHeld(_:)))
        row.addGestureRecognizer(tap)
        row.addGestureRecognizer(hold)
        row.isUserInteractionEnabled = true
        row.isAccessibilityElement = true
        row.accessibilityTraits = .button
        row.activate = { [weak self] in self?.sendItem(item) }
        row.accessibilityHint = "查看投递详情"
        row.accessibilityCustomActions = [UIAccessibilityCustomAction(name: "复制消息正文") { [weak self] _ in
            guard let self else { return false }
            self.setPrivateClipboard(item["copy_text"] as? String ?? item["text"] as? String ?? "")
            return true
        }]
        row.accessibilityLabel = "消息：\(item["text"] as? String ?? "")\(detailText.isEmpty ? "" : "；\(detailText)")"
        row.accessibilityIdentifier = itemKey(item, index: 0)
        objc_setAssociatedObject(row, &AssociatedKeys.messageItem, item, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        return row
    }

    @objc private func messageTapped(_ recognizer: UITapGestureRecognizer) {
        guard let row = recognizer.view, let item = objc_getAssociatedObject(row, &AssociatedKeys.messageItem) as? [String: Any] else { return }
        sendItem(item)
    }

    @objc private func messageHeld(_ recognizer: UILongPressGestureRecognizer) {
        guard recognizer.state == .began, let row = recognizer.view,
              let item = objc_getAssociatedObject(row, &AssociatedKeys.messageItem) as? [String: Any] else { return }
        setPrivateClipboard(item["copy_text"] as? String ?? item["text"] as? String ?? "")
    }

    private func setPrivateClipboard(_ value: String) {
        UIPasteboard.general.setItems(
            [[UTType.plainText.identifier: value]],
            options: [.localOnly: true, .expirationDate: Date(timeIntervalSinceNow: 60)]
        )
    }

    private enum AssociatedKeys { static var messageItem: UInt8 = 0 }

    private func sendItem(_ item: [String: Any]) {
        let action = item["action"] as? String ?? ""
        var params: [String: Any] = [:]
        if let supplied = item["params"] as? [String: Any] { params = supplied }
        send(action, values: values(merging: params))
    }

    private func composerItem(_ item: [String: Any]) -> Bool {
        let type = item["type"] as? String ?? "text"
        let action = item["action"] as? String ?? ""
        return (type == "input" && item["key"] as? String == "draft")
            || action == "chat.save_draft" || action == "chat.send" || action == "chat.confirm_send"
    }

    private func pageItems(_ raw: Any?) -> [[String: Any]] {
        if let values = raw as? [[String: Any]] { return values }
        if let values = raw as? [Any] { return values.compactMap { $0 as? [String: Any] } }
        return []
    }

    private func label(_ text: String, style: UIFont.TextStyle) -> UILabel {
        let value = UILabel()
        value.text = text
        value.font = .preferredFont(forTextStyle: style)
        value.adjustsFontForContentSizeCategory = true
        value.numberOfLines = 0
        value.lineBreakMode = .byWordWrapping
        return value
    }

    private func clearStack(_ stack: UIStackView, preserving inputs: [String: UIView]) {
        for child in stack.arrangedSubviews {
            stack.removeArrangedSubview(child)
            if !inputs.values.contains(where: { $0 === child }) { child.removeFromSuperview() }
        }
    }

    private func itemKey(_ item: [String: Any], index: Int) -> String {
        let type = item["type"] as? String ?? "text"
        if type == "input" || type == "check" { return "\(type):\(item["key"] as? String ?? "\(index)")" }
        if type == "message" {
            if let params = item["params"] as? [String: Any], let id = params["message_id"] as? String { return "message:\(id)" }
            return "message:\(item["text"] as? String ?? "\(index)" )"
        }
        let action = item["action"] as? String ?? ""
        return "\(type):\(action):\(item["text"] as? String ?? ""):\(timestamp(item) ?? 0)"
    }

    private struct Anchor { let key: String; let offset: CGFloat }

    private func captureAnchor() -> Anchor? {
        guard route == "chat" else { return nil }
        let top = scrollView.contentOffset.y
        for view in bodyStack.arrangedSubviews where view.frame.maxY > top + 1 {
            guard let key = view.accessibilityIdentifier, key.hasPrefix("message:") else { continue }
            return Anchor(key: key, offset: view.frame.minY - top)
        }
        return nil
    }

    private func findView(key: String) -> UIView? {
        bodyStack.arrangedSubviews.first { $0.accessibilityIdentifier == key }
    }

    private func containsAnchor(_ anchor: String) -> Bool { findView(key: anchor) != nil }

    private func scrollToLatest() {
        view.layoutIfNeeded()
        guard let latest = bodyStack.arrangedSubviews.reversed().first(where: {
            ($0.accessibilityIdentifier ?? "").hasPrefix("message:")
        }) else { return }
        let bottom = max(-scrollView.adjustedContentInset.top,
                         latest.frame.maxY - scrollView.bounds.height + scrollView.adjustedContentInset.bottom)
        scrollView.setContentOffset(CGPoint(x: 0, y: bottom), animated: false)
    }

    private func isAtLatest() -> Bool {
        guard route == "chat", let latest = bodyStack.arrangedSubviews.reversed().first(where: {
            ($0.accessibilityIdentifier ?? "").hasPrefix("message:")
        }) else { return false }
        let visibleBottom = scrollView.contentOffset.y + scrollView.bounds.height - scrollView.adjustedContentInset.bottom
        return latest.frame.maxY <= visibleBottom + 12
    }

    private func updateTabSelection() {
        for (target, button) in tabButtons {
            let selected = route == target
            button.tintColor = selected ? view.tintColor : .secondaryLabel
            button.accessibilityTraits = selected ? [.button, .selected] : [.button]
        }
    }

    private func timestamp(_ item: [String: Any]) -> Int64? {
        if let value = item["timestamp_ms"] as? Int64 { return value }
        if let value = item["timestamp_ms"] as? Int { return Int64(value) }
        if let value = item["timestamp_ms"] as? Double { return Int64(value) }
        if let value = item["timestamp_ms"] as? String { return Int64(value) }
        return nil
    }

    private func messageDetail(_ item: [String: Any]) -> String {
        let detail = item["detail"] as? String ?? ""
        guard let stamp = timestamp(item) else { return detail }
        let time = (timeFormatter ?? makeTimeFormatter()).string(from: Date(timeIntervalSince1970: Double(stamp) / 1000))
        return detail.isEmpty ? time : "\(time) · \(detail)"
    }

    private func makeTimeFormatter() -> DateFormatter {
        let formatter = DateFormatter()
        formatter.dateStyle = .none
        formatter.timeStyle = .short
        formatter.locale = .current
        timeFormatter = formatter
        return formatter
    }

    private func addDateSeparators(to source: [[String: Any]]) -> [[String: Any]] {
        var result: [[String: Any]] = []
        var lastDay = ""
        for item in source {
            guard item["type"] as? String == "message", let stamp = timestamp(item) else {
                result.append(item)
                continue
            }
            let formatter = dateFormatter ?? {
                let value = DateFormatter()
                value.dateStyle = .medium
                value.timeStyle = .none
                value.locale = .current
                dateFormatter = value
                return value
            }()
            let day = formatter.string(from: Date(timeIntervalSince1970: Double(stamp) / 1000))
            if day != lastDay {
                result.append(["type": "date_separator", "text": day])
                lastDay = day
            }
            result.append(item)
        }
        return result
    }
}

private final class MessageRow: UIStackView {
    var activate: (() -> Void)?
    override func accessibilityActivate() -> Bool {
        guard let activate else { return false }
        activate()
        return true
    }
}

private extension Array where Index == Int {
    subscript(safe index: Int) -> Element? {
        indices.contains(index) ? self[index] : nil
    }
}
