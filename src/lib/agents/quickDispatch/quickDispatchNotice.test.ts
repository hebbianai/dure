import { describe, expect, it } from "vitest";

import type { QuickDispatchIntentV1 } from "./quickDispatchIntent";
import { nextSlowStartMs, quickDispatchFailures, quickDispatchStarts } from "./quickDispatchNotice";

const NOW = 1_000_000_000;
const MINUTE = 60_000;
const SLOW = 10_000;

const start = (id: string, over: Partial<QuickDispatchIntentV1> = {}): QuickDispatchIntentV1 => ({
	schemaVersion: 1,
	intentId: `qd_${id.padStart(32, "0")}`,
	createdAtMs: NOW,
	promptText: "Say hello",
	attachmentPaths: [],
	projectId: "p1",
	providerId: "claude",
	model: null,
	typedName: null,
	state: "pending",
	...over,
});
const failed = (id: string, atMs: number, code = "agent_spawn_failed") =>
	start(id, { state: "failed", failure: { code, message: `why ${id}`, atMs } });
const remote = { hostId: "h1", path: "/srv/app", host: "10.0.0.1", port: 22, user: "dev", registrationGeneration: null, sshConfigAlias: null };

const starts = (intents: QuickDispatchIntentV1[], over = {}) =>
	quickDispatchStarts(intents, { nowMs: NOW, claudeChat: true, ...over });

describe("the starts under way", () => {
	it("are there while the journal has them, however long that is", () => {
		expect(starts([start("1"), failed("2", NOW), start("3")], { nowMs: NOW + 25 * MINUTE })).toMatchObject([
			{ intentId: start("1").intentId, host: null, worktree: true },
			{ intentId: start("3").intentId },
		]);
		expect(starts([])).toEqual([]);
	});

	it("say where they start, and speak of a worktree only when there is one", () => {
		expect(starts([start("1", { remoteTarget: remote, useWorktree: false })])).toEqual([
			{ intentId: start("1").intentId, host: { id: "h1", address: "10.0.0.1" }, worktree: false, mayDownloadClaude: false },
		]);
	});

	it("speak of the download only for a Claude Chat, after a while", () => {
		const says = (intent: QuickDispatchIntentV1, over = {}) =>
			starts([intent], { nowMs: NOW + SLOW, ...over })[0].mayDownloadClaude;

		expect(says(start("1"))).toBe(true);
		expect(says(start("1"), { nowMs: NOW + SLOW - 1 })).toBe(false);
		expect(says(start("1", { providerId: "codex" }))).toBe(false);
		expect(says(start("1"), { claudeChat: false })).toBe(false);
		// Without a backend there, the app starts a Terminal agent.
		expect(says(start("1", { remoteTarget: remote, startedBy: "app" }))).toBe(false);
		expect(says(start("1", { remoteTarget: remote, startedBy: "backend" }))).toBe(true);
	});

	it("name the moment the next of them becomes a slow one", () => {
		const both = [start("1"), start("2", { createdAtMs: NOW + 500 })];

		expect(nextSlowStartMs(both, NOW)).toBe(NOW + SLOW);
		expect(nextSlowStartMs(both, NOW + SLOW)).toBe(NOW + 500 + SLOW);
		expect(nextSlowStartMs(both, NOW + MINUTE)).toBeNull();
	});
});

describe("the starts that failed", () => {
	it("each say why, also when they failed late", () => {
		expect(quickDispatchFailures([failed("1", NOW), start("2"), failed("3", NOW + 90 * MINUTE)], NOW)).toEqual([
			{ key: `${start("1").intentId}:${NOW}`, message: "why 1", retry: true },
			{ key: `${start("3").intentId}:${NOW + 90 * MINUTE}`, message: "why 3", retry: true },
		]);
	});

	it("are news after a reload for ten minutes, and then wait in New agent", () => {
		expect(quickDispatchFailures([failed("1", NOW - 10 * MINUTE)], NOW)).toHaveLength(1);
		expect(quickDispatchFailures([failed("1", NOW - 10 * MINUTE - 1)], NOW)).toEqual([]);
	});

	it("offer no new start where that can't help", () => {
		for (const code of ["claude_conversation_runtime_no_room", "agent_run_prompt_uncertain"]) {
			expect(quickDispatchFailures([failed("1", NOW, code)], NOW)).toMatchObject([{ retry: false }]);
		}
	});
});
