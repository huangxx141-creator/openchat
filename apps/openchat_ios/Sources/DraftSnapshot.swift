// Compare the last rendered chat with the Rust worker's latest reply before saving on suspend.
func backgroundDraft(_ text: String?, displayedRoute: String, displayedID: String, displayedRevision: Int,
                     workerRoute: String, workerID: String, lastSend: (revision: Int, draft: String)?) -> String? {
    guard displayedRoute == "chat", workerRoute == displayedRoute, workerID == displayedID, let text else { return nil }
    if let sent = lastSend, sent.revision > displayedRevision, sent.draft == text { return "" }
    return text
}
