#!/usr/bin/env node

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

import { privateDirectory } from "../../provider-drivers/claude/program-launch.mjs";

function fixtureArguments(arguments_) {
	if (
		arguments_.length !== 6 ||
		arguments_[0] !== "--state-dir" ||
		arguments_[2] !== "--mode" ||
		!["echo", "exit", "leave-stderr", "leave-stdout", "wait"].includes(arguments_[3]) ||
		arguments_[4] !== "--exit-code"
	) {
		throw new Error("fake_claude_relay_child_invalid_arguments");
	}
	const stateDirectory = path.resolve(arguments_[1]);
	const metadata = fs.lstatSync(stateDirectory);
	if (!privateDirectory(metadata)) {
		throw new Error("fake_claude_relay_child_unsafe_state_directory");
	}
	const exitCode = Number(arguments_[5]);
	if (!Number.isSafeInteger(exitCode) || exitCode < 0 || exitCode > 255) {
		throw new Error("fake_claude_relay_child_invalid_exit_code");
	}
	return { exitCode, mode: arguments_[3], stateDirectory };
}

function writeMarker(stateDirectory, name, value) {
	const target = path.join(stateDirectory, `${name}.json`);
	const staging = path.join(stateDirectory, `.${name}.${process.pid}.tmp`);
	fs.writeFileSync(staging, `${JSON.stringify(value)}\n`, { flag: "wx", mode: 0o600 });
	fs.renameSync(staging, target);
}

const { exitCode, mode, stateDirectory } = fixtureArguments(process.argv.slice(2));
writeMarker(stateDirectory, "child", {
	role: "fake-claude-relay-child",
	mode,
	pid: process.pid,
	parentPid: process.ppid,
});

if (mode === "wait") {
	setInterval(() => {}, 300_000);
} else if (mode === "exit") {
	// Ends on its own with its input still open, as no host asked it to.
	process.exit(exitCode);
} else if (mode === "leave-stderr" || mode === "leave-stdout") {
	// Ends while a process it started still holds its stderr or stdout open.
	// Whoever runs this fixture ends that process.
	const leftover = spawn(process.execPath, ["-e", "setTimeout(() => {}, 600_000)"], {
		// Node on Windows ends the other ones it started when it exits.
		detached: process.platform === "win32",
		windowsHide: true,
		stdio: [
			"ignore",
			mode === "leave-stdout" ? "inherit" : "ignore",
			mode === "leave-stderr" ? "inherit" : "ignore",
		],
	});
	writeMarker(stateDirectory, "leftover", { pid: leftover.pid });
	fs.writeSync(1, "last words");
	process.exit(exitCode);
} else {
	process.stderr.write(`stderr-start-${"x".repeat(3_000)}-stderr-end`);
	process.stdin.on("data", (chunk) => {
		if (!process.stdout.write(chunk)) {
			process.stdin.pause();
			process.stdout.once("drain", () => process.stdin.resume());
		}
	});
	process.stdin.on("end", () => {
		process.exitCode = exitCode;
	});
}
