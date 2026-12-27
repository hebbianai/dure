import { describe, expect, it } from "vitest";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { PROVIDERS } from "@/types";
import {
	type ShellMarkFacts,
	shellPaneMark,
	shellPaneSession,
	shellPaneState,
	shellPaneTitle,
} from "./shellRow";

const NOTHING = { sessionCwd: {}, sessionAgent: {} };

describe("a plain shell pane's title", () => {
	const title = (
		pane: Parameters<typeof shellPaneSession>[0],
		state: Parameters<typeof shellPaneSession>[1] = NOTHING,
	) => shellPaneTitle(shellPaneSession(pane, state));

	it("names the provider running in it", () => {
		const pane = { sessionId: "s1", cwd: "/work/app" };
		expect(title(pane, { ...NOTHING, sessionAgent: { s1: "codex" } })).toBe(
			PROVIDERS.codex.label,
		);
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

describe("a plain shell pane's mark", () => {
	const pane = {
		sessionId: "s1",
		hmuxIdentity: {
			sessionId: "hmux-1",
			workspaceId: "workspace-1",
			runtime: "hmux_session_v1" as const,
		},
	};
	const reported = (
		activity: "working" | "waiting",
		attention: "none" | "approval_required" = "none",
	): HmuxAgentRuntimeState => ({
		terminalEpoch: "terminal-1",
		revision: "1",
		observedThroughOutputSeq: "1",
		lifecycle: "running",
		activity,
		attention,
		source: "provider_event",
	});
	const facts = (more: Partial<ShellMarkFacts> = {}): ShellMarkFacts => ({
		sessionAgent: { s1: "claude" },
		sessionAgentRuntimeState: {},
		endedSessions: {},
		...more,
	});
	const ended = {
		[hmuxSessionMetadataKey("workspace-1", "hmux-1")]: true as const,
	};

	it("rests while it runs and nothing reports on it", () => {
		expect(shellPaneState(pane, facts())).toBe("waiting");
		expect(shellPaneState(pane, facts({ sessionAgent: {} }))).toBe("waiting");
		expect(shellPaneMark(pane, facts())).toEqual({
			state: "waiting",
			reported: false,
		});
		expect(shellPaneMark(pane, facts({ sessionAgent: {} }))).toEqual({
			state: "waiting",
			reported: false,
		});
	});

	it("shows the Host's state for the provider running in it", () => {
		const runtime = (state: HmuxAgentRuntimeState) =>
			facts({ sessionAgentRuntimeState: { s1: state } });
		expect(shellPaneState(pane, runtime(reported("working")))).toBe("working");
		expect(shellPaneMark(pane, runtime(reported("waiting")))).toEqual({
			state: "waiting",
			reported: true,
		});
		expect(
			shellPaneState(pane, runtime(reported("waiting", "approval_required"))),
		).toBe("blocked");
		// What a provider no longer found there reported is not its state.
		expect(
			shellPaneMark(pane, {
				...runtime(reported("working")),
				sessionAgent: { s1: null },
			}),
		).toEqual({ state: "waiting", reported: false });
	});

	it("is hollow once the Host lists its session ended, whatever was last reported", () => {
		expect(shellPaneMark(pane, facts({ endedSessions: ended }))).toEqual({
			state: "exited",
			reported: true,
		});
		expect(
			shellPaneState(
				pane,
				facts({
					endedSessions: ended,
					sessionAgentRuntimeState: { s1: reported("working") },
				}),
			),
		).toBe("exited");
		// A pane bound to no Hmux Session has none to end.
		expect(
			shellPaneMark({ sessionId: "s1" }, facts({ endedSessions: ended })),
		).toEqual({ state: "waiting", reported: false });
	});
});
