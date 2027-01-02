#!/usr/bin/env node
// Builds and assembles a macOS `Dure.app` that shares one main executable
// (`hmux-session-starter`) with the pre-signed session starter and loads the
// app's own code (`agent_ide_lib`) from `Contents/Frameworks/libdure_app.dylib`
// (#4060, Apple TN3178).
//
// Subcommands:
//   is-shared-source
//   build-starter <output-binary>
//   extract-starter <session-starter.tar> <output-binary>
//   build-library [--config <json-or-path>]... <output-dylib>
//   assemble --app <Dure.app> --starter <binary> --library <dylib>
//            --sign <identity-or--> [--entitlements <plist> --profile <file>]
//   finalize --app <Dure.app> --starter <binary> --library <dylib>
//            --sign <identity> [--entitlements <plist> --profile <file>]
//   telemetry-target <Dure.app>
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import {
	signedEntitlements,
	verifyReleaseEntitlements,
} from "./lib/macos-distribution-verification.mjs";
import { isMachODylib, isMachOExecutable } from "./lib/macos-executable-signing.mjs";
import { notarizeAndStaple, withoutNotarization } from "./lib/macos-notarization.mjs";
import { readEntitlements } from "./lib/macos-provisioning.mjs";
import {
	APP_LIBRARY_RELATIVE_PATH,
	carriesSharedExecutable,
	macosVersionAtMost,
	readAppMinimumSystemVersion,
	readBuildUuid,
	readBundleInfo,
	readMachoArchs,
	readMachoMinos,
} from "./lib/macos-session-starter.mjs";
import { developerIdTeam } from "./lib/macos-signing-readiness.mjs";
import { packUpdaterArchive, signedVersion } from "./lib/macos-updater-archive.mjs";

export const MACOS_SHARED_TARGET = "aarch64-apple-darwin";
export const EXPECTED_ARCHS = Object.freeze(["arm64"]);
export const APP_LIBRARY_INSTALL_NAME = "@executable_path/../Frameworks/libdure_app.dylib";
export const APP_ENTRY_SYMBOL = "_dure_app_run";
const DISABLE_LIBRARY_VALIDATION = "com.apple.security.cs.disable-library-validation";
const UPDATER_KEY_ENV = ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"];

function withoutReleaseSecrets(environment) {
	const cleaned = withoutNotarization(environment);
	for (const key of UPDATER_KEY_ENV) delete cleaned[key];
	return cleaned;
}

function defaultRun(command, args, options = {}) {
	return execFileSync(command, args, {
		encoding: "utf8",
		stdio: ["ignore", "pipe", "inherit"],
		env: withoutReleaseSecrets(options.env ?? process.env),
		...options,
	});
}

function deepMerge(base, overlay) {
	if (!overlay || typeof overlay !== "object" || Array.isArray(overlay)) return overlay;
	const result = base && typeof base === "object" && !Array.isArray(base) ? { ...base } : {};
	for (const [key, value] of Object.entries(overlay)) {
		if (value && typeof value === "object" && !Array.isArray(value)) {
			result[key] = deepMerge(result[key], value);
		} else {
			result[key] = value;
		}
	}
	return result;
}

/** Parses `--config` inputs (JSON object strings or file paths) and merges them
 * in order into a single `TAURI_CONFIG` JSON string, or `null` when empty. */
export function mergeTauriConfigOverlays(overlays = [], root = process.cwd()) {
	if (!overlays || overlays.length === 0) return null;
	let merged = {};
	for (const item of overlays) {
		if (!item) continue;
		const trimmed = item.trim();
		const parsed = trimmed.startsWith("{")
			? JSON.parse(trimmed)
			: JSON.parse(fs.readFileSync(path.resolve(root, trimmed), "utf8"));
		merged = deepMerge(merged, parsed);
	}
	return JSON.stringify(merged);
}

/** Returns the binary inside `appDir` that holds the compiled Rust app code
 * (including `DURE_TELEMETRY_KEY`): `Contents/Frameworks/libdure_app.dylib`
 * for the shared-executable layout, or `Contents/MacOS/<CFBundleExecutable>`
 * for a monolithic bundle. */
