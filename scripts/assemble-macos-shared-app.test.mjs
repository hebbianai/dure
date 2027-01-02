import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
	APP_ENTRY_SYMBOL,
	APP_LIBRARY_INSTALL_NAME,
	assembleSharedAppBundle,
	buildSharedAppLibrary,
	buildSharedStarterExecutable,
	compiledTelemetryBinary,
	extractStarterExecutable,
	finalizeSharedAppRelease,
	mergeTauriConfigOverlays,
} from "./assemble-macos-shared-app.mjs";

const DEV_ID = "Developer ID Application: Example Team (8L5WFHS4F9)";
const UUID_A = "11111111-2222-3333-4444-5555555555AA";
const UUID_B = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";

let root;

function writeMachO(file, filetype = 2, payload = "") {
	fs.mkdirSync(path.dirname(file), { recursive: true });
	const header = Buffer.alloc(32);
	header.writeUInt32LE(0xfeedfacf, 0);
	header.writeUInt32LE(filetype, 12); // 2 = MH_EXECUTE, 6 = MH_DYLIB
	fs.writeFileSync(file, Buffer.concat([header, Buffer.from(payload)]), { mode: 0o755 });
}

beforeEach(() => {
	root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-shared-app-test-"));
});

afterEach(() => {
	fs.rmSync(root, { recursive: true, force: true });
});

test("merges JSON string and file Tauri config overlays in order", () => {
	const file = path.join(root, "overlay.json");
	fs.writeFileSync(file, JSON.stringify({ bundle: { macOS: { files: { MacOS: "macos-package" } }, active: true } }));
	const merged = JSON.parse(
		mergeTauriConfigOverlays(
			[file, '{"bundle":{"createUpdaterArtifacts":false,"macOS":{"minimumSystemVersion":"11.0"}}}'],
			root,
		),
	);
	expect(merged).toEqual({
		bundle: {
			active: true,
			createUpdaterArtifacts: false,
			macOS: { files: { MacOS: "macos-package" }, minimumSystemVersion: "11.0" },
		},
	});
	expect(mergeTauriConfigOverlays([], root)).toBeNull();
});

test("compiledTelemetryBinary selects libdure_app.dylib when present and main executable otherwise", () => {
	const app = path.join(root, "Dure.app");
	writeMachO(path.join(app, "Contents/MacOS/dure"), 2);
	expect(compiledTelemetryBinary(app, { readInfo: () => ({ CFBundleExecutable: "dure" }) })).toBe(
		path.join(app, "Contents/MacOS/dure"),
	);
	const lib = path.join(app, "Contents/Frameworks/libdure_app.dylib");
	writeMachO(lib, 6);
	expect(compiledTelemetryBinary(app, { readInfo: () => ({ CFBundleExecutable: "dure" }) })).toBe(lib);
});

