import { execFileSync } from "node:child_process";
import {
	appendFileSync,
	mkdtempSync,
	mkdirSync,
	readFileSync,
	realpathSync,
	rmSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, expect, test } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
	applyReleaseBookkeeping,
	planReleaseBookkeeping,
} from "./lib/release-bookkeeping.mjs";
import {
	RELEASE_CANDIDATE_FILES,
	RELEASE_CARGO_INVENTORY_PATH,
	RELEASE_CARGO_WORKSPACES,
} from "./lib/release-candidate.mjs";
import { VERSION_FILES, writeVersion } from "./lib/release-version.mjs";
import { runReleaseBookkeeping } from "./release-bookkeeping.mjs";

const roots = [];
afterEach(() => {
	for (const root of roots.splice(0))
		rmSync(root, { recursive: true, force: true });
});
const git = (root, ...args) =>
	execFileSync("git", ["-c", "core.hooksPath=/dev/null", ...args], {
		cwd: root,
		encoding: "utf8",
		env: withoutLocalGitOverrides(),
		stdio: ["ignore", "pipe", "pipe"],
	}).trim();
// A crate main renames after a tag's source was cut, as #1161 did after
// v0.2.87's.
const RENAMED_AFTER_TAG = { "hmux-runtime": "hmux-runtime-renamed" };
const renamedWorkspaces = (names) =>
	RELEASE_CARGO_WORKSPACES.map((workspace) => ({
		...workspace,
		versionedPackages: workspace.versionedPackages.map(
			(name) => names[name] ?? name,
		),
	}));
// Tags through v0.2.87 declared the inventory as a literal in this module.
const legacyInventoryModule = (workspaces) =>
	'import { execFileSync } from "node:child_process";\n\n' +
	"export const RELEASE_CARGO_WORKSPACES = [\n" +
	workspaces
		.map(
			({ manifestPath, lockPath, versionedPackages }) =>
				`  {\n    manifestPath: "${manifestPath}",\n    lockPath: "${lockPath}",\n` +
				`    versionedPackages: [\n${versionedPackages.map((name) => `      "${name}",\n`).join("")}    ],\n  },\n`,
		)
		.join("") +
	"];\n\nexport const RELEASE_CANDIDATE_FILES = [];\n";
const inventoryFiles = {
	json: (workspaces) => [
		RELEASE_CARGO_INVENTORY_PATH,
		JSON.stringify(workspaces, null, 2),
	],
	legacy: (workspaces) => [
		"scripts/lib/release-candidate.mjs",
		legacyInventoryModule(workspaces),
	],
	none: () => [],
};
function writeCargoInventory(root, workspaces, inventory) {
	const [path, body] = inventoryFiles[inventory](workspaces);
	if (path) {
		mkdirSync(dirname(join(root, path)), { recursive: true });
		writeFileSync(join(root, path), body);
	}
	for (const { lockPath, versionedPackages } of workspaces) {
		mkdirSync(dirname(join(root, lockPath)), { recursive: true });
		writeFileSync(
			join(root, lockPath),
			"version = 4\n" +
				versionedPackages
					.map(
						(name) =>
							'\n[[package]]\nname = "' + name + '"\nversion = "0.2.4"\n',
					)
					.join(""),
		);
	}
}
/** `renamed` maps main's crate names to the names the tag's source used, and
 * `inventory` picks how that source declares its Cargo inventory. */
function fixture({
	corrupt = false,
	renamed = {},
	inventory = "json",
	// The tag's version, and a published release between it and its source (#1598).
	version = "0.2.5",
	between = null,
} = {}) {
	const root = mkdtempSync(join(tmpdir(), "bookkeeping-"));
	roots.push(root);
	git(root, "init", "-b", "main");
	git(root, "config", "user.name", "Release fixture");
	git(root, "config", "user.email", "release@example.test");
	git(root, "config", "commit.gpgSign", "false");
	for (const file of VERSION_FILES) {
		const body =
			file.kind === "json"
				? '{"version":"0.2.4","name":"original"}\n'
				: (file.kind === "cargo-package"
						? "[package]"
						: "[workspace.package]") + '\nversion = "0.2.4"\n';
		mkdirSync(dirname(join(root, file.path)), { recursive: true });
		writeFileSync(join(root, file.path), body);
	}
	writeCargoInventory(root, renamedWorkspaces(renamed), inventory);
	git(root, "add", ".");
	git(root, "commit", "-m", "source");
	const parent = git(root, "rev-parse", "HEAD");
	for (const file of VERSION_FILES) writeVersion(file, version, root);
	for (const { lockPath } of RELEASE_CARGO_WORKSPACES)
		writeFileSync(
			join(root, lockPath),
			readFileSync(join(root, lockPath), "utf8").replaceAll(
				'"0.2.4"',
				`"${version}"`,
			),
		);
	if (corrupt)
		writeFileSync(
			join(root, "package.json"),
			`{"version":"${version}","name":"foreign"}\n`,
		);
	git(root, "add", ".");
	git(root, "commit", "-m", `release: v${version}`);
	const tagSha = git(root, "rev-parse", "HEAD");
	git(root, "tag", `v${version}`);
	if (between) git(root, "tag", `v${between}`, parent);
	// A new fixture branch models newer main, not a destructive reset.
	git(root, "switch", "-c", "new-main", parent);
	writeFileSync(
		join(root, "package.json"),
		'{"version":"0.2.4","name":"NEWER MAIN"}\n',
	);
	writeCargoInventory(root, RELEASE_CARGO_WORKSPACES, "json");
	git(root, "add", ".");
	git(root, "commit", "-m", "newer product changes");
	return { root, tag: `v${version}`, tagSha };
}