export function compiledTelemetryBinary(appDir, { readInfo = readBundleInfo } = {}) {
	const library = path.join(appDir, APP_LIBRARY_RELATIVE_PATH);
	try {
		if (fs.lstatSync(library).isFile()) return library;
	} catch {}
	const info = readInfo(appDir);
	const executable = info.CFBundleExecutable || "dure";
	return path.join(appDir, "Contents", "MacOS", executable);
}

/** Builds `hmux-session-starter` for the app's oldest supported macOS version
 * and copies it to `outputPath`, verifying `minos` and architectures. */
export function buildSharedStarterExecutable({
	root = process.cwd(),
	outputPath,
	env = process.env,
	execute = defaultRun,
	readUuid = readBuildUuid,
	readMinos = readMachoMinos,
	readArchs = readMachoArchs,
} = {}) {
	if (!outputPath) throw new Error("macos_shared_app_output_required");
	const minSystemVersion = readAppMinimumSystemVersion(root);
	execute(
		"cargo",
		[
			"build",
			"--release",
			"--locked",
			"--manifest-path",
			"hmux/Cargo.toml",
			"-p",
			"hmux-session-starter",
			"--target",
			MACOS_SHARED_TARGET,
		],
		{
			cwd: root,
			stdio: "inherit",
			env: {
				...env,
				MACOSX_DEPLOYMENT_TARGET: minSystemVersion,
				CARGO_PROFILE_RELEASE_STRIP: "symbols",
			},
		},
	);
	const starterTargetRoot = env.CARGO_TARGET_DIR
		? path.resolve(root, env.CARGO_TARGET_DIR)
		: path.join(root, "hmux", "target");
	const built = path.join(
		starterTargetRoot,
		MACOS_SHARED_TARGET,
		"release",
		"hmux-session-starter",
	);
	if (!fs.lstatSync(built).isFile() || !isMachOExecutable(built)) {
		throw new Error(`macos_shared_app_starter_invalid: ${built}`);
	}
	const minos = readMinos(built);
	if (!macosVersionAtMost(minos, minSystemVersion)) {
		throw new Error(
			`macos_shared_app_starter_minos_too_new: built ${minos}, app minimum ${minSystemVersion}`,
		);
	}
	const archs = readArchs(built);
	if (archs.join(",") !== EXPECTED_ARCHS.join(",")) {
		throw new Error(
			`macos_shared_app_starter_archs_unexpected: got [${archs.join(",")}], expected [${EXPECTED_ARCHS.join(",")}]`,
		);
	}
	fs.mkdirSync(path.dirname(outputPath), { recursive: true });
	fs.copyFileSync(built, outputPath);
	fs.chmodSync(outputPath, 0o755);
	return { executable: outputPath, uuid: readUuid(outputPath), minos, archs };
}

/** Extracts the shared executable (`Dure.app/Contents/MacOS/Dure`) from a
 * signed `session-starter.tar` archive into `outputPath`, refusing unsafe tar
 * entries or symlinks. */
export function extractStarterExecutable({
	archivePath,
	outputPath,
	execute = defaultRun,
	readUuid = readBuildUuid,
	readMinos = readMachoMinos,
	readArchs = readMachoArchs,
} = {}) {
	if (!archivePath || !outputPath) throw new Error("macos_shared_app_extract_args_required");
	const entries = execute("tar", ["-tf", archivePath])
		.split(/\r?\n/)
		.filter((line) => line.length > 0);
	for (const entry of entries) {
		const normalized = entry.replace(/\/+$/, "");
		const segments = normalized.split("/");
		if (
			entry.startsWith("/") ||
			entry.includes("\\") ||
			segments.includes("..") ||
			(normalized !== "Dure.app" && !normalized.startsWith("Dure.app/"))
		) {
			throw new Error(`macos_shared_app_archive_path_unexpected: ${entry}`);
		}
	}
	const temp = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP || os.tmpdir(), "dure-extract-starter-"));
	try {
		execute("tar", ["-xf", archivePath, "-C", temp, "Dure.app/Contents/MacOS/Dure"]);
		const extracted = path.join(temp, "Dure.app", "Contents", "MacOS", "Dure");
		const stat = fs.lstatSync(extracted);
		if (!stat.isFile() || !isMachOExecutable(extracted)) {
			throw new Error(`macos_shared_app_starter_invalid: ${extracted}`);
		}
		fs.mkdirSync(path.dirname(outputPath), { recursive: true });
		fs.copyFileSync(extracted, outputPath);
		fs.chmodSync(outputPath, 0o755);
		return {
			executable: outputPath,
			uuid: readUuid(outputPath),
			minos: readMinos(outputPath),
			archs: readArchs(outputPath),
		};
	} finally {
		fs.rmSync(temp, { recursive: true, force: true });
	}
}

