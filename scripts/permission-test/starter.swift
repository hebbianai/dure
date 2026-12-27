// The window of the permission test of #4060, never released. It has an ID of
// its own and stands for the Dure app: it starts three session programs through
// launchd and one the way Dure starts sessions today, and shows their results.
import AppKit
import Darwin

let sessions = 3
let labels = (1...sessions).map { "io.hebbian.ade.permission-test.session-\($0)" }
let home = FileManager.default.homeDirectoryForCurrentUser
let folder = home.appendingPathComponent("Library/Application Support/Dure permission test")
let results = folder.appendingPathComponent("results.txt")
let todayProcess = folder.appendingPathComponent("today.pid")
let app = Bundle.main.bundleURL
let carried = app.appendingPathComponent("Contents/Resources/Dure.app")
/// Runs from here: macOS counts a program inside another app as that app.
/// Where "Quit like an update" keeps the app it replaced, and puts its copy first.
let replaced = folder.appendingPathComponent("replaced.app")
let fresh = app.deletingLastPathComponent().appendingPathComponent(".Dure permission test new.app")
let sessionApp = folder.appendingPathComponent("Dure.app")
let program = sessionApp.appendingPathComponent("Contents/MacOS/Dure")
let today = app.appendingPathComponent("Contents/Resources/session-today")

@discardableResult
func run(_ tool: String, _ arguments: [String]) -> Int32 {
	let process = Process()
	process.executableURL = URL(fileURLWithPath: tool)
	process.arguments = arguments
	process.standardOutput = FileHandle.nullDevice
	process.standardError = FileHandle.nullDevice
	do { try process.run() } catch { return -1 }
	process.waitUntilExit()
	return process.terminationStatus
}

func note(_ text: String) {
	// Appends, since the session programs write to the same file.
	let descriptor = open(results.path, O_WRONLY | O_APPEND | O_NOFOLLOW)
	if descriptor < 0 { return }
	let file = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
	let time = DateFormatter()
	time.dateFormat = "HH:mm:ss"
	file.write("\(time.string(from: Date())) window: \(text)\n".data(using: .utf8)!)
}

