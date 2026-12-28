// The Settings → Storage QA fixture (#1235), shared by its home setup and
// client: the worktrees each project gets and how its build output is made.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

export const SEED_BYTES = 128 * 1024 * 1024;

// clonefile(2) itself, which fails rather than copy: Node's forced clone is
// not implemented on macOS, and `cp -c` falls back to a full copy.
const CLONE = `
import ctypes, os, sys
libc = ctypes.CDLL(None, use_errno=True)
seed, deps, count = sys.argv[1], sys.argv[2], int(sys.argv[3])
for index in range(count):
    target = os.path.join(deps, f"lib{index}.rlib")
    if libc.clonefile(seed.encode(), target.encode(), 0) != 0:
        sys.exit(f"clonefile {target}: {os.strerror(ctypes.get_errno())}")
`;

/** `gib` of build output under `checkout/target`, as APFS clones of `seed`. */
export function fillBuildOutput(seed, checkout, gib) {
	const count = Math.round((gib * 1024 ** 3) / SEED_BYTES);
	if (count === 0) return;
	const deps = path.join(checkout, "target", "debug", "deps");
	fs.mkdirSync(deps, { recursive: true });
	execFileSync("python3", ["-I", "-c", CLONE, seed, deps, String(count)], { timeout: 60_000 });
}

/**
 * Each Run worktree: its project, its build output and what happens to it
 * after the Run starts. `merged` and `no_session` Runs commit and stop (the
 * first is merged into main); `in_use` keeps running; `dirty`, `locked` and
 * `contains_checkout` stop and then get an untracked file, a lock or a
 * repository inside an ignored folder.
 */
export const RUN_WORKTREES = [
	{ project: "app", name: "fix-login", gib: 1.5, state: "merged" },
	{ project: "app", name: "search-index", gib: 3, state: "in_use" },
	{ project: "app", name: "local-env", gib: 0.5, state: "ignored_files" },
	{ project: "dure", name: "feedback-1210", gib: 32, state: "merged" },
	{ project: "dure", name: "feedback-1201", gib: 19, state: "merged" },
	{ project: "dure", name: "roadmap-1189", gib: 16, state: "no_session" },
	{ project: "dure", name: "feedback-1186", gib: 7.75, state: "merged" },
	{ project: "dure", name: "roadmap-1152", gib: 4.5, state: "no_session" },
	{ project: "dure", name: "feedback-1199", gib: 0.375, state: "merged" },
	{ project: "dure", name: "roadmap-1150", gib: 0.25, state: "no_session" },
	{ project: "dure", name: "roadmap-1238", gib: 25, state: "in_use" },
	{ project: "dure", name: "feedback-1230", gib: 12, state: "in_use" },
	{ project: "dure", name: "roadmap-1176", gib: 9.75, state: "dirty" },
	{ project: "dure", name: "qa-traces", gib: 3.5, state: "ignored_files" },
	{ project: "dure", name: "cleanup-889", gib: 2.75, state: "locked" },
	{ project: "dure", name: "lead-bench", gib: 1.5, state: "contains_checkout" },
	{ project: "tools", name: "lint-rules", gib: 1, state: "no_session" },
];

/** A worktree added by hand, which Dure lists but never removes. */
export const HAND_WORKTREES = [{ project: "dure", name: "by-hand", gib: 3.25 }];

/** The projects each scene shows; `media` is on a second disk. */
export const SCENE_PROJECTS = {
	empty: ["notes"],
	few: ["app"],
	many: ["dure", "tools"],
	"many-end": ["dure", "tools"],
	volumes: ["app", "media"],
};
