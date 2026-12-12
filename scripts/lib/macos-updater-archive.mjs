// The updater archive of an app that changed after Tauri packed it (#1441).
// Tauri packs `Dure.app.tar.gz` and signs it with the updater key, binding
// the app's version; an entitled release signs the app again afterwards, so
// it packs the final app the same way and binds the same version.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { withoutNotarization } from "./macos-notarization.mjs";

/** The version a Tauri updater signature binds in its trusted comment. */
export function signedVersion(signatureFileText) {
	const decoded = Buffer.from(signatureFileText.trim(), "base64").toString("utf8");
	const comment = /^trusted comment: (.*)$/m.exec(decoded)?.[1] ?? "";
	const version = /(?:^|\t)version:([^\t]+)/.exec(comment)?.[1];
	if (!version) throw new Error("macos_updater_signature_unversioned: the updater signature binds no version");
	return version;
}

const field = (header, start, length) => header.toString("utf8", start, start + length).replace(/\0.*$/s, "");

/** The entries of a gzipped tar that are stored sparse, in any of the GNU
 * forms: Tauri's updater unpacks entries with tar-rs, which would write a
 * sparse entry's map instead of the file. */
export function sparseEntries(gzipped) {
	const tar = zlib.gunzipSync(gzipped);
	const found = [];
	for (let offset = 0; offset + 512 <= tar.length; ) {
		const header = tar.subarray(offset, offset + 512);
		if (header.every((byte) => byte === 0)) break;
		const prefix = field(header, 345, 155);
		const name = prefix ? `${prefix}/${field(header, 0, 100)}` : field(header, 0, 100);
		const size = Number.parseInt(field(header, 124, 12).trim() || "0", 8);
		if (!Number.isSafeInteger(size) || size < 0) {
			throw new Error(`macos_updater_archive_unreadable: entry ${name} has no readable size`);
		}
		const type = String.fromCharCode(header[156]);
		const body = tar.subarray(offset + 512, offset + 512 + size).toString("utf8");
		if (type === "S" || /(?:^|\/)GNUSparseFile\./.test(name) || (["x", "g"].includes(type) && /(?:^|\n)\d+ GNU\.sparse\./.test(body))) {
			found.push(name);
		}
		offset += 512 + Math.ceil(size / 512) * 512;
	}
	return found;
}

function run(command, args, options) {
	const result = spawnSync(command, args, { encoding: "utf8", ...options });
	if (result.error || result.status !== 0) {
		throw new Error(`macos_updater_archive_${path.basename(command)}_failed: ${result.error?.message ?? result.stderr.trim()}`);
	}
}

/** Packs `app` into `<app>.tar.gz` beside it, as Tauri does: the bundle's
 * directory at the archive's root, links kept as links, files stored whole,
 * and no extended attributes or AppleDouble files. Then signs it with the
 * updater key from the environment, binding `version`; neither step gets the
 * notarization credentials. Replaces Tauri's archive and signature. */
export function packUpdaterArchive(app, version, { cwd, env = process.env } = {}) {
	const archive = `${app}.tar.gz`;
	const signature = `${archive}.sig`;
	const quiet = withoutNotarization(env);
	fs.rmSync(archive, { force: true });
	fs.rmSync(signature, { force: true });
	run(
		"tar",
		[
			"--no-mac-metadata", "--no-xattrs", "--no-acls", "--no-fflags", "--no-read-sparse",
			"-czf", archive, "-C", path.dirname(app), path.basename(app),
		],
		{ env: { ...quiet, COPYFILE_DISABLE: "1" } },
	);
	const sparse = sparseEntries(fs.readFileSync(archive));
	if (sparse.length > 0) {
		throw new Error(`macos_updater_archive_sparse: the updater can't unpack ${sparse.join(", ")}`);
	}
	run("corepack", ["pnpm", "exec", "tauri", "signer", "sign", "--app-version", version, archive], { cwd, env: quiet });
	const bound = signedVersion(fs.readFileSync(signature, "utf8"));
	if (bound !== version) {
		throw new Error(`macos_updater_signature_version_drift: signed ${bound}, expected ${version}`);
	}
	return { archive, signature };
}
