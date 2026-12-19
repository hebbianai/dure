import { describe, expect, it } from "vitest";

import type { QuickDispatchIntentV1 } from "./quickDispatchIntent";
import { quickDispatchNotices, SLOW_START_MS } from "./quickDispatchNotice";

const NOW = 1_000_000_000;
const MINUTE = 60_000;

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

const notices = (
	intents: QuickDispatchIntentV1[],
	over: Partial<Parameters<typeof quickDispatchNotices>[1]> = {},
) => quickDispatchNotices(intents, { nowMs: NOW, openedAtMs: NOW, hidden: new Set(), claudeChat: true, ...over });

describe("the line about a start", () => {
	it("stands while the journal has the start, however long that is", () => {
		const [notice] = notices([start("1")], { nowMs: NOW + 25 * MINUTE });

		expect(notice).toMatchObject({ kind: "starting", hostId: null, worktree: true });
		expect(notices([])).toEqual([]);
	});

	it("says where it starts, and speaks of a worktree only when there is one", () => {
		expect(notices([start("1", { remoteTarget: remote, useWorktree: false })])).toEqual([
			{ kind: "starting", intentId: start("1").intentId, hostId: "h1", worktree: false, mayDownloadClaude: false },
		]);
	});

	it("speaks of the download only for a Claude Chat, after a while", () => {
		const says = (intent: QuickDispatchIntentV1, over = {}) =>
			notices([intent], { nowMs: NOW + SLOW_START_MS, ...over }).some(
				(notice) => notice.kind === "starting" && notice.mayDownloadClaude,
			);

		expect(says(start("1"))).toBe(true);
		expect(says(start("1"), { nowMs: NOW + SLOW_START_MS - 1 })).toBe(false);
		expect(says(start("1", { providerId: "codex" }))).toBe(false);
		expect(says(start("1"), { claudeChat: false })).toBe(false);
	});

	it("tells of the newest start only", () => {
		expect(notices([start("1"), start("2")]).map(({ intentId }) => intentId)).toEqual([start("2").intentId]);
	});
});

describe("the line about a start that failed", () => {
	it("says why beside a start that is still under way", () => {
		expect(notices([failed("1", NOW), start("2")])).toMatchObject([
			{ kind: "failed", message: "why 1", retry: true },
			{ kind: "starting" },
		]);
	});

	it("stays until it is closed, also when it failed late", () => {
		const late = failed("1", NOW + 20 * MINUTE);

		expect(notices([late], { nowMs: NOW + 90 * MINUTE })).toHaveLength(1);
		expect(notices([late], { hidden: new Set([late.intentId]) })).toEqual([]);
	});

	it("is news after a reload for ten minutes, and then waits in New agent", () => {
		expect(notices([failed("1", NOW - 10 * MINUTE)])).toHaveLength(1);
		expect(notices([failed("1", NOW - 10 * MINUTE - 1)])).toEqual([]);
	});

	it("offers no new start where that can't help", () => {
		for (const code of ["claude_conversation_runtime_no_room", "agent_run_prompt_uncertain"]) {
			expect(notices([failed("1", NOW, code)])).toMatchObject([{ retry: false }]);
		}
	});
});