test("buildSharedStarterExecutable builds with app minimumSystemVersion and checks minos and archs", () => {
	const sourceRoot = path.join(root, "repo");
	fs.mkdirSync(path.join(sourceRoot, "src-tauri"), { recursive: true });
	fs.writeFileSync(
		path.join(sourceRoot, "src-tauri/tauri.macos.conf.json"),
		JSON.stringify({ bundle: { macOS: { minimumSystemVersion: "11.0" } } }),
	);
	const targetDir = path.join(root, "target");
	const builtBin = path.join(targetDir, "aarch64-apple-darwin/release/hmux-session-starter");
	const outBin = path.join(root, "out/starter");
	const calls = [];
	const execute = (command, args, options) => {
		calls.push({ command, args, env: options.env });
		writeMachO(builtBin, 2, "starter");
		return "";
	};
	const result = buildSharedStarterExecutable({
		root: sourceRoot,
		outputPath: outBin,
		env: { CARGO_TARGET_DIR: targetDir },
		execute,
		readUuid: () => UUID_A,
		readMinos: () => "11.0",
		readArchs: () => ["arm64"],
	});
	expect(result).toEqual({ executable: outBin, uuid: UUID_A, minos: "11.0", archs: ["arm64"] });
	expect(calls[0].command).toBe("cargo");
	expect(calls[0].args).toContain("--release");
	expect(calls[0].env.MACOSX_DEPLOYMENT_TARGET).toBe("11.0");

	expect(() =>
		buildSharedStarterExecutable({
			root: sourceRoot,
			outputPath: outBin,
			env: { CARGO_TARGET_DIR: targetDir },
			execute,
			readUuid: () => UUID_A,
			readMinos: () => "15.0",
			readArchs: () => ["arm64"],
		}),
	).toThrow("macos_shared_app_starter_minos_too_new");

	expect(() =>
		buildSharedStarterExecutable({
			root: sourceRoot,
			outputPath: outBin,
			env: { CARGO_TARGET_DIR: targetDir },
			execute,
			readUuid: () => UUID_A,
			readMinos: () => "11.0",
			readArchs: () => ["x86_64"],
		}),
	).toThrow("macos_shared_app_starter_archs_unexpected");
});

test("buildSharedAppLibrary builds cdylib with custom-protocol and verifies _dure_app_run, minos, and archs", () => {
	const sourceRoot = path.join(root, "repo");
	fs.mkdirSync(path.join(sourceRoot, "src-tauri"), { recursive: true });
	fs.writeFileSync(
		path.join(sourceRoot, "src-tauri/tauri.macos.conf.json"),
		JSON.stringify({ bundle: { macOS: { minimumSystemVersion: "11.0" } } }),
	);
	const targetDir = path.join(root, "target");
	const builtLib = path.join(targetDir, "release/libagent_ide_lib.dylib");
	const outLib = path.join(root, "out/libdure_app.dylib");
	const calls = [];
	const execute = (command, args, options) => {
		calls.push({ command, args, env: options.env });
		writeMachO(builtLib, 6, "app-lib");
		return "";
	};
	const result = buildSharedAppLibrary({
		root: sourceRoot,
		outputPath: outLib,
		configOverlays: ['{"bundle":{"createUpdaterArtifacts":false}}'],
		env: { CARGO_TARGET_DIR: targetDir },
		execute,
		readMinos: () => "11.0",
		readArchs: () => ["arm64"],
		readSymbols: () => `0000000000001000 T ${APP_ENTRY_SYMBOL}\n`,
	});
	expect(result).toEqual({ library: outLib, minos: "11.0", archs: ["arm64"] });
	expect(calls[0].args).toEqual(
		expect.arrayContaining([
			"rustc",
			"--release",
			"--locked",
			"--lib",
			"--crate-type",
			"cdylib",
			"--features",
			"tauri/custom-protocol",
			`link-arg=-Wl,-install_name,${APP_LIBRARY_INSTALL_NAME}`,
		]),
	);
	expect(calls[0].env.MACOSX_DEPLOYMENT_TARGET).toBe("11.0");
	expect(calls[0].env.TAURI_CONFIG).toBe('{"bundle":{"createUpdaterArtifacts":false}}');

	expect(() =>
		buildSharedAppLibrary({
			root: sourceRoot,
			outputPath: outLib,
			env: { CARGO_TARGET_DIR: targetDir },
			execute,
			readMinos: () => "11.0",
			readArchs: () => ["arm64"],
			readSymbols: () => "0000000000001000 T _other_symbol\n",
		}),
	).toThrow("macos_shared_app_library_missing_entry");
});