/** Builds `src-tauri`'s `agent_ide_lib` as a macOS dynamic library (`cdylib`)
 * with embedded frontend assets (`tauri/custom-protocol`), sets its install
 * name to `@executable_path/../Frameworks/libdure_app.dylib`, and copies it to
 * `outputPath`. */
export function buildSharedAppLibrary({
	root = process.cwd(),
	outputPath,
	configOverlays = [],
	env = process.env,
	execute = defaultRun,
	readMinos = readMachoMinos,
	readArchs = readMachoArchs,
	readSymbols = (file) => execute("nm", ["-gU", file]),
} = {}) {
	if (!outputPath) throw new Error("macos_shared_app_library_output_required");
	const minSystemVersion = readAppMinimumSystemVersion(root);
	const mergedConfig = mergeTauriConfigOverlays(configOverlays, root);
	const buildEnv = {
		...env,
		MACOSX_DEPLOYMENT_TARGET: minSystemVersion,
	};
	delete buildEnv.CARGO_BUILD_TARGET;
	if (mergedConfig) {
		buildEnv.TAURI_CONFIG = mergedConfig;
	}
	execute(
		"cargo",
		[
			"rustc",
			"--release",
			"--locked",
			"--manifest-path",
			"src-tauri/Cargo.toml",
			"--lib",
			"--crate-type",
			"cdylib",
			"--features",
			"tauri/custom-protocol",
			"--",
			"-C",
			`link-arg=-Wl,-install_name,${APP_LIBRARY_INSTALL_NAME}`,
		],
		{ cwd: root, stdio: "inherit", env: buildEnv },
	);
	const targetRoot = env.CARGO_TARGET_DIR
		? path.resolve(root, env.CARGO_TARGET_DIR)
		: path.join(root, "src-tauri", "target");
	const built = path.join(targetRoot, "release", "libagent_ide_lib.dylib");
	if (!fs.lstatSync(built).isFile() || !isMachODylib(built)) {
		throw new Error(`macos_shared_app_library_invalid: ${built}`);
	}
	const symbols = readSymbols(built);
	if (!new RegExp(`\\b${APP_ENTRY_SYMBOL}$`, "m").test(symbols)) {
		throw new Error(`macos_shared_app_library_missing_entry: ${APP_ENTRY_SYMBOL}`);
	}
	const minos = readMinos(built);
	if (!macosVersionAtMost(minos, minSystemVersion)) {
		throw new Error(
			`macos_shared_app_library_minos_too_new: built ${minos}, app minimum ${minSystemVersion}`,
		);
	}
	const archs = readArchs(built);
	if (archs.join(",") !== EXPECTED_ARCHS.join(",")) {
		throw new Error(
			`macos_shared_app_library_archs_unexpected: got [${archs.join(",")}], expected [${EXPECTED_ARCHS.join(",")}]`,
		);
	}
	fs.mkdirSync(path.dirname(outputPath), { recursive: true });
	fs.copyFileSync(built, outputPath);
	fs.chmodSync(outputPath, 0o755);
	return { library: outputPath, minos, archs };
}