test("plans without writes, then applies only version fields while preserving newer main", () => {
	const input = fixture();
	const plan = planReleaseBookkeeping(input);
	expect(plan.files).toHaveLength(7);
	expect(git(input.root, "status", "--porcelain")).toBe("");
	applyReleaseBookkeeping(plan);
	expect(
		JSON.parse(readFileSync(join(input.root, "package.json"), "utf8")),
	).toEqual({ version: "0.2.5", name: "NEWER MAIN" });
	const diff = git(input.root, "diff", "--numstat")
		.split("\n")
		.map((line) => line.split("\t").map(Number));
	// The five version fields and the three programs' lock entries (#2866).
	expect(diff.reduce((sum, row) => sum + row[0], 0)).toBe(8);
	expect(diff.reduce((sum, row) => sum + row[1], 0)).toBe(8);
});

test("reconciles a release that stepped from a published release main had not reconciled (#1598)", () => {
	// Source at 0.2.4, v0.2.5 published but not on main yet, so the release took 0.2.6.
	const input = fixture({ version: "0.2.6", between: "0.2.5" });
	const plan = planReleaseBookkeeping({ ...input, releaseTags: ["v0.2.5", "v0.2.6"] });
	expect(plan).toMatchObject({ currentVersion: "0.2.4", version: "0.2.6" });
	applyReleaseBookkeeping(plan);
	expect(
		JSON.parse(readFileSync(join(input.root, "package.json"), "utf8")),
	).toEqual({ version: "0.2.6", name: "NEWER MAIN" });
	// Without a release between them, the same step is no release transition.
	expect(() =>
		planReleaseBookkeeping({ ...fixture({ version: "0.2.6" }), releaseTags: ["v0.2.6"] }),
	).toThrow("release_bookkeeping_transition_invalid");
	// Only the canonical repository's tags count: a tag of this checkout alone,
	// a prerelease tag or one outside the range is no release between.
	for (const releaseTags of [[], ["v0.2.5-rc.1"], ["v0.2.3", "v0.2.7"], ["mobile-v0.2.5"]])
		expect(() =>
			planReleaseBookkeeping({ ...fixture({ version: "0.2.6", between: "0.2.5" }), releaseTags }),
		).toThrow("release_bookkeeping_transition_invalid");
});

test("refuses a tag containing even one non-version byte and never adopts that file", () => {
	const input = fixture({ corrupt: true });
	expect(() => planReleaseBookkeeping(input)).toThrow(
		"release_bookkeeping_tag_body_changed",
	);
	expect(git(input.root, "status", "--porcelain")).toBe("");
});

test.each(["json", "legacy"])(
	"validates the tag with the crate inventory its %s source declares after main renamed a crate",
	(inventory) => {
		const input = fixture({ renamed: RENAMED_AFTER_TAG, inventory });
		const plan = planReleaseBookkeeping(input);
		expect(plan.files.map((file) => file.path)).toContain("hmux/Cargo.lock");
		applyReleaseBookkeeping(plan);
		const lock = readFileSync(join(input.root, "hmux/Cargo.lock"), "utf8");
		expect(lock).toContain('name = "hmux-runtime"\nversion = "0.2.5"');
		expect(lock).not.toContain("hmux-runtime-renamed");
	},
);

test("refuses a tag whose source declares no crate inventory", () => {
	const input = fixture({ inventory: "none" });
	expect(() => planReleaseBookkeeping(input)).toThrow(
		"release_cargo_inventory_missing",
	);
});

