// Prints how many ordinary windows the process <pid> has on screen. The
// macOS package smoke uses it to see the app's window appear; window owners
// and layers need no screen-recording permission, unlike their titles.
//
//   swiftc -O -o macos-process-windows macos-process-windows.swift
//   macos-process-windows <pid>
import CoreGraphics
import Foundation

guard CommandLine.arguments.count == 2, let pid = Int32(CommandLine.arguments[1]) else {
  FileHandle.standardError.write("usage: macos-process-windows <pid>\n".data(using: .utf8)!)
  exit(2)
}
let listed =
  CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
  as? [[String: Any]] ?? []
let count = listed.filter {
  ($0[kCGWindowOwnerPID as String] as? Int32) == pid && ($0[kCGWindowLayer as String] as? Int) == 0
}.count
print(count)
