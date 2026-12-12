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
	it("says the session ended, for a pane and in one line for a status card", () => {
		const title = t("terminal.recovery.title");
		expect(sessionRecoveryCopy({ intent: "resume", worktree }, nothingElse)).toEqual({
			title,
			card: t("workspace.statusCard.sessionEnded"),
			body: t("terminal.recovery.body"),
		});
		// Nothing to resume is known, so the card promises no conversation.
		expect(sessionRecoveryCopy({ intent: "start_fresh" }, nothingElse)).toEqual({
			title,
			card: title,
			body: t("agents.conversation.sessionEnded"),
		});
	});

	it("says what a person has to know before they resume", () => {
		expect(
			sessionRecoveryCopy(
				{ intent: "resume", worktree },
				{ worktreeMissing: true, signInRequired: false },
			),
		).toEqual({
			title: t("terminal.recovery.worktreeMissingTitle"),
			card: t("terminal.recovery.worktreeMissingTitle"),
			body: t("terminal.recovery.worktreeMissingBody", { branch: "agent/gone" }),
			path: "/repo/.worktrees/gone",
		});
		const signedOut = { worktreeMissing: false, signInRequired: true };
		expect(
			sessionRecoveryCopy(
				{ intent: "resume", signIn: { accountName: "Work" } },
				signedOut,
			).body,
		).toBe(t("terminal.recovery.signInBody", { account: "Work" }));
		expect(sessionRecoveryCopy({ intent: "resume" }, signedOut).body).toBe(
			t("terminal.recovery.signInBodyUnnamed"),
		);
	});

	it("names the agent that goes on with the conversation", () => {
		expect(
			sessionRecoveryCopy(
				{
					intent: "resume",
					continuation: { agentName: "resumed", show: () => {} },
				},
				nothingElse,
			),
		).toEqual({
			title: t("terminal.recovery.title"),
			body: t("terminal.recovery.continuesBody", { name: "resumed" }),
			card: t("terminal.recovery.continuesBody", { name: "resumed" }),
		});
	});

	it("speaks of the connection, not the session, when only that is lost", () => {
		expect(sessionRecoveryCopy({ intent: "reconnect" }, nothingElse)).toEqual({
			title: t("terminal.failure.connection"),
			card: t("terminal.failure.connection"),
			body: t("terminal.recovery.connectionBody"),
		});
	});
});
