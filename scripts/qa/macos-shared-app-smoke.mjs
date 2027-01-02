#!/usr/bin/env node
// Verifies a shared-executable macOS `Dure.app` end-to-end on a disposable Mac
// (#4060):
//   1. Checks shared `LC_UUID`, `minos <= 11.0`, matching architectures, and
//      absence of entitlements / library-validation exceptions.
//   2. Runs `scripts/qa/macos-package-smoke.sh` against the shared-executable
//      `Dure.app` so it must open its window, install its packaged Dure CLI,
//      run its backend from it, and stay up for 20 s.
//   3. Measures startup time to first window for the baseline monolithic
//      `Dure.app` vs the shared-executable `Dure.app` across alternating runs
//      in fresh disposable homes, and records the median delta (flagging >150 ms).
//   4. Checks the damaged-app path (`Contents/Frameworks/libdure_app.dylib`
//      removed): a starter-like invocation exits 1 without hanging on an alert,
//      and an interactive launch logs the missing library and presents the
//      damaged-app alert.
//
// usage:
//   node scripts/qa/macos-shared-app-smoke.mjs \
//     --monolithic <baseline/Dure.app> \
//     --shared <shared/Dure.app> \
//     --starter <shared-executable> \
//     [--runs 5]
import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import {
	APP_LIBRARY_RELATIVE_PATH,
	macosVersionAtMost,
	readAppMinimumSystemVersion,
	readBuildUuid,
	readBundleInfo,
	readMachoArchs,
	readMachoMinos,
} from "../lib/macos-session-starter.mjs";
import { signedEntitlements } from "../lib/macos-distribution-verification.mjs";

const STARTUP_DELTA_REPORT_THRESHOLD_MS = 150;
const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");

function sleep(ms) {
	return new Promise((resolve) => setTimeout(resolve, ms));
}

function median(values) {
	const sorted = [...values].sort((a, b) => a - b);
	const mid = Math.floor(sorted.length / 2);
	return sorted.length % 2 === 0 ? Math.round((sorted[mid - 1] + sorted[mid]) / 2) : sorted[mid];
}

function compileWindowWaiter(binPath) {
	const sourcePath = `${binPath}.swift`;
	fs.writeFileSync(
		sourcePath,
		`import CoreGraphics
import Foundation

guard CommandLine.arguments.count == 3,
      let pid = Int32(CommandLine.arguments[1]),
      let timeoutMs = Int(CommandLine.arguments[2]) else {
  FileHandle.standardError.write("usage: wait-window <pid> <timeout-ms>\\n".data(using: .utf8)!)
  exit(2)
}
let start = DispatchTime.now().uptimeNanoseconds
let deadline = start + UInt64(timeoutMs) * 1_000_000
while true {
  if kill(pid, 0) != 0 {
    exit(3)
  }
  let listed = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
  let count = listed.filter {
    ($0[kCGWindowOwnerPID as String] as? Int32) == pid && ($0[kCGWindowLayer as String] as? Int) == 0
  }.count
  if count > 0 {
    let elapsedMs = (DispatchTime.now().uptimeNanoseconds - start) / 1_000_000
    print(elapsedMs)
    exit(0)
  }
  if DispatchTime.now().uptimeNanoseconds >= deadline {
    exit(4)
  }
  usleep(5_000)
}
`,
	);
	execFileSync("xcrun", ["swiftc", "-O", "-o", binPath, sourcePath], { stdio: "inherit" });
}

function stopOwnedRoot(root) {
	spawnSync("sh", [path.join(here, "macos-package-smoke.sh"), "--stop", root], { stdio: "ignore" });
}

function stopProcessGroup(pid) {
	if (!pid) return;
	try {
		process.kill(-pid, "SIGTERM");
	} catch {}
	spawnSync("sleep", ["1"]);
	try {
		process.kill(-pid, "SIGKILL");
	} catch {}
}

