// Reads and drives another app's window the way a person does: accessible names
// to find a control, real mouse and key events to use it, and text recognition
// for what is painted on a canvas. For a disposable runner only: it moves the
// pointer and takes the foreground.
//
//   gui access                          which permissions this process has
//   gui display                         pick the sharpest display mode and print it
//   gui front <pid>
//   gui window <pid>                    the largest window: id and frame
//   gui tree <pid>                      every named element
//   gui click <x> <y> [right]
//   gui cmdclick <x> <y> [<shot.png>]   Cmd held, then a click; the shot is the hover
//   gui key escape|q [cmd]
//   gui ocr <image.png> <regex>         boxes in screen points
import AppKit
import ApplicationServices
import Foundation
import Vision

let arguments = Array(CommandLine.arguments.dropFirst())

func fail(_ message: String) -> Never {
  FileHandle.standardError.write("gui: \(message)\n".data(using: .utf8)!)
  exit(1)
}

func emit(_ value: Any) {
  let data = try! JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
  FileHandle.standardOutput.write(data)
  FileHandle.standardOutput.write("\n".data(using: .utf8)!)
}

func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
  var value: CFTypeRef?
  return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}

func frame(_ element: AXUIElement) -> CGRect? {
  guard let origin = attribute(element, kAXPositionAttribute), CFGetTypeID(origin) == AXValueGetTypeID(),
    let extent = attribute(element, kAXSizeAttribute), CFGetTypeID(extent) == AXValueGetTypeID()
  else { return nil }
  var point = CGPoint.zero
  var size = CGSize.zero
  guard AXValueGetValue(origin as! AXValue, .cgPoint, &point),
    AXValueGetValue(extent as! AXValue, .cgSize, &size)
  else { return nil }
  return CGRect(origin: point, size: size)
}

func pid(_ index: Int) -> pid_t {
  guard arguments.count > index, let value = Int32(arguments[index]) else { fail("expected a pid") }
  return value
}

func number(_ index: Int) -> Double {
  guard arguments.count > index, let value = Double(arguments[index]) else { fail("expected a number") }
  return value
}

func mouse(_ type: CGEventType, _ point: CGPoint, _ button: CGMouseButton, _ flags: CGEventFlags) {
  guard
    let event = CGEvent(
      mouseEventSource: nil, mouseType: type, mouseCursorPosition: point, mouseButton: button)
  else { fail("no mouse event") }
  event.flags = flags
  if type != .mouseMoved { event.setIntegerValueField(.mouseEventClickState, value: 1) }
  event.post(tap: .cghidEventTap)
  usleep(60_000)
}

func move(to point: CGPoint, _ flags: CGEventFlags) {
  for step in stride(from: 12.0, through: 0.0, by: -4.0) {
    mouse(.mouseMoved, CGPoint(x: point.x - step, y: point.y - step / 3), .left, flags)
  }
}

func press(_ point: CGPoint, right: Bool, _ flags: CGEventFlags) {
  mouse(right ? .rightMouseDown : .leftMouseDown, point, right ? .right : .left, flags)
  mouse(right ? .rightMouseUp : .leftMouseUp, point, right ? .right : .left, flags)
}

func key(_ code: CGKeyCode, down: Bool, _ flags: CGEventFlags) {
  guard let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else {
    fail("no key event")
  }
  event.flags = flags
  event.post(tap: .cghidEventTap)
  usleep(60_000)
}

func tree(_ process: pid_t) -> [[String: Any]] {
  let app = AXUIElementCreateApplication(process)
  var pending = (attribute(app, kAXWindowsAttribute) as? [AXUIElement] ?? []).map { ($0, 0) }
  var found: [[String: Any]] = []
  var visited = 0
  while let (element, depth) = pending.popLast(), visited < 12_000 {
    visited += 1
    let names = [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute, kAXHelpAttribute].map {
      (attribute(element, $0) as? String) ?? ""
    }
    if names.contains(where: { !$0.isEmpty }), let box = frame(element) {
      found.append([
        "role": attribute(element, kAXRoleAttribute) as? String ?? "",
        "title": names[0], "label": names[1], "value": String(names[2].prefix(400)), "help": names[3],
        "enabled": attribute(element, kAXEnabledAttribute) as? Bool ?? true,
        "x": box.midX, "y": box.midY, "left": box.minX, "top": box.minY,
        "width": box.width, "height": box.height,
      ])
    }
    if depth < 90 {
      for child in (attribute(element, kAXChildrenAttribute) as? [AXUIElement] ?? []).reversed() {
        pending.append((child, depth + 1))
      }
    }
  }
  return found
}