/** Replaces `appDir`'s main executable with `starterExecutable`, installs
 * `appLibrary` into `Contents/Frameworks/libdure_app.dylib`, signs both, and
 * verifies UUID, `minos`, architectures, entitlements, and signature integrity.
 *
 * When `identity === "-"`, signs ad-hoc without Hardened Runtime (macOS Library
 * Validation requires a matching Developer ID Team ID when `CS_RUNTIME` is set).
 * For a Developer ID identity, signs `libdure_app.dylib` with `--options runtime
 * --timestamp` (never with entitlements) and signs `Dure.app` with `--options
 * runtime,library --timestamp` so kernel Library Validation (`CS_REQUIRE_LV`)
 * stays active even on Macs with SIP disabled. */
export function assembleSharedAppBundle({
	appDir,
	starterExecutable,
	appLibrary,
	identity,
	entitlementsPath = null,
	profilePath = null,
	minimumSystemVersion = null,
	execute = defaultRun,
	readInfo = readBundleInfo,
	readUuid = readBuildUuid,
	readMinos = readMachoMinos,
	readArchs = readMachoArchs,
	readEntitlements = signedEntitlements,
} = {}) {
	if (!appDir || !starterExecutable || !appLibrary || !identity) {
		throw new Error("macos_shared_app_assemble_args_required");
	}
	const isAdHoc = identity === "-";
	if (!isAdHoc && !developerIdTeam(identity)) {
		throw new Error("macos_distribution_developer_id_required");
	}
	if (Boolean(entitlementsPath) !== Boolean(profilePath)) {
		throw new Error("macos_shared_app_entitlements_and_profile_must_pair");
	}
	if (isAdHoc && entitlementsPath) {
		throw new Error("macos_shared_app_adhoc_cannot_carry_entitlements");
	}
	if (!fs.lstatSync(starterExecutable).isFile() || !isMachOExecutable(starterExecutable)) {
		throw new Error(`macos_shared_app_starter_invalid: ${starterExecutable}`);
	}
	if (!fs.lstatSync(appLibrary).isFile() || !isMachODylib(appLibrary)) {
		throw new Error(`macos_shared_app_library_invalid: ${appLibrary}`);
	}

	const info = readInfo(appDir);
	const exeName = info.CFBundleExecutable || "dure";
	const maxMinos = minimumSystemVersion || info.LSMinimumSystemVersion || "11.0";
	const starterUuid = readUuid(starterExecutable);
	const starterMinos = readMinos(starterExecutable);
	const starterArchs = readArchs(starterExecutable);
	const libraryMinos = readMinos(appLibrary);
	const libraryArchs = readArchs(appLibrary);

	if (!macosVersionAtMost(starterMinos, maxMinos)) {
		throw new Error(
			`macos_shared_executable_minos_too_new: starter minos ${starterMinos} exceeds app minimum ${maxMinos}`,
		);
	}
	if (!macosVersionAtMost(libraryMinos, maxMinos)) {
		throw new Error(
			`macos_shared_app_library_minos_too_new: library minos ${libraryMinos} exceeds app minimum ${maxMinos}`,
		);
	}
	if (starterArchs.join(",") !== libraryArchs.join(",")) {
		throw new Error(
			`macos_shared_executable_archs_mismatch: starter [${starterArchs.join(",")}] differs from library [${libraryArchs.join(",")}]`,
		);
	}

	const macosDir = path.join(appDir, "Contents", "MacOS");
	const frameworksDir = path.join(appDir, "Contents", "Frameworks");
	let existingFrameworks = null;
	try {
		existingFrameworks = fs.lstatSync(frameworksDir);
	} catch {}
	if (existingFrameworks && !existingFrameworks.isDirectory()) {
		throw new Error("macos_shared_app_library_invalid: Contents/Frameworks is not a real directory");
	}
	fs.mkdirSync(macosDir, { recursive: true });
	fs.mkdirSync(frameworksDir, { recursive: true });

	const destinationExe = path.join(macosDir, exeName);
	const tempExe = path.join(macosDir, `.${exeName}.stage-${process.pid}`);
	fs.copyFileSync(starterExecutable, tempExe);
	fs.chmodSync(tempExe, 0o755);
	fs.renameSync(tempExe, destinationExe);

	const destinationLibrary = path.join(appDir, APP_LIBRARY_RELATIVE_PATH);
	const tempLibrary = path.join(frameworksDir, `.libdure_app.stage-${process.pid}.dylib`);
	fs.copyFileSync(appLibrary, tempLibrary);
	fs.chmodSync(tempLibrary, 0o755);
	fs.renameSync(tempLibrary, destinationLibrary);

	execute("install_name_tool", ["-id", APP_LIBRARY_INSTALL_NAME, destinationLibrary]);

	if (profilePath) {
		fs.copyFileSync(profilePath, path.join(appDir, "Contents", "embedded.provisionprofile"));
	}

	const librarySignArgs = isAdHoc
		? ["--force", "--sign", "-"]
		: ["--force", "--sign", identity, "--options", "runtime", "--timestamp"];
	const appSignArgs = isAdHoc
		? ["--force", "--sign", "-"]
		: ["--force", "--sign", identity, "--options", "runtime,library", "--timestamp"];
	const runSanitized = (command, args) => execute(command, args);
	runSanitized("codesign", [...librarySignArgs, destinationLibrary]);
	if (entitlementsPath) {
		appSignArgs.push("--entitlements", entitlementsPath);
	}
	appSignArgs.push(appDir);
	runSanitized("codesign", appSignArgs);
	runSanitized("codesign", ["--verify", "--deep", "--strict", appDir]);

	const installedUuid = readUuid(destinationExe);
	if (installedUuid !== starterUuid) {
		throw new Error(
			`macos_shared_executable_uuid_mismatch: app ${installedUuid} differs from starter ${starterUuid}`,
		);
	}
	const installedArchs = readArchs(destinationExe);
	if (installedArchs.join(",") !== starterArchs.join(",")) {
		throw new Error(
			`macos_shared_executable_archs_mismatch: app [${installedArchs.join(",")}] differs from starter [${starterArchs.join(",")}]`,
		);
	}
	const libEntitlements = Object.keys(readEntitlements(destinationLibrary));
	if (libEntitlements.length > 0) {
		throw new Error(
			`macos_shared_executable_library_claims_entitlements: ${libEntitlements.join(", ")}`,
		);
	}
	const mainEntitlements = readEntitlements(destinationExe);
	if (DISABLE_LIBRARY_VALIDATION in mainEntitlements) {
		throw new Error(
			`macos_distribution_library_validation_disabled: ${exeName} claims ${DISABLE_LIBRARY_VALIDATION}`,
		);
	}

	return {
		app: appDir,
		executable: destinationExe,
		library: destinationLibrary,
		uuid: installedUuid,
		minos: starterMinos,
		libraryMinos,
		archs: installedArchs,
	};
}