async function measureWindowStartupMs(appDir, waiterBin, timeoutMs = 60_000) {
	const info = readBundleInfo(appDir);
	const executable = path.join(appDir, "Contents", "MacOS", info.CFBundleExecutable || "dure");
	const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dure-startup-measure-")));
	const home = path.join(root, "home");
	const dure = path.join(root, "dure");
	const discovery = path.join(root, "discovery");
	const tmp = path.join(root, "tmp");
	for (const dir of [home, dure, discovery, tmp]) {
		fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
	}
	const logPath = path.join(root, "app.log");
	const logFd = fs.openSync(logPath, "w");
	let child;
	let waiter;
	try {
		const env = { ...process.env, HOME: home, DURE_HOME: dure, HMUX_DISCOVERY_ROOT: discovery, TMPDIR: tmp };
		delete env.HMUX_SESSION_ID;
		delete env.HMUX_WORKSPACE_ID;
		const startNs = process.hrtime.bigint();
		child = spawn(executable, [], {
			detached: true,
			stdio: ["ignore", logFd, logFd],
			env,
		});
		const outcome = await new Promise((resolve) => {
			let settled = false;
			const finish = (value) => {
				if (settled) return;
				settled = true;
				resolve(value);
			};
			child.once("exit", (code, signal) => {
				finish({ kind: "app_exit", code, signal });
			});
			waiter = spawn(waiterBin, [String(child.pid), String(timeoutMs)], {
				stdio: ["ignore", "pipe", "pipe"],
			});
			waiter.once("exit", (code, signal) => {
				finish({ kind: "waiter", code, signal });
			});
		});
		const elapsedMs = Number((process.hrtime.bigint() - startNs) / 1_000_000n);
		if (outcome.kind !== "waiter" || outcome.code !== 0) {
			const tail = fs.existsSync(logPath) ? fs.readFileSync(logPath, "utf8").slice(-2000) : "";
			throw new Error(
				`startup measurement failed for ${appDir} (${JSON.stringify(outcome)}): ${tail}`,
			);
		}
		return elapsedMs;
	} finally {
		if (waiter && waiter.exitCode === null && waiter.signalCode === null) {
			try {
				waiter.kill("SIGKILL");
			} catch {}
		}
		fs.closeSync(logFd);
		stopProcessGroup(child?.pid);
		stopOwnedRoot(root);
		fs.rmSync(root, { recursive: true, force: true });
	}
}

async function verifyDamagedAppBehavior(sharedApp) {
	const temp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dure-damaged-check-")));
	try {
		const damagedApp = path.join(temp, "Dure.app");
		execFileSync("ditto", [sharedApp, damagedApp], { stdio: "inherit" });
		const library = path.join(damagedApp, APP_LIBRARY_RELATIVE_PATH);
		fs.rmSync(library);
		const info = readBundleInfo(damagedApp);
		const exe = path.join(damagedApp, "Contents", "MacOS", info.CFBundleExecutable || "dure");

		// 1. Starter-like invocation must exit non-zero immediately without hanging on an alert.
		const starterRun = spawnSync(exe, ["io.hebbian.ade.session-starter.smoke"], {
			encoding: "utf8",
			timeout: 10_000,
		});
		if (starterRun.status !== 1 || !starterRun.stderr.includes("bundled app library is missing")) {
			throw new Error(
				`damaged starter-arg run unexpected: status=${starterRun.status} signal=${starterRun.signal} stderr=${starterRun.stderr}`,
			);
		}

		// 2. Interactive `.app` invocation logs the missing library and displays the damaged-app alert.
		const stderrChunks = [];
		const child = spawn(exe, [], { detached: true, stdio: ["ignore", "pipe", "pipe"] });
		child.stderr.on("data", (chunk) => stderrChunks.push(chunk.toString("utf8")));
		let exited = false;
		child.on("exit", () => {
			exited = true;
		});
		const deadline = Date.now() + 5_000;
		while (!exited && !stderrChunks.join("").includes("bundled app library is missing") && Date.now() < deadline) {
			await sleep(50);
		}
		// Give CFUserNotificationDisplayAlert a moment to stay open on screen.
		await sleep(500);
		const blockedOnAlert = !exited;
		stopProcessGroup(child.pid);
		const stderr = stderrChunks.join("");
		if (!stderr.includes("bundled app library is missing")) {
			throw new Error(`damaged interactive run did not log missing library: ${stderr}`);
		}
		return { starterExitStatus: starterRun.status, interactiveBlockedOnAlert: blockedOnAlert };
	} finally {
		fs.rmSync(temp, { recursive: true, force: true });
	}
}