final class Window: NSObject, NSApplicationDelegate {
	let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 760, height: 460), styleMask: [.titled, .closable], backing: .buffered, defer: false)
	let text = NSTextView(frame: NSRect(x: 0, y: 0, width: 720, height: 360))
	var shown = ""

	func applicationDidFinishLaunching(_ notification: Notification) {
		window.title = "Dure permission test"
		let scroll = NSScrollView(frame: NSRect(x: 20, y: 70, width: 720, height: 370))
		text.isEditable = false
		text.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
		scroll.documentView = text
		scroll.hasVerticalScroller = true
		window.contentView!.addSubview(scroll)
		let buttons: [(String, Selector)] = [
			("Start", #selector(start)), ("Quit like an update", #selector(quitLikeAnUpdate)),
			("Quit", #selector(quit)), ("Copy results", #selector(copyResults)), ("Clean up", #selector(cleanUp)),
		]
		for (index, (title, action)) in buttons.enumerated() {
			let button = NSButton(title: title, target: self, action: action)
			button.frame = NSRect(x: 20 + index * 145, y: 20, width: 140, height: 32)
			window.contentView!.addSubview(button)
		}
		window.center()
		window.makeKeyAndOrderFront(nil)
		NSApp.activate(ignoringOtherApps: true)
		Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in self.show() }
		show()
	}

	func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

	func show() {
		let now = (try? String(contentsOf: results, encoding: .utf8)) ?? """
			Press Start.

			macOS will ask questions in the name of "Dure". Your answers count for your
			real Dure too, so press Allow. "Don't Allow" would take it away from Dure.
			"""
		if now == shown { return }
		shown = now
		text.string = now
		text.scrollToEndOfDocument(nil)
	}

	func say(_ words: String) {
		let alert = NSAlert()
		alert.messageText = words
		alert.runModal()
	}

	/// Not where macOS opened a download from, and not inside another app, whose seal a change would break.
	func standsAlone() -> Bool {
		!app.path.contains("/AppTranslocation/") && !app.deletingLastPathComponent().path.contains(".app/")
	}

	@objc func start() {
		if FileManager.default.fileExists(atPath: results.path) { return say("The test already runs. Press Clean up to begin again.") }
		if !standsAlone() { return say("Move this app to the Applications folder first, then open it there.") }
		do {
			try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
			try Data().write(to: results)
			try FileManager.default.copyItem(at: carried, to: sessionApp)
			for label in labels {
				let job: [String: Any] = [
					"Label": label, "ProgramArguments": [program.path], "RunAtLoad": true,
					"AssociatedBundleIdentifiers": ["io.hebbian.ade"],
				]
				let file = folder.appendingPathComponent("\(label).plist")
				try PropertyListSerialization.data(fromPropertyList: job, format: .xml, options: 0).write(to: file)
				let code = run("/bin/launchctl", ["bootstrap", "gui/\(getuid())", file.path])
				note(code == 0 ? "started \(label.suffix(9)) through launchd" : "launchd did not start \(label.suffix(9)) (\(code))")
			}
		} catch { return say("The test could not start: \(error.localizedDescription)") }
		// As the Dure app starts a session today: a session leader of its own, and still the app's.
		var attributes: posix_spawnattr_t?
		posix_spawnattr_init(&attributes)
		posix_spawnattr_setflags(&attributes, Int16(POSIX_SPAWN_SETSID))
		var child: pid_t = 0
		var arguments: [UnsafeMutablePointer<CChar>?] = [strdup(today.path), nil]
		let failed = posix_spawn(&child, today.path, nil, &attributes, &arguments, [nil])
		if failed == 0 { try? "\(child)".write(to: todayProcess, atomically: true, encoding: .utf8) }
		note(failed == 0 ? "started one session as Dure does today" : "the session as of today did not start (\(failed))")
	}

	/// Puts another copy of this app in its place and ends in the same moment.
	@objc func quitLikeAnUpdate() {
		let files = FileManager.default
		if !standsAlone() || !files.fileExists(atPath: results.path) { return say("Press Start first, with this app in the Applications folder.") }
		if files.fileExists(atPath: replaced.path) { return say("This step was done already.") }
		do {
			try files.copyItem(at: app, to: fresh)
			try files.moveItem(at: app, to: replaced)
			try files.moveItem(at: fresh, to: app)
		} catch {
			if !files.fileExists(atPath: app.path) { try? files.moveItem(at: replaced, to: app) }
			try? files.removeItem(at: fresh)
			return say("The app could not be replaced: \(error.localizedDescription)")
		}
		note("replaced and quit, as an update does")
		exit(0)
	}

	@objc func quit() {
		note("quit")
		exit(0)
	}

	@objc func copyResults() {
		NSPasteboard.general.clearContents()
		NSPasteboard.general.setString(shown, forType: .string)
	}

	/// Ends the process this test recorded, and only while it still is that program.
	func endTodaysSession() {
		guard let text = try? String(contentsOf: todayProcess, encoding: .utf8), let process = pid_t(text), process > 1 else { return }
		var path = [CChar](repeating: 0, count: 4096)
		guard proc_pidpath(process, &path, UInt32(path.count)) > 0, String(cString: path).hasSuffix("/session-today") else { return }
		kill(process, SIGTERM)
	}

	@objc func cleanUp() {
		for label in labels { run("/bin/launchctl", ["bootout", "gui/\(getuid())/\(label)"]) }
		endTodaysSession()
		let register = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
		// Otherwise macOS could open this copy when something asks for Dure.
		for place in [sessionApp, carried, replaced.appendingPathComponent("Contents/Resources/Dure.app")] {
			run(register, ["-u", place.path])
		}
		let files = FileManager.default
		try? files.removeItem(at: fresh)
		try? files.removeItem(at: folder)
		// launchd ends a job in its own time.
		let deadline = Date().addingTimeInterval(8)
		var left = labels
		while !left.isEmpty && Date() < deadline {
			left = left.filter { run("/bin/launchctl", ["print", "gui/\(getuid())/\($0)"]) == 0 }
			if !left.isEmpty { usleep(300_000) }
		}
		let filesLeft = [folder, fresh].filter { files.fileExists(atPath: $0.path) }
		if left.isEmpty && filesLeft.isEmpty { return say("Cleaned up. Quit this app and put it in the Trash.") }
		say("Something is left. Please tell us: \((left + filesLeft.map(\.path)).joined(separator: ", "))")
	}
}

let delegate = Window()
NSApplication.shared.setActivationPolicy(.regular)
NSApplication.shared.delegate = delegate
NSApplication.shared.run()
