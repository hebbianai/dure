#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { RELEASE_REPOSITORY } from "./lib/public-release-contract.mjs";
import {
	applyReleaseBookkeeping,
	describeReleaseBookkeeping,
	planReleaseBookkeeping,
} from "./lib/release-bookkeeping.mjs";
import {
	RELEASE_CANDIDATE_FILES,
	RELEASE_CARGO_WORKSPACES,
} from "./lib/release-candidate.mjs";
import { compareVersions } from "./lib/release-version.mjs";
import { releaseSelectionReader, reservedTagRefusal } from "./lib/release-version-floor.mjs";

const USAGE = "usage: release-bookkeeping.mjs vX.Y.Z [--apply]";
const environment = withoutLocalGitOverrides();

function git(root, ...args) {
	return execFileSync("git", args, {
		cwd: root,
		env: environment,
		encoding: "utf8",
		stdio: ["ignore", "pipe", "pipe"],
	}).trim();
}

/** Regenerate each lockfile offline, then prove Cargo accepts it unchanged. */
function regenerateCargoLocks(root) {
	for (const { manifestPath } of RELEASE_CARGO_WORKSPACES) {
		for (const flags of [["--offline"], ["--offline", "--locked"]])
			execFileSync(
				"cargo",
				[
					"metadata",
					...flags,
					"--format-version",
					"1",
					"--manifest-path",
					manifestPath,
				],
				{ cwd: root, env: environment, stdio: ["ignore", "ignore", "inherit"] },
			);
	}
}

/** The canonical repository, not a local or forked ref, decides which
 * versions are reserved. A missing local tag is fetched by exact name. */
function reservedTagSha(root, remote, tag) {
	const ref = `refs/tags/${tag}`;
	const sha = git(root, "ls-remote", "--refs", remote, ref)
		.split("\n")
		.map((line) => line.split("\t"))
		.find(([, name]) => name === ref)?.[0];
	if (!sha)
		throw new Error(`release_bookkeeping_tag_unreserved: ${tag} on ${remote}`);
	try {
		git(root, "rev-parse", "--quiet", "--verify", `${ref}^{commit}`);
	} catch {
		git(root, "fetch", "--no-tags", remote, `${ref}:${ref}`);
	}
	return sha;
}

/** A release between counts only when the canonical repository has its tag
 * and its release is published: one that failed or is a draft never was. */
/** The canonical repository's version tags between `prior` and `next` that a
 * release stepped from: a published release, or a tag a verified release run
 * reserved and failed after, which burned that version (#1598). */
function releasesBetween({ remoteTags, publishedTags, prior, next, check }) {
	const published = new Set(publishedTags);
	return remoteTags.filter((tag) => {
		const version = tag.slice(1);
		if (!/^\d+\.\d+\.\d+$/.test(version)) return false;
		if (compareVersions(prior, version) >= 0 || compareVersions(version, next) >= 0) return false;
		return published.has(tag) || check(tag) === null;
	});
}

/** Why `tag` is no version a verified release run reserved, read with gh. */
function readReservedTagRefusal({ root, remote, tag, sourceSha }) {
	const api = (route) => {
		try {
			return JSON.parse(execFileSync("gh", ["api", route], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }));
		} catch (error) {
			if (/HTTP 404/.test(String(error.stderr ?? ""))) return null;
			throw error;
		}
	};
	const readSelection = releaseSelectionReader((runId, directory) =>
		execFileSync("gh", ["run", "download", runId, "--repo", RELEASE_REPOSITORY, "--name", "release-selection", "--dir", directory], { stdio: "ignore" }),
	);
	const workflowSha = git(root, "ls-remote", "--refs", remote, "refs/heads/main").split("\t")[0];
	return reservedTagRefusal({ tag, api, readSelection, repository: RELEASE_REPOSITORY, sourceSha, workflowSha });
}