switch arguments.first {
case "access":
  emit([
    "accessibility": AXIsProcessTrusted(), "postEvent": CGPreflightPostEventAccess(),
    "screenCapture": CGPreflightScreenCaptureAccess(),
  ])
case "display":
  let display = CGMainDisplayID()
  let options = [kCGDisplayShowDuplicateLowResolutionModes: kCFBooleanTrue!] as CFDictionary
  let modes = (CGDisplayCopyAllDisplayModes(display, options) as? [CGDisplayMode]) ?? []
  // Enough room for the sidebar and two panes; sharper pixels first.
  let roomy = modes.filter { $0.width >= 1280 && $0.width <= 1920 && $0.height >= 800 }
  let best = roomy.max {
    ($0.pixelWidth / $0.width, -$0.width) < ($1.pixelWidth / $1.width, -$1.width)
  }
  if let best { CGDisplaySetDisplayMode(display, best, nil) }
  sleep(2)
  let now = CGDisplayCopyDisplayMode(display)
  emit([
    "modes": modes.map { "\($0.width)x\($0.height)@\($0.pixelWidth)" },
    "width": now?.width ?? 0, "height": now?.height ?? 0, "pixelWidth": now?.pixelWidth ?? 0,
  ])
case "front":
  let app = AXUIElementCreateApplication(pid(1))
  AXUIElementSetAttributeValue(app, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
  NSRunningApplication(processIdentifier: pid(1))?.activate()
case "window":
  let process = Int(pid(1))
  let listed =
    CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    as? [[String: Any]] ?? []
  let boxes = listed.filter {
    ($0[kCGWindowOwnerPID as String] as? Int) == process
      && ($0[kCGWindowLayer as String] as? Int) == 0
  }.map { window -> [String: Any] in
    let bounds = window[kCGWindowBounds as String] as? [String: Double] ?? [:]
    return [
      "id": window[kCGWindowNumber as String] ?? 0, "x": bounds["X"] ?? 0, "y": bounds["Y"] ?? 0,
      "width": bounds["Width"] ?? 0, "height": bounds["Height"] ?? 0,
    ]
  }
  let area = { (box: [String: Any]) in (box["width"] as! Double) * (box["height"] as! Double) }
  guard let largest = boxes.max(by: { area($0) < area($1) }) else { fail("no window") }
  emit(largest)
case "tree":
  emit(tree(pid(1)))
case "click":
  let point = CGPoint(x: number(1), y: number(2))
  move(to: point, [])
  press(point, right: arguments.contains("right"), [])
case "cmdclick":
  let point = CGPoint(x: number(1), y: number(2))
  key(0x37, down: true, .maskCommand)
  move(to: point, .maskCommand)
  usleep(700_000)
  if arguments.count > 3 {
    let capture = Process()
    capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    capture.arguments = ["-x", "-C", arguments[3]]
    try? capture.run()
    capture.waitUntilExit()
  }
  press(point, right: false, .maskCommand)
  key(0x37, down: false, [])
case "key":
  var flags: CGEventFlags = []
  if arguments.contains("cmd") { flags.insert(.maskCommand) }
  let codes: [String: CGKeyCode] = ["escape": 53, "q": 12]
  guard arguments.count > 1, let code = codes[arguments[1]] else { fail("unknown key") }
  key(code, down: true, flags)
  key(code, down: false, flags)
case "ocr":
  guard arguments.count == 3,
    let image = NSImage(contentsOfFile: arguments[1]),
    let pixels = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
    let pattern = try? NSRegularExpression(pattern: arguments[2])
  else { fail("usage: gui ocr <image.png> <regex>") }
  let request = VNRecognizeTextRequest()
  request.recognitionLevel = .accurate
  request.usesLanguageCorrection = false
  try VNImageRequestHandler(cgImage: pixels).perform([request])
  let points = CGDisplayBounds(CGMainDisplayID()).size
  var hits: [[String: Any]] = []
  for line in request.results ?? [] {
    guard let text = line.topCandidates(1).first else { continue }
    let whole = NSRange(text.string.startIndex..., in: text.string)
    for match in pattern.matches(in: text.string, range: whole) {
      guard let range = Range(match.range, in: text.string),
        let box = try? text.boundingBox(for: range)?.boundingBox
      else { continue }
      hits.append([
        "text": String(text.string[range]), "line": text.string,
        "x": box.midX * points.width, "y": (1 - box.midY) * points.height,
        "width": box.width * points.width, "height": box.height * points.height,
      ])
    }
  }
  emit(hits)
default:
  fail("unknown command")
}