test("refuses a mismatched immutable SHA", () => {
	expect(() =>
		planReleaseBookkeeping({ ...fixture(), tagSha: "0".repeat(40) }),
	).toThrow("release_bookkeeping_tag_mismatch");
});

test("does not overwrite WIP added after planning", () => {
	const input = fixture();
	const plan = planReleaseBookkeeping(input);
	writeFileSync(join(input.root, "notes.txt"), "user work");
	expect(() => applyReleaseBookkeeping(plan)).toThrow(
		"release_bookkeeping_clean_unchanged_checkout_required",
	);
	expect(
		JSON.parse(readFileSync(join(input.root, "package.json"), "utf8")).version,
	).toBe("0.2.4");
});

/** A bare repository standing in for the canonical one: it holds only the
 * reserved tag, so the CLI must not trust a local-only ref. */
function reserve(input) {
	const remote = mkdtempSync(join(tmpdir(), "bookkeeping-remote-"));
	roots.push(remote);
	git(remote, "init", "--bare");
	git(input.root, "push", remote, `refs/tags/${input.tag}`);
	return remote;
}
const quiet = (input, remote, options = {}) => ({
	cwd: input.root,
	remote,
	regenerateLocks: () => {
		throw new Error("Cargo must not run");
	},
	publishedReleaseTags: () => [],
	reservedTagCheck: () => "no release run's record names it",
	log: () => {},
	...options,
});

test("the CLI dry run reports the reserved transition without writing", () => {
	const input = fixture();
	const lines = [];
	const description = runReleaseBookkeeping(
		[input.tag],
		quiet(input, reserve(input), { log: (line) => lines.push(line) }),
	);
	expect(description).toMatchObject({
		tag: "v0.2.5",
		tagSha: input.tagSha,
		currentVersion: "0.2.4",
		version: "0.2.5",
	});
	expect(description.files.map((file) => file.path).sort()).toEqual(
		[...RELEASE_CANDIDATE_FILES].sort(),
	);
	expect(lines[0]).toContain(`Reconcile 0.2.4 -> 0.2.5 from v0.2.5 (${input.tagSha})`);
	expect(lines).toContain("  src-tauri/Cargo.lock: 1 version line(s)");
	expect(lines.at(-1)).toContain("Dry run; no files changed");
	expect(git(input.root, "status", "--porcelain")).toBe("");
});

test("the CLI's checks of the tags between share the records they read (#1598)", () => {
	const input = fixture({ version: "0.2.7", between: "0.2.5" });
	const remote = reserve(input);
	git(input.root, "tag", "v0.2.6", `${input.tagSha}^`);
	git(input.root, "push", remote, "refs/tags/v0.2.5", "refs/tags/v0.2.6");
	const checked = [];
	expect(() =>
		runReleaseBookkeeping(
			[input.tag],
			quiet(input, remote, {
				reservedTagCheck: (request) => {
					checked.push(request);
					return "no release run's record names it";
				},
			}),
		),
	).toThrow("release_bookkeeping_transition_invalid");
	expect(checked.map(({ tag }) => tag).sort()).toEqual(["v0.2.5", "v0.2.6"]);
	expect(checked[0].records).toBeInstanceOf(Map);
	expect(checked[1].records).toBe(checked[0].records);
});

test("the CLI counts a release between only when its release is published and tagged in the canonical repository (#1598)", () => {
	// v0.2.6 stepped from the published v0.2.5, whose bookkeeping main lacked.
	const input = fixture({ version: "0.2.6", between: "0.2.5" });
	const remote = reserve(input);
	// Tagged only in this checkout: not a release between.
	expect(() => runReleaseBookkeeping([input.tag], quiet(input, remote))).toThrow(
		"release_bookkeeping_transition_invalid",
	);
	// Tagged in the canonical repository, but neither published nor reserved by
	// a verified release run: no release between.
	git(input.root, "push", remote, "refs/tags/v0.2.5");
	git(input.root, "tag", "--delete", "v0.2.5");
	const checked = [];
	expect(() =>
		runReleaseBookkeeping(
			[input.tag],
			quiet(input, remote, {
				reservedTagCheck: (request) => {
					checked.push(request);
					return "its run did not finish its version step";
				},
			}),
		),
	).toThrow("release_bookkeeping_transition_invalid");
	// Only the tag between is checked, against the source v0.2.6 stepped from.
	expect(checked.map(({ tag, sourceSha }) => ({ tag, sourceSha }))).toEqual([
		{ tag: "v0.2.5", sourceSha: git(input.root, "rev-parse", `${input.tagSha}^`) },
	]);
	// Reserved by a verified release run that failed before publishing it, as
	// v0.2.120 was: a burned version, and a release between.
	expect(
		runReleaseBookkeeping([input.tag], quiet(input, remote, { reservedTagCheck: () => null })),
	).toMatchObject({ currentVersion: "0.2.4", version: "0.2.6" });
	// Published, and tagged in the canonical repository: one, though this checkout lacks the tag.
	const published = quiet(input, remote, { publishedReleaseTags: () => ["v0.2.4", "v0.2.5"] });
	expect(runReleaseBookkeeping([input.tag], published)).toMatchObject({
		currentVersion: "0.2.4",
		version: "0.2.6",
	});
	// Published, but with no tag in the canonical repository: none.
	const untagged = fixture({ version: "0.2.6" });
	expect(() =>
		runReleaseBookkeeping(
			[untagged.tag],
			quiet(untagged, reserve(untagged), { publishedReleaseTags: () => ["v0.2.5"] }),
		),
	).toThrow("release_bookkeeping_transition_invalid");
});