function readPublishedReleaseTags() {
	return execFileSync(
		"gh",
		[
			"api",
			"--paginate",
			`repos/${RELEASE_REPOSITORY}/releases?per_page=100`,
			"--jq",
			".[] | select(.draft == false) | .tag_name",
		],
		{ encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
	)
		.split("\n")
		.filter(Boolean);
}

/** The canonical repository's version tags; a local or forked tag is none of them. */
function remoteReleaseTags(root, remote) {
	return git(root, "ls-remote", "--refs", remote, "refs/tags/v*")
		.split("\n")
		.map((line) => line.split("\t")[1] ?? "")
		.filter((name) => name.startsWith("refs/tags/"))
		.map((name) => name.slice("refs/tags/".length));
}

function changedLines(before, after) {
	const left = before.split("\n");
	const right = after.split("\n");
	return left.filter((line, index) => line !== right[index]).length;
}

export function runReleaseBookkeeping(
	argv,
	{
		cwd = process.cwd(),
		remote = `https://github.com/${RELEASE_REPOSITORY}.git`,
		regenerateLocks = regenerateCargoLocks,
		// The tags of the canonical repository's published (non-draft) releases.
		publishedReleaseTags = readPublishedReleaseTags,
		// Why a tag between is no version a verified release run reserved, or null.
		reservedTagCheck = readReservedTagRefusal,
		log = console.log,
	} = {},
) {
	const apply = argv.includes("--apply");
	const tags = argv.filter((value) => value !== "--apply");
	if (
		tags.length !== 1 ||
		argv.length !== tags.length + Number(apply) ||
		!/^v\d+\.\d+\.\d+$/.test(tags[0])
	)
		throw new Error(USAGE);
	const [tag] = tags;
	const root = git(cwd, "rev-parse", "--show-toplevel");
	const tagSha = reservedTagSha(root, remote, tag);
	const sourceSha = git(root, "rev-parse", `${tagSha}^`).trim();
	const prior = JSON.parse(git(root, "show", `${sourceSha}:package.json`)).version;
	const plan = planReleaseBookkeeping({
		root,
		tag,
		tagSha,
		releaseTags: releasesBetween({
			remoteTags: remoteReleaseTags(root, remote),
			publishedTags: publishedReleaseTags(),
			prior,
			next: tag.slice(1),
			check: (between) => reservedTagCheck({ root, remote, tag: between, sourceSha }),
		}),
	});
	const description = describeReleaseBookkeeping(plan);
	if (plan.files.length === 0) {
		log(`The version inventory already matches ${tag}; nothing to reconcile.`);
		return description;
	}
	log(
		`Reconcile ${plan.currentVersion} -> ${plan.version} from ${tag} (${plan.tagSha}) onto ${plan.head}:`,
	);
	for (const file of plan.files)
		log(
			`  ${file.path}: ${changedLines(file.before, file.after)} version line(s)`,
		);
	if (!apply) {
		log("Dry run; no files changed. Rerun with --apply to write them.");
		return description;
	}
	applyReleaseBookkeeping(plan);
	const projected = new Map(
		RELEASE_CANDIDATE_FILES.map((file) => [
			file,
			readFileSync(join(plan.root, file), "utf8"),
		]),
	);
	try {
		regenerateLocks(plan.root);
	} catch (error) {
		throw new Error(
			`release_bookkeeping_cargo_validation_failed: ${error.message}\nThe planned files are written; review git diff or restore them before retrying.`,
		);
	}
	for (const [file, bytes] of projected)
		if (readFileSync(join(plan.root, file), "utf8") !== bytes)
			throw new Error(
				`release_bookkeeping_cargo_regeneration_changed: ${file}; review git diff before committing`,
			);
	log(
		"Applied. Cargo regenerated the lockfiles offline and accepted them with --locked.",
	);
	log(
		`Review git diff, then commit: chore(release): reconcile versions through ${tag}`,
	);
	return description;
}

if (
	process.argv[1] &&
	import.meta.url === pathToFileURL(process.argv[1]).href
) {
	try {
		runReleaseBookkeeping(process.argv.slice(2));
	} catch (error) {
		console.error(error instanceof Error ? error.message : String(error));
		process.exitCode = 1;
	}
}