test("extractStarterExecutable unpacks Dure.app/Contents/MacOS/Dure and refuses unsafe archive paths", () => {
	const stage = path.join(root, "stage");
	writeMachO(path.join(stage, "Dure.app/Contents/MacOS/Dure"), 2, "starter-bytes");
	const archive = path.join(root, "session-starter.tar");
	execFileSync("tar", ["-cf", archive, "-C", stage, "Dure.app"]);
	const out = path.join(root, "extracted/starter");
	const result = extractStarterExecutable({
		archivePath: archive,
		outputPath: out,
		readUuid: () => UUID_A,
		readMinos: () => "11.0",
		readArchs: () => ["arm64"],
	});
	expect(result).toEqual({ executable: out, uuid: UUID_A, minos: "11.0", archs: ["arm64"] });
	expect(fs.readFileSync(out).includes(Buffer.from("starter-bytes"))).toBe(true);

	expect(() =>
		extractStarterExecutable({
			archivePath: archive,
			outputPath: out,
			execute: () => "../escape\n",
		}),
	).toThrow("macos_shared_app_archive_path_unexpected");
});

test("assembleSharedAppBundle installs starter + dylib, signs in order, and verifies UUID, minos, archs, and entitlements", () => {
	const appDir = path.join(root, "Dure.app");
	fs.mkdirSync(path.join(appDir, "Contents/MacOS"), { recursive: true });
	const starter = path.join(root, "starter");
	const library = path.join(root, "libagent_ide_lib.dylib");
	const profile = path.join(root, "profile.provisionprofile");
	const entitlements = path.join(root, "entitlements.plist");
	writeMachO(starter, 2, "shared-main");
	writeMachO(library, 6, "app-dylib");
	fs.writeFileSync(profile, "profile-bytes");
	fs.writeFileSync(entitlements, "<plist/>");

	const calls = [];
	const execute = vi.fn((command, args) => {
		calls.push([command, args]);
		return "";
	});
	const result = assembleSharedAppBundle({
		appDir,
		starterExecutable: starter,
		appLibrary: library,
		identity: DEV_ID,
		entitlementsPath: entitlements,
		profilePath: profile,
		execute,
		readInfo: () => ({ CFBundleExecutable: "dure", LSMinimumSystemVersion: "11.0" }),
		readUuid: () => UUID_A,
		readMinos: () => "11.0",
		readArchs: () => ["arm64"],
		readEntitlements: () => ({}),
	});

	expect(result.uuid).toBe(UUID_A);
	expect(fs.readFileSync(path.join(appDir, "Contents/MacOS/dure")).equals(fs.readFileSync(starter))).toBe(true);
	expect(fs.readFileSync(path.join(appDir, "Contents/Frameworks/libdure_app.dylib")).equals(fs.readFileSync(library))).toBe(true);
	expect(fs.readFileSync(path.join(appDir, "Contents/embedded.provisionprofile"), "utf8")).toBe("profile-bytes");

	// Order: install_name_tool -> codesign dylib (runtime, no entitlements) -> codesign app (runtime,library + entitlements) -> codesign verify.
	expect(calls.map(([cmd]) => cmd)).toEqual(["install_name_tool", "codesign", "codesign", "codesign"]);
	expect(calls[1][1]).not.toContain("--entitlements");
	expect(calls[1][1]).toContain("--options");
	expect(calls[1][1]).toContain("runtime");
	expect(calls[2][1]).toContain("--options");
	expect(calls[2][1]).toContain("runtime,library");
	expect(calls[2][1]).toContain("--entitlements");
	expect(calls[3][1]).toEqual(["--verify", "--deep", "--strict", appDir]);
});

