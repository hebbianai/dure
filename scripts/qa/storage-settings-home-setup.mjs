// Repositories for the Settings → Storage QA (#1235), made before the app
// starts: four projects with build output in their main checkouts. The client
// adds the worktrees through real Runs once the app is up.
//
// Build output is APFS clones of one seed file: each counts its full size in
// the inspection, as a real target folder does, while the disk keeps one copy.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { fillBuildOutput, SEED_BYTES } from "./storage-settings-fixture.mjs";

const root = fs.realpathSync(process.env.DURE_QA_STATE_ROOT);
const home = fs.realpathSync(process.env.HOME);
assert.equal(home, path.join(root, "home"));
assert(path.basename(root).startsWith("dure-storage-settings."));

const seed = path.join(root, "build-output-seed.bin");
const chunk = Buffer.alloc(8 * 1024 * 1024, 0x5a);
const descriptor = fs.openSync(seed, "wx", 0o600);
for (let written = 0; written < SEED_BYTES; written += chunk.length) {
	fs.writeSync(descriptor, chunk);
}
fs.closeSync(descriptor);

const code = path.join(home, "code");
const repos = {};
for (const [name, mainGib] of [["notes", 0], ["app", 2], ["dure", 9.75], ["tools", 1.125]]) {
	const repo = path.join(code, name);
	fs.mkdirSync(repo, { recursive: true, mode: 0o700 });
	const git = (...args) => execFileSync("git", args, {
		cwd: repo, env: withoutLocalGitOverrides(), encoding: "utf8", timeout: 10_000,
	});
	git("init", "--initial-branch=main");
	fs.writeFileSync(path.join(repo, ".gitignore"), "target/\nvendor/\n.env\noutput/\n*.log\n");
	fs.writeFileSync(path.join(repo, "README.md"), `# ${name}\n`);
	git("add", ".");
	git("-c", "user.name=Storage QA", "-c", "user.email=qa@example.test", "commit", "-m", "Fixture");
	fillBuildOutput(seed, repo, mainGib);
	repos[name] = repo;
}

fs.writeFileSync(
	path.join(root, "storage-settings-fixture.json"),
	JSON.stringify({ seed, repos }, null, 2),
	{ flag: "wx", mode: 0o600 },
);