/** Assembles, signs, verifies entitlements, notarizes/staples, and repacks the
 * signed updater archive for a release `Dure.app` using the shared-executable
 * layout (#4060). Works for both entitled and unentitled releases. */
export function finalizeSharedAppRelease({
	appDir,
	starterExecutable,
	appLibrary,
	identity,
	entitlementsPath = null,
	profilePath = null,
	cwd = process.cwd(),
	env = process.env,
	assemble = assembleSharedAppBundle,
	verifyEntitlements = verifyReleaseEntitlements,
	readEntitlementsFile = readEntitlements,
	notarize = notarizeAndStaple,
	packUpdater = packUpdaterArchive,
	readSignedVersion = signedVersion,
} = {}) {
	if (!appDir?.endsWith(".app") || !starterExecutable || !appLibrary || !identity) {
		throw new Error("macos_shared_app_finalize_args_required");
	}
	if (!developerIdTeam(identity)) {
		throw new Error("macos_distribution_developer_id_required");
	}
	if (Boolean(entitlementsPath) !== Boolean(profilePath)) {
		throw new Error("macos_shared_app_entitlements_and_profile_must_pair");
	}
	// Preserve the exact version Tauri bound into its updater signature.
	const version = readSignedVersion(fs.readFileSync(`${appDir}.tar.gz.sig`, "utf8"));
	const assembled = assemble({
		appDir,
		starterExecutable,
		appLibrary,
		identity,
		entitlementsPath,
		profilePath,
	});
	verifyEntitlements(
		{ app: appDir, executable: assembled.executable },
		profilePath ? { entitlements: readEntitlementsFile(entitlementsPath), profilePath } : null,
	);
	notarize(appDir, withoutUpdaterKey(env));
	const { archive, signature } = packUpdater(appDir, version, { cwd, env });
	return { ...assembled, version, archive, signature };
}