test("assembleSharedAppBundle signs ad-hoc without runtime flag and rejects UUID/minos/arch/entitlement violations", () => {
	const appDir = path.join(root, "Dure.app");
	fs.mkdirSync(path.join(appDir, "Contents/MacOS"), { recursive: true });
	const starter = path.join(root, "starter");
	const library = path.join(root, "libagent_ide_lib.dylib");
	writeMachO(starter, 2, "shared-main");
	writeMachO(library, 6, "app-dylib");

	const calls = [];
	assembleSharedAppBundle({
		appDir,
		starterExecutable: starter,
		appLibrary: library,
		identity: "-",
		execute: (cmd, args) => {
			calls.push([cmd, args]);
			return "";
		},
		readInfo: () => ({ CFBundleExecutable: "dure", LSMinimumSystemVersion: "11.0" }),
		readUuid: () => UUID_A,
		readMinos: () => "11.0",
		readArchs: () => ["arm64"],
		readEntitlements: () => ({}),
	});
	expect(calls[1][1]).toEqual(["--force", "--sign", "-", path.join(appDir, "Contents/Frameworks/libdure_app.dylib")]);
	expect(calls[2][1]).toEqual(["--force", "--sign", "-", appDir]);

	const baseOpts = {
		appDir,
		starterExecutable: starter,
		appLibrary: library,
		identity: "-",
		execute: () => "",
		readInfo: () => ({ CFBundleExecutable: "dure", LSMinimumSystemVersion: "11.0" }),
		readUuid: () => UUID_A,
		readMinos: () => "11.0",
		readArchs: () => ["arm64"],
		readEntitlements: () => ({}),
	};
	expect(() => assembleSharedAppBundle({ ...baseOpts, identity: "Apple Development: X (8L5WFHS4F9)" })).toThrow(
		"macos_distribution_developer_id_required",
	);
	expect(() =>
		assembleSharedAppBundle({ ...baseOpts, readMinos: (file) => (file === starter ? "15.0" : "11.0") }),
	).toThrow("macos_shared_executable_minos_too_new");
	expect(() =>
		assembleSharedAppBundle({ ...baseOpts, readArchs: (file) => (file === starter ? ["arm64"] : ["x86_64"]) }),
	).toThrow("macos_shared_executable_archs_mismatch");
	expect(() =>
		assembleSharedAppBundle({ ...baseOpts, readUuid: (file) => (file === starter ? UUID_A : UUID_B) }),
	).toThrow("macos_shared_executable_uuid_mismatch");
	expect(() =>
		assembleSharedAppBundle({
			...baseOpts,
			readEntitlements: (file) => (file.endsWith(".dylib") ? { "com.apple.security.cs.allow-jit": true } : {}),
		}),
	).toThrow("macos_shared_executable_library_claims_entitlements");
	expect(() =>
		assembleSharedAppBundle({
			...baseOpts,
			readEntitlements: (file) =>
				file.endsWith("/dure") ? { "com.apple.security.cs.disable-library-validation": true } : {},
		}),
	).toThrow("macos_distribution_library_validation_disabled");
});

