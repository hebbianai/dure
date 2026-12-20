import { describe, expect, it } from "vitest";
import type { AgentUpdateWaitReason } from "@/lib/agents/agentUpdate";
import type { AgentUpdateRow } from "@/lib/agents/agentUpdateRun";
import {
	agentUpdatePaneText,
	agentUpdateProgressText,
	agentUpdateRowText,
	agentUpdateStatusText,
} from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";

const versions = { from: "0.2.142", to: "0.2.150" };

describe("Update agents texts", () => {
	it("says in a pane where the run has its agent, and names Refresh only where it is a way past", () => {
		const waits = (reason: AgentUpdateWaitReason | null, message = "") =>
			agentUpdatePaneText({ kind: "waiting", reason, message }, versions);
		const sentence = (text: string) =>
			/[.!?。！？]$/u.test(text) ? text : `${text}.`;
		// Refresh restarts it now and stops the work it waits for.
		expect(waits("agent_working")).toBe(
			`${sentence(t("agents.update.state.working"))} ${t("agents.update.refreshNow")}`,
		);
		expect(waits("agent_background_work")).toBe(
			`${sentence(t("agents.update.state.backgroundWork"))} ${t("agents.update.refreshNow")}`,
		);
		// Refresh is no way past the others: it would not send the unsent
		// text, lift a limit, or do what the person queued.
		for (const reason of [
			"controller_input_pending",
			"agent_provider_limit",
			"account_switch_pending",
			"chat_move_pending",
		] as const) {
			expect(waits(reason)).toBe(
				agentUpdateRowText({ kind: "waiting", reason, message: "" }, versions),
			);
		}
		// A reason this client does not know is the backend's own words.
		expect(waits(null, "Busy elsewhere")).toBe("Busy elsewhere");
		expect(
			agentUpdatePaneText({ kind: "updating" }, versions),
		).toBe(t("agents.update.state.updating"));
		// While the run stops at another agent it asks nothing, and says so.
		expect(
			agentUpdatePaneText(
				{ kind: "waiting", reason: "agent_working", message: "" },
				versions,
				"api-worker",
			),
		).toBe(t("agents.update.stoppedLine", { name: "api-worker" }));
		// One the run could not ask keeps running on its release.
		expect(
			agentUpdatePaneText({ kind: "refused", message: "offline" }, versions),
		).toBe(
			t("agents.update.state.refused", { message: "offline.", version: "0.2.142" }),
		);
	});

	it("names the version each failure leaves the agent on", () => {
		expect(
			agentUpdateRowText({ kind: "refused", message: "No." }, versions),
		).toBe(
			t("agents.update.state.refused", { message: "No.", version: "0.2.142" }),
		);
	});

	it("ends the backend's words as a sentence, and says plainly when there are none", () => {
		expect(
			agentUpdateRowText(
				{ kind: "refused", message: "request timed out" },
				versions,
			),
		).toBe(
			t("agents.update.state.refused", {
				message: "request timed out.",
				version: "0.2.142",
			}),
		);
		expect(agentUpdateRowText({ kind: "refused", message: "" }, versions)).toBe(
			t("agents.update.state.notUpdated", { version: "0.2.142" }),
		);
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: "account_switch_pending", message: "" },
				versions,
			),
		).toBe(t("agents.update.state.accountSwitch"));
	});

	it("says why a stopped agent isn't running, in its pane's words", () => {
		const stopped = t("agents.update.state.startFailed", {
			version: "0.2.150",
		});

		expect(
			agentUpdateRowText({ kind: "start_failed", cause: null }, versions),
		).toBe(stopped);
		expect(
			agentUpdateRowText({ kind: "start_failed", cause: "sign_in" }, versions),
		).toBe(`${stopped} ${t("agents.chat.runtimeRepair.signInCause")}`);
		expect(
			agentUpdateRowText({ kind: "start_failed", cause: "start" }, versions),
		).toBe(`${stopped} ${t("agents.chat.runtimeRepair.startCause")}`);
		expect(
			agentUpdateRowText(
				{ kind: "start_failed", cause: "cannot_restart" },
				versions,
			),
		).toBe(t("agents.update.cannotRestart"));
		expect(
			agentUpdateRowText(
				{ kind: "checking", sourceRevision: 4, message: "" },
				versions,
			),
		).toBe(t("agents.update.state.checking"));
	});

	it("says why an agent waits, or the backend's words for a reason it does not know", () => {
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: "agent_provider_limit", message: "" },
				versions,
			),
		).toBe(t("agents.update.state.usageLimit"));
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: "scheduled_beside_unknown", message: "" },
				versions,
			),
		).toBe(t("agents.update.state.unknownWork"));
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: null, message: "The session is busy." },
				versions,
			),
		).toBe("The session is busy.");
		expect(
			agentUpdateRowText({ kind: "ready", scheduled: true }, versions),
		).toBe(t("agents.update.state.readyScheduled"));
	});

	it("counts a run's progress", () => {
		expect(agentUpdateProgressText({ total: 5, updated: 2, waiting: 3 })).toBe(
			t("agents.update.settings.progressMany", {
				updated: 2,
				total: 5,
				waiting: 3,
			}),
		);
		expect(agentUpdateProgressText({ total: 5, updated: 4, waiting: 1 })).toBe(
			t("agents.update.settings.progressOne", { updated: 4, total: 5 }),
		);
		expect(agentUpdateProgressText({ total: 5, updated: 5, waiting: 0 })).toBe(
			t("agents.update.settings.progressNone", { updated: 5, total: 5 }),
		);
	});

	it("says where a run stands: before, going, stopped and done", () => {
		const row = (agentId: string, state: AgentUpdateRow["state"]) => ({
			agentId,
			sessionId: `session-${agentId}`,
			name: agentId,
			fromVersion: "0.2.142",
			toVersion: "0.2.150",
			state,
		});
		const status = (
			rows: AgentUpdateRow[],
			running: boolean,
			olderCount: number,
			stoppedAt: string | null = null,
		) =>
			agentUpdateStatusText(
				{ rows, stoppedAt },
				running,
				olderCount,
				"0.2.150",
			);
		const waiting = row("b", {
			kind: "waiting",
			reason: "agent_working",
			message: "",
		});

		expect(status([], false, 2)).toBe(
			t("agents.update.line", { version: "0.2.150" }),
		);
		expect(
			status(
				[
					row("a", { kind: "updated" }),
					waiting,
					row("c", { kind: "updating" }),
				],
				true,
				2,
			),
		).toBe(t("agents.update.settings.progressOne", { updated: 1, total: 3 }));
		expect(
			status(
				[row("docs-writer", { kind: "start_failed", cause: null }), waiting],
				true,
				2,
				"docs-writer",
			),
		).toBe(t("agents.update.stoppedLine", { name: "docs-writer" }));
		expect(status([row("a", { kind: "updated" })], false, 0)).toBe(
			t("agents.update.doneLine", { version: "0.2.150" }),
		);
	});
});
