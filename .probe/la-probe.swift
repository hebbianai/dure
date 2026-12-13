// Scratch probe for #1799 (not product code): can a process started the way
// the Dure backend is started show the system's LocalAuthentication prompt?
// Usage: dure-control-plane <label> <interactive|silent> <hold seconds> <reason>
// It appends what happens to $PROBE_LOG, holds the prompt open for <hold>
// seconds, then cancels it itself.
import Foundation
import LocalAuthentication

let arguments = CommandLine.arguments
let label = arguments[1]
let mode = arguments[2]
let hold = Double(arguments[3]) ?? 20
let reason = arguments[4]
let logPath = ProcessInfo.processInfo.environment["PROBE_LOG"] ?? "/dev/stderr"

func log(_ text: String) {
    let line = "\(String(format: "%.3f", Date().timeIntervalSince1970)) [\(label)] \(text)\n"
    if !FileManager.default.fileExists(atPath: logPath) {
        FileManager.default.createFile(atPath: logPath, contents: nil)
    }
    if let handle = FileHandle(forWritingAtPath: logPath) {
        handle.seekToEndOfFile()
        handle.write(line.data(using: .utf8)!)
        handle.closeFile()
    }
}

var audit = auditinfo_addr()
getaudit_addr(&audit, Int32(MemoryLayout<auditinfo_addr>.size))
log("pid \(getpid()) ppid \(getppid()) uid \(getuid()) asid \(audit.ai_asid) sid \(getsid(0))")

let context = LAContext()
if mode == "silent" {
    context.interactionNotAllowed = true
}
var canError: NSError?
let can = context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &canError)
log("canEvaluatePolicy \(can) \(canError.map { "code \($0.code) \($0.localizedDescription)" } ?? "")")

let answered = DispatchSemaphore(value: 0)
let started = Date()
context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) { passed, error in
    let error = error as NSError?
    let after = String(format: "%.2f", Date().timeIntervalSince(started))
    log("reply after \(after)s passed \(passed) code \(error?.code ?? 0) \(error?.localizedDescription ?? "")")
    answered.signal()
}
if answered.wait(timeout: .now() + hold) == .timedOut {
    log("no reply after \(hold)s: the prompt is waiting for the person; cancelling it")
    context.invalidate()
    _ = answered.wait(timeout: .now() + 10)
}
log("exit")
