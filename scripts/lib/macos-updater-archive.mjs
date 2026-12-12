// The updater archive of an app that changed after Tauri packed it (#1441).
// Tauri packs `Dure.app.tar.gz` and signs it with the updater key, binding
// the app's version; an entitled release signs the app again afterwards, so
// it packs the final app the same way and binds the same version.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

/** The version a Tauri updater signature binds in its trusted comment. */
export function signedVersion(signatureFileText) {
	const decoded = Buffer.from(signatureFileText.trim(), "base64").toString("utf8");
	const comment = /^trusted comment: (.*)$/m.exec(decoded)?.[1] ?? "";
	const version = /(?:^|\t)version:([^\t]+)/.exec(comment)?.[1];
	if (!version) throw new Error("macos_updater_signature_unversioned: the updater signature binds no version");
	return version;
}

function run(command, args, options) {
	const result = spawnSync(command, args, { encoding: "utf8", ...options });
	if (result.error || result.status !== 0) {
		throw new Error(`macos_updater_archive_${path.basename(command)}_failed: ${result.error?.message ?? result.stderr.trim()}`);
	}
}

/** Packs `app` into `<app>.tar.gz` beside it, as Tauri does: the bundle's
 * directory at the archive's root, links kept as links, and no extended
 * attributes or AppleDouble files. Then signs it with the updater key from the
 * environment, binding `version`. Replaces Tauri's archive and signature. */
export function packUpdaterArchive(app, version, { cwd, env = process.env } = {}) {
	const archive = `${app}.tar.gz`;
	const signature = `${archive}.sig`;
	fs.rmSync(archive, { force: true });
	fs.rmSync(signature, { force: true });
	run(
		"tar",
		["--no-mac-metadata", "--no-xattrs", "--no-acls", "--no-fflags", "-czf", archive, "-C", path.dirname(app), path.basename(app)],
		{ env: { ...env, COPYFILE_DISABLE: "1" } },
	);
	run("corepack", ["pnpm", "exec", "tauri", "signer", "sign", "--app-version", version, archive], { cwd, env });
	const bound = signedVersion(fs.readFileSync(signature, "utf8"));
	if (bound !== version) {
		throw new Error(`macos_updater_signature_version_drift: signed ${bound}, expected ${version}`);
	}
	return { archive, signature };
}