test("finalizeSharedAppRelease assembles, checks entitlements, notarizes, and repacks updater archive for entitled and unentitled builds", () => {
	const appDir = path.join(root, "Dure.app");
	fs.mkdirSync(path.join(appDir, "Contents/MacOS"), { recursive: true });
	const starter = path.join(root, "starter");
	const library = path.join(root, "libdure_app.dylib");
	const profile = path.join(root, "profile.provisionprofile");
	const entitlements = path.join(root, "entitlements.plist");
	writeMachO(starter, 2, "shared-main");
	writeMachO(library, 6, "app-dylib");
	fs.writeFileSync(profile, "profile-bytes");
	fs.writeFileSync(entitlements, "<plist/>");
	fs.writeFileSync(`${appDir}.tar.gz.sig`, "sig-payload");

	for (const entitled of [true, false]) {
		const order = [];
		const result = finalizeSharedAppRelease({
			appDir,
			starterExecutable: starter,
			appLibrary: library,
			identity: DEV_ID,
			entitlementsPath: entitled ? entitlements : null,
			profilePath: entitled ? profile : null,
			cwd: root,
			env: { APPLE_ID: "test@example.com" },
			readSignedVersion: (sig) => {
				order.push(["signedVersion", sig]);
				return "0.3.173";
			},
			assemble: (opts) => {
				order.push(["assemble", Boolean(opts.entitlementsPath), Boolean(opts.profilePath)]);
				return {
					app: appDir,
					executable: path.join(appDir, "Contents/MacOS/dure"),
					library: path.join(appDir, "Contents/Frameworks/libdure_app.dylib"),
					uuid: UUID_A,
					minos: "11.0",
					libraryMinos: "11.0",
					archs: ["arm64"],
				};
			},
			readEntitlementsFile: () => ({ "keychain-access-groups": ["8L5WFHS4F9.io.hebbian.ade"] }),
			verifyEntitlements: (_assets, expected) => {
				order.push(["verifyEntitlements", expected ? Object.keys(expected.entitlements) : null]);
			},
			notarize: (app) => {
				order.push(["notarize", app]);
			},
			packUpdater: (app, version) => {
				order.push(["packUpdater", app, version]);
				return { archive: `${app}.tar.gz`, signature: `${app}.tar.gz.sig` };
			},
		});

		expect(result.version).toBe("0.3.173");
		expect(result.uuid).toBe(UUID_A);
		expect(order).toEqual([
			["signedVersion", "sig-payload"],
			["assemble", entitled, entitled],
			["verifyEntitlements", entitled ? ["keychain-access-groups"] : null],
			["notarize", appDir],
			["packUpdater", appDir, "0.3.173"],
		]);
	}

	expect(() =>
		finalizeSharedAppRelease({
			appDir,
			starterExecutable: starter,
			appLibrary: library,
			identity: "-",
		}),
	).toThrow("macos_distribution_developer_id_required");
});

test("CLI is-shared-source and default root operate on process.cwd() (release source/) rather than script directory", () => {
	const separateSource = path.join(root, "source");
	fs.mkdirSync(path.join(separateSource, "src-tauri/src"), { recursive: true });
	fs.writeFileSync(
		path.join(separateSource, "src-tauri/tauri.macos.conf.json"),
		JSON.stringify({ bundle: { macOS: { files: { "Resources/resources/session-starter": "resources/session-starter" } } } }),
	);
	fs.writeFileSync(
		path.join(separateSource, "src-tauri/src/lib.rs"),
		'#[no_mangle]\npub extern "C" fn dure_app_run() {}\n',
	);
	const script = path.resolve(import.meta.dirname, "assemble-macos-shared-app.mjs");
	// Without src-tauri/Info.plist (PR 1 shape), is-shared-source exits 1 even though workflow repo has it.
	expect(() => execFileSync(process.execPath, [script, "is-shared-source"], { cwd: separateSource })).toThrow();
	fs.writeFileSync(
		path.join(separateSource, "src-tauri/Info.plist"),
		"<plist version=\"1.0\"><dict><key>NSLocalNetworkUsageDescription</key><string>Local</string></dict></plist>",
	);
	expect(() => execFileSync(process.execPath, [script, "is-shared-source"], { cwd: separateSource })).not.toThrow();

	// Default root in buildSharedAppLibrary follows process.cwd() (separate source checkout).
	const prevCwd = process.cwd();
	try {
		process.chdir(separateSource);
		const builtLib = path.join(separateSource, "src-tauri/target/release/libagent_ide_lib.dylib");
		const outLib = path.join(root, "out/cwd-lib.dylib");
		let observedCwd = null;
		buildSharedAppLibrary({
			outputPath: outLib,
			env: {},
			execute: (_cmd, _args, opts) => {
				observedCwd = opts.cwd;
				writeMachO(builtLib, 6, "cwd");
				return "";
			},
			readMinos: () => "11.0",
			readArchs: () => ["arm64"],
			readSymbols: () => `0000000000001000 T ${APP_ENTRY_SYMBOL}\n`,
		});
		expect(fs.realpathSync(observedCwd)).toBe(fs.realpathSync(separateSource));
	} finally {
		process.chdir(prevCwd);
	}
});
