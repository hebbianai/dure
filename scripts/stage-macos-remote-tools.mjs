#!/usr/bin/env node

// Stages what a Mac needs in order to be an SSH session host: the Hmux runtime
// tree and the Git checkout helper. Only an Apple silicon build can produce
// them, so every other platform leaves the bundle as it was and a Mac host
// then gets a plain "this build does not carry it" refusal.
//
// The tree gets its own `<base>.aarch64-apple-darwin.release` build id rather
// than reusing the app's sidecars. A second Mac can run Dure itself, and the
// desktop activates its sidecar runtime under `versions/<sidecar build id>` in
// the same store an SSH install writes to; one id for both would make the
// immutable store refuse the install on exactly those machines.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { resolveBuiltDureControlPlane } from "./lib/dure-cli-install-paths.mjs";
import {
	isDeveloperIdSigned,
	signMacosExecutables,
} from "./lib/macos-executable-signing.mjs";
import { nativeBuildCommand } from "./lib/native-build-slot.mjs";

const target = "aarch64-apple-darwin";
const helperName = "dure-git-checkout-helper";
const hmuxPrograms = ["hmux", "hmux-runtime"];
const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function run(command, args, options) {
	execFileSync(command, args, { stdio: "inherit", ...options });
}

function requireExecutableFile(pathname, label) {
	let resolved;
	let stat;
	try {
		resolved = fs.realpathSync(pathname);
		stat = fs.statSync(resolved);
	} catch {
		throw new Error(`${label} must be an executable regular file: ${pathname}`);
	}
	if (!stat.isFile() || (process.platform !== "win32" && (stat.mode & 0o111) === 0)) {
		throw new Error(`${label} must be an executable regular file: ${pathname}`);
	}
	return resolved;
}

function listRegularFiles(directory, prefix = "") {
	const files = [];
	for (const entry of fs.readdirSync(path.join(directory, prefix), { withFileTypes: true })) {
		const relative = path.posix.join(prefix, entry.name);
		if (entry.isDirectory()) files.push(...listRegularFiles(directory, relative));
		else if (entry.isFile()) files.push(relative);
		else throw new Error(`prebuilt macOS Hmux tree holds a non-regular file: ${relative}`);
	}
	return files.sort();
}

function stagePrebuiltMacosHmuxTree({ root, sourceDir, identity, isSigned, sign }) {
	const source = path.resolve(root, sourceDir);
	let stat;
	try {
		stat = fs.lstatSync(source);
	} catch {
		throw new Error(`DURE_MACOS_REMOTE_HMUX_DIR must be an existing directory: ${source}`);
	}
	if (!stat.isDirectory()) {
		throw new Error(`DURE_MACOS_REMOTE_HMUX_DIR must be an existing directory: ${source}`);
	}
	const files = listRegularFiles(source);
	if (files.includes(`bin/${helperName}`)) {
		throw new Error(`prebuilt macOS Hmux tree must not carry bin/${helperName}`);
	}
	for (const required of ["install.json", ...hmuxPrograms.map((name) => `bin/${name}`)]) {
		if (!files.includes(required)) {
			throw new Error(`prebuilt macOS Hmux tree is missing ${required}`);
		}
	}
	const manifest = JSON.parse(fs.readFileSync(path.join(source, "install.json"), "utf8"));
	const buildId = typeof manifest?.buildId === "string" ? manifest.buildId.trim() : "";
	if (!buildId) {
		throw new Error("prebuilt macOS Hmux tree install.json names no buildId");
	}
	if (manifest?.targetTriple !== target) {
		throw new Error(`prebuilt macOS Hmux tree targets ${manifest?.targetTriple ?? "unknown"}, expected ${target}`);
	}
	for (const name of hmuxPrograms) {
		if (!fs.readFileSync(path.join(source, "bin", name)).includes(buildId)) {
			throw new Error(`prebuilt macOS Hmux ${name} was not built with its build id ${buildId}`);
		}
	}

	const outputRoot = path.join(root, "src-tauri/resources/hmux-remote");
	const output = path.join(outputRoot, target);
	fs.mkdirSync(outputRoot, { recursive: true });
	const stage = fs.mkdtempSync(path.join(outputRoot, `.stage-${target}.`));
	try {
		for (const file of files) {
			const destination = path.join(stage, file);
			fs.mkdirSync(path.dirname(destination), { recursive: true });
			fs.copyFileSync(path.join(source, file), destination);
			fs.chmodSync(destination, file.startsWith("bin/") ? 0o755 : 0o644);
		}
		if (identity) {
			const unsealed = hmuxPrograms
				.map((name) => path.join(stage, "bin", name))
				.filter((file) => !isSigned(file));
			if (unsealed.length > 0) sign(unsealed, identity);
		}
		if (fs.existsSync(output)) {
			if (!fs.lstatSync(output).isDirectory()) {
				throw new Error(`Hmux remote resource output is not a directory: ${output}`);
			}
			fs.rmSync(output, { recursive: true });
		}
		fs.renameSync(stage, output);
	} finally {
		fs.rmSync(stage, { recursive: true, force: true });
	}
}

