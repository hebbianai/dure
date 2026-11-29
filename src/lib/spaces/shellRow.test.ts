import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { PROVIDERS } from "@/types";
import { shellPaneSession, shellPaneTitle, shellRowState } from "./shellRow";

const NOTHING = { sessionCwd: {}, sessionAgentPin: {}, sessionAgent: {} };

describe("a plain shell pane's title", () => {
	const title = (
		pane: Parameters<typeof shellPaneSession>[0],
		state: Parameters<typeof shellPaneSession>[1] = NOTHING,
	) => shellPaneTitle(shellPaneSession(pane, state));

	it("names the provider found in it, a pinned one first", () => {
		const pane = { sessionId: "s1", cwd: "/work/app" };
		expect(title(pane, { ...NOTHING, sessionAgent: { s1: "codex" } })).toBe(
			PROVIDERS.codex.label,
		);
		expect(
			title(pane, {
				...NOTHING,
				sessionAgent: { s1: "codex" },
				sessionAgentPin: { s1: "claude" },
			}),
		).toBe(PROVIDERS.claude.label);
	});

	it("names its folder, the live one before the pane's saved one", () => {
		const pane = { sessionId: "s1", cwd: "/work/app" };
		expect(title(pane)).toBe("app");
		expect(title(pane, { ...NOTHING, sessionCwd: { s1: "/work/api" } })).toBe(
			"api",
		);
		expect(title({ sessionId: "s1" })).toBe(
			t("spaces.session.shell"),
		);
	});
});

describe("a plain shell row's mark", () => {
	it("rests while it runs and nothing reports on it", () => {
		expect(shellRowState({})).toBe("waiting");
	});

	it("shows the Host's state for the provider running in it", () => {
		expect(shellRowState({ displayState: "working" })).toBe("working");
		expect(shellRowState({ displayState: "blocked" })).toBe("blocked");
	});

	it("is hollow once its session ended, whatever was last reported", () => {
		expect(shellRowState({ sessionEnded: true })).toBe("exited");
		expect(
			shellRowState({ displayState: "working", sessionEnded: true }),
		).toBe("exited");
	});
});