test("the CLI applies the version files after Cargo accepts them unchanged, then has nothing left", () => {
	const input = fixture();
	const remote = reserve(input);
	const regenerated = [];
	runReleaseBookkeeping(
		[input.tag, "--apply"],
		quiet(input, remote, { regenerateLocks: (root) => regenerated.push(root) }),
	);
	expect(regenerated).toEqual([realpathSync(input.root)]);
	expect(git(input.root, "diff", "--name-only").split("\n").sort()).toEqual(
		[...RELEASE_CANDIDATE_FILES].sort(),
	);
	expect(
		JSON.parse(readFileSync(join(input.root, "package.json"), "utf8")),
	).toEqual({ version: "0.2.5", name: "NEWER MAIN" });
	git(input.root, "commit", "-am", "chore(release): reconcile versions through v0.2.5");
	const lines = [];
	expect(
		runReleaseBookkeeping(
			[input.tag, "--apply"],
			quiet(input, remote, { log: (line) => lines.push(line) }),
		).files,
	).toEqual([]);
	expect(lines).toEqual([
		"The version inventory already matches v0.2.5; nothing to reconcile.",
	]);
});

test("the CLI fetches a reserved tag missing locally and refuses unreserved or forged tags", () => {
	const input = fixture();
	const remote = reserve(input);
	git(input.root, "tag", "-d", input.tag);
	runReleaseBookkeeping([input.tag], quiet(input, remote));
	expect(git(input.root, "rev-parse", `refs/tags/${input.tag}`)).toBe(
		input.tagSha,
	);
	const empty = mkdtempSync(join(tmpdir(), "bookkeeping-empty-"));
	roots.push(empty);
	git(empty, "init", "--bare");
	expect(() => runReleaseBookkeeping([input.tag], quiet(input, empty))).toThrow(
		"release_bookkeeping_tag_unreserved",
	);
	git(input.root, "tag", "-f", input.tag, "HEAD");
	expect(() => runReleaseBookkeeping([input.tag], quiet(input, remote))).toThrow(
		"release_bookkeeping_tag_mismatch",
	);
	expect(git(input.root, "status", "--porcelain")).toBe("");
});

test("the CLI stops when Cargo rejects or rewrites a projected lockfile", () => {
	const rejected = fixture();
	expect(() =>
		runReleaseBookkeeping(
			[rejected.tag, "--apply"],
			quiet(rejected, reserve(rejected), {
				regenerateLocks: () => {
					throw new Error("lock file needs to be updated but --locked was passed");
				},
			}),
		),
	).toThrow("release_bookkeeping_cargo_validation_failed");
	const rewritten = fixture();
	expect(() =>
		runReleaseBookkeeping(
			[rewritten.tag, "--apply"],
			quiet(rewritten, reserve(rewritten), {
				regenerateLocks: (root) =>
					appendFileSync(join(root, "hmux/Cargo.lock"), "\n"),
			}),
		),
	).toThrow("release_bookkeeping_cargo_regeneration_changed: hmux/Cargo.lock");
});

test.each([
	[[]],
	[["0.2.5"]],
	[["v0.2.5", "v0.2.6"]],
	[["v0.2.5", "--apply", "--apply"]],
	[["v0.2.5", "--force"]],
])("the CLI refuses arguments %j before reading the repository", (argv) => {
	expect(() =>
		runReleaseBookkeeping(argv, { cwd: tmpdir(), log: () => {} }),
	).toThrow("usage: release-bookkeeping.mjs vX.Y.Z [--apply]");
});
