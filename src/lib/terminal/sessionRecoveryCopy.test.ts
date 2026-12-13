import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { sessionRecoveryCopy } from "@/lib/terminal/sessionRecoveryCopy";

const worktree = {
	path: "/repo/.worktrees/gone",
	branch: "agent/gone",
	inspect: async () => "missing" as const,
	recreate: async () => {},
};
const nothingElse = { worktreeMissing: false, signInRequired: false };

describe("sessionRecoveryCopy", () => {
	it("says the session ended and that the conversation is safe, the same everywhere", () => {
		const ended = t("sessions.recovery.ended");
		expect(sessionRecoveryCopy({ intent: "resume", worktree }, nothingElse)).toEqual({
			pane: ended,
			card: ended,
		});
	});

	it("promises a card's reader no conversation when none is known", () => {
		expect(sessionRecoveryCopy({ intent: "start_fresh" }, nothingElse)).toEqual({
			pane: t("agents.conversation.sessionEnded"),
			card: t("terminal.recovery.title"),
		});
	});

	it("says what a person has to know before they resume, in short on a card", () => {
		expect(
			sessionRecoveryCopy(
				{ intent: "resume", worktree },
				{ worktreeMissing: true, signInRequired: false },
			),
		).toEqual({
			pane: t("terminal.recovery.worktreeMissingBody", { branch: "agent/gone" }),
			card: t("terminal.recovery.worktreeMissingTitle"),
		});
		const signedOut = { worktreeMissing: false, signInRequired: true };
		expect(
			sessionRecoveryCopy(
				{ intent: "resume", signIn: { accountName: "Work" } },
				signedOut,
			),
		).toEqual({
			pane: t("terminal.recovery.signInBody", { account: "Work" }),
			card: t("terminal.recovery.signInTitle"),
		});
		expect(sessionRecoveryCopy({ intent: "resume" }, signedOut).pane).toBe(
			t("terminal.recovery.signInBodyUnnamed"),
		);
	});

	it("names the agent that goes on with the conversation", () => {
		const continues = t("terminal.recovery.continuesBody", { name: "resumed" });
		expect(
			sessionRecoveryCopy(
				{
					intent: "resume",
					continuation: { agentName: "resumed", show: () => {} },
				},
				nothingElse,
			),
		).toEqual({ pane: continues, card: continues });
	});

	it("speaks of the connection, not the session, when only that is lost", () => {
		const connection = t("terminal.failure.connection");
		expect(sessionRecoveryCopy({ intent: "reconnect" }, nothingElse)).toEqual({
			pane: connection,
			card: connection,
		});
	});
});
