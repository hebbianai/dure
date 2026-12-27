import { afterEach, describe, expect, it } from "vitest";
import type { AgentUpdateWaitReason } from "@/lib/agents/agentUpdate";
import type { AgentUpdateRow } from "@/lib/agents/agentUpdateRun";
import {
	agentRestartText,
	agentPaneRowText,
	agentUpdatePaneText,
	agentUpdateProgressText,
	agentUpdateRowText,
	agentUpdateStatusText,
} from "@/lib/agents/agentUpdateText";
import { sentences, t } from "@/lib/i18n";
import { useStore } from "@/store";

const versions = { from: "0.2.142", to: "0.2.150" };

afterEach(() => useStore.setState({ accounts: [] }));

describe("Update agents texts", () => {
	it("says when a restarted agent wasn't told to start its background work again", () => {
		expect(
			agentUpdateRowText({ kind: "updated", untold: true }, versions),
		).toBe(t("agents.update.state.updatedUntold"));
		expect(agentUpdateRowText({ kind: "updated" }, versions)).toBe(
			t("agents.update.state.updated"),
		);
	});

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
		expect(waits("trying_again")).toBe(
			t("agents.update.state.tryingAgain"),
		);
		expect(waits("asked_to_finish")).toBe(
			`${sentence(t("agents.update.state.asked"))} ${t("agents.update.refreshNow")}`,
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
		// A reason this client does not know shows the app's sentence for it.
		expect(waits(null, "Busy elsewhere")).toBe("Busy elsewhere");
		expect(agentUpdatePaneText({ kind: "updating" }, versions)).toBe(
			t("agents.update.state.updating"),
		);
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
			t("agents.update.state.refused", {
				message: "offline.",
				version: "0.2.142",
			}),
		);
	});

	it("names the version each failure leaves the agent on", () => {
		expect(
			agentUpdateRowText({ kind: "refused", message: "No." }, versions),
		).toBe(
			t("agents.update.state.refused", { message: "No.", version: "0.2.142" }),
		);
	});

	it("ends the app's reason as a sentence, and says plainly when there is none", () => {
		expect(
			agentUpdateRowText({ kind: "refused", message: "it moved on" }, versions),
		).toBe(
			t("agents.update.state.refused", {
				message: "it moved on.",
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
		// The check of its account's folder its login failed, in words (#2662).
		expect(
			agentUpdateRowText(
				{
					kind: "start_failed",
					cause: "sign_in",
					check: "credential_overlay_unwritable",
				},
				versions,
			),
		).toBe(
			`${stopped} ${t("agents.chat.runtimeRepair.checkCause", {
				check: t("agents.accountCheck.unwritable"),
			})}`,
		);
		// With the account it ran on, by the name this app lists it under; the
		// plain ending, since its button is Start again and an earlier switch
		// may have parked it.
		useStore.setState({
			accounts: [
				{ id: "work", provider: "codex", name: "Work", dir: "/a/work" },
			],
		});
		expect(
			agentUpdateRowText(
				{
					kind: "start_failed",
					cause: "sign_in",
					check: "credential_overlay_unwritable",
					account: "work",
				},
				versions,
			),
		).toBe(
			`${stopped} ${t("agents.chat.runtimeRepair.checkCauseNamed", {
				account: "Work",
				check: t("agents.accountCheck.unwritable"),
			})}`,
		);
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
				{ kind: "waiting", reason: null, message: t("agents.update.changing") },
				versions,
			),
		).toBe(t("agents.update.changing"));
		// A reason this client has no sentence for still shows a state.
		expect(
			agentUpdateRowText(
				{ kind: "waiting", reason: null, message: "" },
				versions,
			),
		).toBe(t("agents.update.state.waitsToRestart"));
		expect(
			agentUpdateRowText({ kind: "ready", scheduled: true }, versions),
		).toBe(t("agents.update.state.readyScheduled"));
	});

	it("counts a run's progress, each wait only when some agent has it", () => {
		const progress = (updated: number, total: number) =>
			t("agents.update.settings.progress", { updated, total });
		expect(
			agentUpdateProgressText({
				total: 5,
				updated: 2,
				waiting: 3,
				waitingForYou: 0,
			}),
		).toBe(
			sentences([
				progress(2, 5),
				t("agents.update.settings.restsMany", { count: 3 }),
			]),
		);
		expect(
			agentUpdateProgressText({
				total: 5,
				updated: 3,
				waiting: 1,
				waitingForYou: 1,
			}),
		).toBe(
			sentences([
				progress(3, 5),
				t("agents.update.settings.restsOne"),
				t("agents.update.settings.forYouOne"),
			]),
		);
		expect(
			agentUpdateProgressText({
				total: 5,
				updated: 3,
				waiting: 0,
				waitingForYou: 2,
			}),
		).toBe(
			sentences([
				progress(3, 5),
				t("agents.update.settings.forYouMany", { count: 2 }),
			]),
		);
		expect(
			agentUpdateProgressText({
				total: 5,
				updated: 5,
				waiting: 0,
				waitingForYou: 0,
			}),
		).toBe(progress(5, 5));
	});

	it("says where a run stands: before, going, stopped and done", () => {
		const row = (agentId: string, state: AgentUpdateRow["state"]) => ({
			agentId,
			sessionId: `session-${agentId}`,
			name: agentId,
			profileId: "local",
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
				Array.from({ length: olderCount }, () => ({ toVersion: "0.2.150" })),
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
		).toBe(
			sentences([
				t("agents.update.settings.progress", { updated: 1, total: 3 }),
				t("agents.update.settings.restsOne"),
			]),
		);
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

	it("says the agents are up to date when they went to more than one release", () => {
		const updated = (agentId: string, toVersion: string): AgentUpdateRow => ({
			agentId,
			sessionId: `session-${agentId}`,
			name: agentId,
			profileId: agentId === "a" ? "local" : "build",
			fromVersion: "0.2.142",
			toVersion,
			state: { kind: "updated" },
		});
		const run = {
			rows: [updated("a", "0.2.153"), updated("b", "0.2.150")],
			stoppedAt: null,
		};

		// Before a run, with agents on two releases.
		expect(
			agentUpdateStatusText({ rows: [], stoppedAt: null }, false, [
				{ toVersion: "0.2.153" },
				{ toVersion: "0.2.150" },
			]),
		).toBe(t("agents.update.lineReleases"));
		expect(agentUpdateStatusText(run, false, [])).toBe(
			t("agents.update.doneLineReleases"),
		);
	});
});

describe("agentRestartText", () => {
	const docs = {
		agentId: "docs",
		sessionId: "session-docs",
		name: "Docs",
		profileId: "local",
		fromVersion: "0.2.150",
		toVersion: "0.2.150",
	};
	it("says that it restarted, still runs and why, or stopped and why", () => {
		expect(agentRestartText(docs, { kind: "updated" })).toBe(
			t("agents.restart.done", { name: "Docs" }),
		);
		const kept = t("agents.restart.refused", { name: "Docs" });
		expect(agentRestartText(docs, { kind: "refused", message: "" })).toBe(kept);
		expect(
			agentRestartText(docs, { kind: "refused", message: "It is away" }),
		).toBe(`${kept} It is away.`);
		const stopped = t("agents.restart.startFailed", { name: "Docs" });
		const open = t("agents.restart.openToResume");
		expect(
			agentRestartText(docs, { kind: "start_failed", cause: "start" }),
		).toBe(`${stopped} ${open}`);
		expect(
			agentRestartText(docs, { kind: "start_failed", cause: "sign_in" }),
		).toBe(
			`${stopped} ${t("agents.chat.runtimeRepair.signInCause")} ${open}`,
		);
		// A failed check names its own way on.
		const checked = agentRestartText(docs, {
			kind: "start_failed",
			cause: "sign_in",
			check: "credential_overlay_unwritable",
		});
		expect(checked).toContain(stopped);
		expect(checked).toContain(t("agents.parkedCheck.resume.unwritable"));
		expect(checked).not.toContain(open);
		expect(
			agentRestartText(docs, { kind: "start_failed", cause: "cannot_restart" }),
		).toBe(t("agents.restart.cannot", { name: "Docs" }));
	});

	it("says what it waits for, without a word of an update", () => {
		const waits = (reason: AgentUpdateWaitReason) =>
			agentRestartText(docs, { kind: "waiting", reason, message: "" });
		expect(waits("controller_input_pending")).toBe(
			t("agents.update.state.unsentText"),
		);
		expect(waits("agent_provider_limit")).toBe(t("agents.restart.usageLimit"));
		expect(
			agentRestartText(docs, { kind: "ready", scheduled: false }, "Build"),
		).toBe(t("agents.restart.stoppedLine", { agent: "Docs", name: "Build" }));
		// Sent already, it no longer waits behind that agent.
		expect(agentRestartText(docs, { kind: "updating" }, "Build")).toBe(
			t("agents.restart.restarting"),
		);
	});

	it("words an agent's pane row as the restart or the update it is", () => {
		const limit = {
			kind: "waiting",
			reason: "agent_provider_limit",
			message: "",
		} as const;
		expect(agentPaneRowText({ ...docs, restart: true }, limit)).toBe(
			t("agents.restart.usageLimit"),
		);
		expect(agentPaneRowText(docs, limit)).toBe(
			t("agents.update.state.usageLimit"),
		);
		expect(agentRestartText(docs, { kind: "updating" })).toBe(
			t("agents.restart.restarting"),
		);
	});
});