function withoutUpdaterKey(environment) {
	const cleaned = { ...environment };
	for (const key of UPDATER_KEY_ENV) delete cleaned[key];
	return cleaned;
}

function cli(argv) {
	const [command, ...rest] = argv;
	const cwd = process.cwd();
	if (command === "is-shared-source") {
		process.exitCode = carriesSharedExecutable(cwd) ? 0 : 1;
		return;
	}
	if (command === "build-starter") {
		const [outputPath] = rest;
		const built = buildSharedStarterExecutable({ root: cwd, outputPath });
		console.log(`Built shared executable ${built.uuid} (minos ${built.minos}, archs ${built.archs.join(",")}) -> ${built.executable}`);
		return;
	}
	if (command === "extract-starter") {
		const [archivePath, outputPath] = rest;
		const extracted = extractStarterExecutable({ archivePath, outputPath });
		console.log(`Extracted shared executable ${extracted.uuid} (minos ${extracted.minos}, archs ${extracted.archs.join(",")}) -> ${extracted.executable}`);
		return;
	}
	if (command === "build-library") {
		const { values, positionals } = parseArgs({
			args: rest,
			allowPositionals: true,
			options: { config: { type: "string", multiple: true } },
		});
		const [outputPath] = positionals;
		const built = buildSharedAppLibrary({ root: cwd, outputPath, configOverlays: values.config ?? [] });
		console.log(`Built bundled app library (minos ${built.minos}, archs ${built.archs.join(",")}) -> ${built.library}`);
		return;
	}
	if (command === "assemble") {
		const { values } = parseArgs({
			args: rest,
			allowPositionals: false,
			options: {
				app: { type: "string" },
				starter: { type: "string" },
				library: { type: "string" },
				sign: { type: "string" },
				entitlements: { type: "string" },
				profile: { type: "string" },
			},
		});
		const assembled = assembleSharedAppBundle({
			appDir: values.app,
			starterExecutable: values.starter,
			appLibrary: values.library,
			identity: values.sign,
			entitlementsPath: values.entitlements || null,
			profilePath: values.profile || null,
		});
		console.log(
			`Assembled shared-executable app ${assembled.app} (UUID ${assembled.uuid}, minos ${assembled.minos}/${assembled.libraryMinos}, archs ${assembled.archs.join(",")}).`,
		);
		return;
	}
	if (command === "finalize") {
		const { values } = parseArgs({
			args: rest,
			allowPositionals: false,
			options: {
				app: { type: "string" },
				starter: { type: "string" },
				library: { type: "string" },
				sign: { type: "string" },
				entitlements: { type: "string" },
				profile: { type: "string" },
			},
		});
		const finalized = finalizeSharedAppRelease({
			appDir: values.app,
			starterExecutable: values.starter,
			appLibrary: values.library,
			identity: values.sign,
			entitlementsPath: values.entitlements || null,
			profilePath: values.profile || null,
		});
		console.log(
			`Finalized shared-executable ${path.basename(finalized.app)} ${finalized.version} (UUID ${finalized.uuid}, minos ${finalized.minos}/${finalized.libraryMinos}) as ${path.basename(finalized.archive)}.`,
		);
		return;
	}
	if (command === "telemetry-target") {
		const [appDir] = rest;
		if (!appDir) throw new Error("usage: assemble-macos-shared-app.mjs telemetry-target <Dure.app>");
		console.log(compiledTelemetryBinary(appDir));
		return;
	}
	throw new Error(
		"usage: assemble-macos-shared-app.mjs <is-shared-source|build-starter|extract-starter|build-library|assemble|finalize|telemetry-target> ...",
	);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
	try {
		cli(process.argv.slice(2));
	} catch (error) {
		console.error(error instanceof Error ? error.message : String(error));
		process.exitCode = 1;
	}
}