async function main() {
	const { values } = parseArgs({
		allowPositionals: false,
		options: {
			monolithic: { type: "string" },
			shared: { type: "string" },
			starter: { type: "string" },
			runs: { type: "string", default: "5" },
		},
	});
	const { monolithic, shared, starter } = values;
	const runs = Number.parseInt(values.runs, 10);
	if (!monolithic || !shared || !starter || !Number.isInteger(runs) || runs < 1) {
		throw new Error(
			"usage: macos-shared-app-smoke.mjs --monolithic <Dure.app> --shared <Dure.app> --starter <binary> [--runs 5]",
		);
	}

	const minSystemVersion = readAppMinimumSystemVersion(repoRoot);
	const sharedInfo = readBundleInfo(shared);
	const sharedExe = path.join(shared, "Contents", "MacOS", sharedInfo.CFBundleExecutable || "dure");
	const sharedLibrary = path.join(shared, APP_LIBRARY_RELATIVE_PATH);

	console.log("== 1. Verify shared executable invariants");
	const starterUuid = readBuildUuid(starter);
	const appUuid = readBuildUuid(sharedExe);
	if (appUuid !== starterUuid) {
		throw new Error(`UUID mismatch: app=${appUuid} starter=${starterUuid}`);
	}
	const exeMinos = readMachoMinos(sharedExe);
	const libMinos = readMachoMinos(sharedLibrary);
	if (!macosVersionAtMost(exeMinos, minSystemVersion) || !macosVersionAtMost(libMinos, minSystemVersion)) {
		throw new Error(`minos exceeds ${minSystemVersion}: exe=${exeMinos} lib=${libMinos}`);
	}
	const exeArchs = readMachoArchs(sharedExe);
	const libArchs = readMachoArchs(sharedLibrary);
	if (exeArchs.join(",") !== libArchs.join(",") || exeArchs.join(",") !== "arm64") {
		throw new Error(`unexpected archs: exe=${exeArchs.join(",")} lib=${libArchs.join(",")}`);
	}
	const libEnt = signedEntitlements(sharedLibrary);
	if (Object.keys(libEnt).length > 0) {
		throw new Error(`libdure_app.dylib claims entitlements: ${JSON.stringify(libEnt)}`);
	}
	const exeEnt = signedEntitlements(sharedExe);
	if ("com.apple.security.cs.disable-library-validation" in exeEnt) {
		throw new Error("main executable must not disable library validation");
	}
	execFileSync("codesign", ["--verify", "--deep", "--strict", shared], { stdio: "inherit" });
	console.log(
		`Verified shared executable: UUID=${appUuid} minos=${exeMinos}/${libMinos} (<= ${minSystemVersion}) archs=${exeArchs.join(",")}`,
	);

	console.log("== 2. Run full macOS package smoke on shared-executable Dure.app");
	execFileSync("sh", [path.join(here, "macos-package-smoke.sh"), shared], { stdio: "inherit" });

	console.log(`== 3. Measure window startup time (1 warmup + ${runs} alternating runs each)`);
	const waiterDir = fs.mkdtempSync(path.join(os.tmpdir(), "dure-window-waiter-"));
	const waiterBin = path.join(waiterDir, "wait-window");
	let monolithicSamples = [];
	let sharedSamples = [];
	try {
		compileWindowWaiter(waiterBin);
		// Warm up file caches for both bundles once before timed pairs.
		await measureWindowStartupMs(monolithic, waiterBin);
		await measureWindowStartupMs(shared, waiterBin);
		for (let i = 0; i < runs; i++) {
			if (i % 2 === 0) {
				monolithicSamples.push(await measureWindowStartupMs(monolithic, waiterBin));
				sharedSamples.push(await measureWindowStartupMs(shared, waiterBin));
			} else {
				sharedSamples.push(await measureWindowStartupMs(shared, waiterBin));
				monolithicSamples.push(await measureWindowStartupMs(monolithic, waiterBin));
			}
		}
	} finally {
		fs.rmSync(waiterDir, { recursive: true, force: true });
	}
	const monolithicMedian = median(monolithicSamples);
	const sharedMedian = median(sharedSamples);
	const deltaMs = sharedMedian - monolithicMedian;
	const exceedsThreshold = deltaMs > STARTUP_DELTA_REPORT_THRESHOLD_MS;
	console.log(
		`Startup time to first window: monolithic median=${monolithicMedian}ms [${monolithicSamples.join(",")}] vs shared median=${sharedMedian}ms [${sharedSamples.join(",")}] -> delta=${deltaMs >= 0 ? "+" : ""}${deltaMs}ms`,
	);

	console.log("== 4. Verify damaged-app behavior");
	const damaged = await verifyDamagedAppBehavior(shared);
	console.log(`Damaged-app check passed: ${JSON.stringify(damaged)}`);

	const summaryLines = [
		"### Shared-executable macOS app check",
		"",
		`- **UUID:** \`${appUuid}\` (matches starter)`,
		`- **Minimum macOS (\`minos\`):** executable \`${exeMinos}\`, library \`${libMinos}\` (app minimum \`${minSystemVersion}\`)`,
		`- **Architectures:** \`${exeArchs.join(", ")}\``,
		`- **Package smoke:** window, packaged Dure CLI, backend running, still up after 20 s`,
		`- **Startup time to first window (${runs} alternating runs):** monolithic median \`${monolithicMedian} ms\` (\`${monolithicSamples.join(", ")}\`) vs shared median \`${sharedMedian} ms\` (\`${sharedSamples.join(", ")}\`), delta \`${deltaMs >= 0 ? "+" : ""}${deltaMs} ms\`${exceedsThreshold ? ` (EXCEEDS ${STARTUP_DELTA_REPORT_THRESHOLD_MS} ms threshold)` : ` (within ${STARTUP_DELTA_REPORT_THRESHOLD_MS} ms)`}`,
		`- **Damaged bundle:** starter-arg exit \`${damaged.starterExitStatus}\`, interactive launch blocked on native alert \`${damaged.interactiveBlockedOnAlert}\``,
		"",
	];
	if (process.env.GITHUB_STEP_SUMMARY) {
		fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, summaryLines.join("\n"));
	}
}

main().catch((error) => {
	console.error(error instanceof Error ? error.message : String(error));
	process.exitCode = 1;
});
