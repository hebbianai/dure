import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";

import { loadPinnedClaudeSdk } from "./sdk-runtime.mjs";

// Each model the provider refuses below a Claude Code version, keyed by its
// canonical id (a catalog entry's `resolvedModel` without a context suffix such
// as `[1m]`). The provider names the minimum when it refuses a turn: "Claude
// Code X does not support this model; version Y or newer is required".
const requirements = JSON.parse(
	fs.readFileSync(new URL("./claude-model-requirements.json", import.meta.url), "utf8"),
);

const VERSION = /^(\d+)\.(\d+)\.(\d+)$/u;

function versionParts(version) {
	const match = VERSION.exec(version);
	assert.ok(match, `not an exact x.y.z version: ${version}`);
	return match.slice(1).map(Number);
}

function olderThan(version, minimum) {
	const left = versionParts(version);
	const right = versionParts(minimum);
	const index = left.findIndex((part, position) => part !== right[position]);
	return index !== -1 && left[index] < right[index];
}

/** The models a runtime at `claudeCodeVersion` cannot run. */
function modelsBeyond(models, claudeCodeVersion) {
	return Object.entries(models).flatMap(([model, requirement]) =>
		olderThan(claudeCodeVersion, requirement.minimumClaudeCodeVersion)
			? [`${model} needs Claude Code ${requirement.minimumClaudeCodeVersion}`]
			: [],
	);
}

test("model requirements name canonical models and exact minimum versions", () => {
	assert.equal(requirements.schemaVersion, 1);
	assert.deepEqual(Object.keys(requirements).sort(), ["models", "schemaVersion"]);
	assert.ok(Object.keys(requirements.models).length > 0);
	for (const [model, requirement] of Object.entries(requirements.models)) {
		assert.match(model, /^claude-[a-z0-9]+(?:-[a-z0-9]+)*$/u);
		assert.deepEqual(Object.keys(requirement), ["minimumClaudeCodeVersion"]);
		versionParts(requirement.minimumClaudeCodeVersion);
	}
});

test("the pinned Claude Code runs every model with a recorded minimum", async () => {
	const { claudeCodeVersion } = await loadPinnedClaudeSdk();
	assert.deepEqual(
		modelsBeyond(requirements.models, claudeCodeVersion),
		[],
		`the pinned SDK ships Claude Code ${claudeCodeVersion}; bump @anthropic-ai/claude-agent-sdk`,
	);
});

test("a pin moved below a recorded minimum fails the contract", () => {
	const models = {
		"claude-next-1": { minimumClaudeCodeVersion: "2.1.290" },
		"claude-older-1": { minimumClaudeCodeVersion: "2.1.100" },
	};
	assert.deepEqual(modelsBeyond(models, "2.1.234"), ["claude-next-1 needs Claude Code 2.1.290"]);
	assert.deepEqual(modelsBeyond(models, "2.1.99"), [
		"claude-next-1 needs Claude Code 2.1.290",
		"claude-older-1 needs Claude Code 2.1.100",
	]);
	assert.deepEqual(modelsBeyond(models, "2.1.290"), []);
	assert.deepEqual(modelsBeyond(models, "2.2.0"), []);
	assert.deepEqual(modelsBeyond(models, "10.0.0"), []);
});