export function stageMacosRemoteTools({
	root = repositoryRoot,
	profile = "debug",
	reuseBuiltHelper = false,
	platform = process.platform,
	architecture = process.arch,
	environment = process.env,
	execute = run,
	isSigned = isDeveloperIdSigned,
	sign = signMacosExecutables,
	log = console.log,
} = {}) {
	if (platform !== "darwin" || architecture !== "arm64") {
		log(`Skipping macOS remote tools on ${platform} ${architecture}`);
		return false;
	}

	const identity = environment.APPLE_SIGNING_IDENTITY?.trim() || null;
	const explicitHelper = environment.DURE_CHECKOUT_HELPER_BIN?.trim() || "";
	let helperSource = null;
	if (explicitHelper) {
		helperSource = requireExecutableFile(
			path.resolve(root, explicitHelper),
			"DURE_CHECKOUT_HELPER_BIN",
		);
	} else if (reuseBuiltHelper) {
		helperSource = requireExecutableFile(
			resolveBuiltDureControlPlane({
				cargoTargetDirectory: environment.CARGO_TARGET_DIR,
				command: helperName,
				repositoryRoot: root,
			}),
			`built ${helperName}`,
		);
	}

	const prebuiltHmuxDir = environment.DURE_MACOS_REMOTE_HMUX_DIR?.trim() || "";
	if (prebuiltHmuxDir) {
		stagePrebuiltMacosHmuxTree({
			root,
			sourceDir: prebuiltHmuxDir,
			identity,
			isSigned,
			sign,
		});
	} else {
		execute("sh", ["scripts/stage-hmux-remote-resources.sh", profile], {
			cwd: root,
			env: { ...environment, HMUX_REMOTE_TRIPLES: target },
		});
	}

	if (helperSource === null) {
		// Share crates/dure-app/target natively (no --target split) so standalone
		// builds reuse crates already compiled for this host.
		const helperTargetRoot = environment.CARGO_TARGET_DIR?.trim()
			? path.resolve(root, environment.CARGO_TARGET_DIR.trim())
			: path.join(root, "crates/dure-app/target");
		const buildEnvironment = {
			...environment,
			RUSTUP_TOOLCHAIN: "1.97.1",
			CARGO_TARGET_DIR: helperTargetRoot,
		};
		delete buildEnvironment.CARGO_BUILD_TARGET;
		const build = nativeBuildCommand(
			"cargo",
			[
				"build", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml",
				"--release",
				"--package", "dure-session-runtime", "--bin", helperName,
			],
			{ platform, environment: buildEnvironment },
		);
		execute(build.command, build.args, { cwd: root, env: buildEnvironment });
		helperSource = path.join(helperTargetRoot, "release", helperName);
	}

	if (identity && !prebuiltHmuxDir) {
		// Sealing changes bytes under a build id the immutable store treats as
		// final, so a tree reused from an earlier signed stage is left alone.
		const tree = path.join(root, "src-tauri/resources/hmux-remote", target, "bin");
		const unsealed = hmuxPrograms
			.map((name) => path.join(tree, name))
			.filter((file) => !isSigned(file));
		if (unsealed.length > 0) sign(unsealed, identity);
	}

	const outputRoot = path.join(root, "src-tauri/resources/remote-git-checkout-helper");
	const output = path.join(outputRoot, target);
	fs.mkdirSync(outputRoot, { recursive: true });
	const stage = fs.mkdtempSync(path.join(outputRoot, `.stage-${target}.`));
	try {
		const helper = path.join(stage, helperName);
		fs.copyFileSync(helperSource, helper);
		fs.chmodSync(helper, 0o755);
		// The helper is content-addressed on the host, so a new seal is a new
		// file there rather than a conflict.
		if (identity) sign([helper], identity);
		if (fs.existsSync(output)) {
			if (!fs.lstatSync(output).isDirectory()) {
				throw new Error(`checkout helper output is not a directory: ${output}`);
			}
			fs.rmSync(output, { recursive: true });
		}
		fs.renameSync(stage, output);
	} finally {
		fs.rmSync(stage, { recursive: true, force: true });
	}
	return true;
}

export function parseStageMacosRemoteToolsArgs(args) {
	let profile;
	let reuseBuiltHelper = false;
	for (const arg of args) {
		if (arg === "--reuse-built-helper" && !reuseBuiltHelper) {
			reuseBuiltHelper = true;
		} else if ((arg === "debug" || arg === "release") && profile === undefined) {
			profile = arg;
		} else {
			throw new Error("usage: stage-macos-remote-tools.mjs [debug|release] [--reuse-built-helper]");
		}
	}
	return { profile: profile ?? "debug", reuseBuiltHelper };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	try {
		stageMacosRemoteTools(parseStageMacosRemoteToolsArgs(process.argv.slice(2)));
	} catch (error) {
		console.error(error instanceof Error ? error.message : String(error));
		process.exitCode = 1;
	}
}
