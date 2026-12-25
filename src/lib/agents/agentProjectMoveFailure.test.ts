import { describe, expect, it } from "vitest";
import { agentProjectMoveFailure } from "@/lib/agents/agentProjectMoveFailure";
import { agentProjectMoveRefusalCodes } from "../../../cli/lib/contracts/agent-project-move.mjs";
import { t } from "@/lib/i18n";
import {
	AgentSessionWindowCommandError,
	agentSessionWindowCommandRefusal,
} from "@/lib/workspace/window/agentSessionWindowCommandRefusal";

const kept = (reasonCode?: string) => ({
	code: "agent_runtime_source_retained",
	...(reasonCode ? { details: { reasonCode } } : {}),
});
const loginSentence = (reason: string) =>
	t("agents.projectMove.loginRefused", { reason: t(reason) });

describe("agentProjectMoveFailure", () => {
	it.each([
		[
			"busy before admission",
			{ code: "agent_runtime_source_busy" },
			t("agents.projectMove.sourceBusy"),
		],
		[
			"kept by a stop that found it busy",
			kept("agent_working"),
			t("agents.projectMove.sourceBusy"),
		],
		[
			"kept on its own login",
			kept("managed_provider_credential_unavailable"),
			loginSentence("agents.runtime.keptLogin.unavailable"),
		],
		[
			"kept on its own login, signed out",
			kept("codex_app_server_credential_unavailable"),
			loginSentence("agents.runtime.keptLogin.signedOut"),
		],
		["kept for a cause it can't name", kept(), t("agents.projectMove.failed")],
		[
			"kept for another cause",
			kept("managed_provider_recovery_pending"),
			t("agents.projectMove.failed"),
		],
		[
			"a stale preview",
			{ code: "agent_project_move_preview_stale" },
			t("agents.projectMove.failed"),
		],
	])(
		"says why a move that changed nothing didn't happen: %s (#2662)",
		(_case, cause, message) => {
			expect(agentProjectMoveFailure(cause)).toEqual({
				message,
				startOver: true,
			});
		},
	);

	it.each([
		[
			"provider_credential_profile_unavailable",
			"agents.runtime.keptLogin.unavailable",
		],
		[
			"provider_credential_profile_stale_generation",
			"agents.runtime.keptLogin.stale",
		],
	])(
		"names the agent's own login when the check before the move refuses it: %s (#2662)",
		(code, reason) => {
			// The dialog keeps its preparation: the same preview passes once the
			// login can be used again.
			expect(agentProjectMoveFailure({ code })).toEqual({
				message: loginSentence(reason),
				startOver: false,
			});
			// A stopped conversation doesn't keep running: the move says only
			// that nothing moved, not the switch's sentence.
			expect(agentProjectMoveFailure({ code }).message).not.toBe(
				t("agents.runtime.sourceKeptLogin", { reason: t(reason) }),
			);
		},
	);

	it("names the check of the account's folder that the agent's own login failed, across the window bridge too (#2662)", () => {
		// The registry's refusal names the check alone beside its code.
		const refused = {
			code: "provider_credential_profile_unavailable",
			details: {
				reasonCheck: "provider_account_login_exposed",
				disposition: "retry_same",
			},
		};
		const words = t("agents.projectMove.loginRefused", {
			reason: t("agents.runtime.keptLogin.check", {
				check: t("agents.accountCheck.loginExposed"),
			}),
		});
		expect(agentProjectMoveFailure(refused).message).toBe(words);
		const crossed = new AgentSessionWindowCommandError(
			"refused",
			agentSessionWindowCommandRefusal(refused),
		);
		expect(crossed.details).toEqual({
			reasonCheck: "provider_account_login_exposed",
		});
		expect(agentProjectMoveFailure(crossed).message).toBe(words);
		// A check that isn't text doesn't cross; the code alone reads as before.
		const odd = agentSessionWindowCommandRefusal({
			...refused,
			details: { reasonCheck: { path: "/tmp" } },
		});
		expect(odd.details).toBeUndefined();
		expect(agentProjectMoveFailure(odd).message).toBe(
			loginSentence("agents.runtime.keptLogin.unavailable"),
		);
	});

	it("keeps across the window bridge whose login a kept source's reason is about (#2662)", () => {
		const crossed = new AgentSessionWindowCommandError(
			"refused",
			agentSessionWindowCommandRefusal({
				code: "agent_runtime_source_retained",
				details: {
					reasonCode: "codex_app_server_credential_unavailable",
					reasonLogin: "target",
					path: "/tmp",
				},
			}),
		);
		expect(crossed.details).toEqual({
			reasonCode: "codex_app_server_credential_unavailable",
			reasonLogin: "target",
		});
	});

	it("says what a move the backend already admitted waits on, across the window bridge too, and keeps its plan (#2662)", () => {
		// The registry's refusal names the check the admitted move waits on
		// beside its code alone.
		const waiting = {
			code: "provider_credential_profile_unavailable",
			details: {
				pendingCheck: "credential_file_untrusted",
				disposition: "retry_same",
			},
		};
		const words = t("agents.projectMove.underWay", {
			project: "Website",
			pending: t("agents.accountPending.signInFile"),
		});
		expect(agentProjectMoveFailure(waiting, "plan", "Website")).toEqual({
			message: words,
			startOver: false,
			underWay: true,
		});
		const crossed = new AgentSessionWindowCommandError(
			"refused",
			agentSessionWindowCommandRefusal(waiting),
		);
		expect(crossed.details).toEqual({
			pendingCheck: "credential_file_untrusted",
		});
		expect(agentProjectMoveFailure(crossed, "plan", "Website").message).toBe(
			words,
		);
		// Without a destination's name, a check this app doesn't word, or a
		// read that found nothing changed, it reads as before.
		for (const [cause, project] of [
			[waiting, undefined],
			[{ ...waiting, details: { pendingCheck: "credential_v9" } }, "Website"],
			[{ ...waiting, submitted: false }, "Website"],
		] as const) {
			expect(
				agentProjectMoveFailure(cause, "plan", project).message,
			).not.toContain("Website");
		}
	});

	it("says a move the read after its error found still driven, or couldn't learn of in time, across the window bridge too (#2662)", () => {
		const stop = {
			code: "agent_runtime_stop_outcome_unknown",
			outcome: "under_way",
		};
		const words = t("agents.projectMove.underWay", {
			project: "Website",
			pending: t("agents.changeUnderWay.waitsForStop"),
		});
		const unsure = {
			code: "backend_request_deadline_exceeded",
			outcome: "unconfirmed",
		};
		for (const [cause, message, underWay] of [
			[stop, words, true],
			[
				unsure,
				t("agents.projectMove.unconfirmed", { project: "Website" }),
				false,
			],
		] as const) {
			const crossed = new AgentSessionWindowCommandError(
				"refused",
				agentSessionWindowCommandRefusal(cause),
			);
			expect(crossed.outcome).toBe(cause.outcome);
			for (const failure of [cause, crossed])
				expect(agentProjectMoveFailure(failure, "plan", "Website")).toEqual({
					message,
					startOver: false,
					...(underWay && { underWay: true }),
				});
		}
		// An outcome the bridge doesn't know doesn't cross.
		expect(
			agentSessionWindowCommandRefusal({ ...stop, outcome: "finished" })
				.outcome,
		).toBeUndefined();
	});

	it("starts over after any step that wasn't submitted", () => {
		expect(
			agentProjectMoveFailure({
				code: "client_project_move_pending_input",
				submitted: false,
			}),
		).toEqual({ message: t("agents.projectMove.failed"), startOver: true });
	});

	it("keeps the plan when the outcome is unknown", () => {
		expect(agentProjectMoveFailure(new Error("response lost"))).toEqual({
			message: t("agents.projectMove.failed"),
			startOver: false,
		});
		expect(agentProjectMoveFailure(undefined)).toEqual({
			message: t("agents.projectMove.failed"),
			startOver: false,
		});
	});

	// Every code on the move contract's list, and the dialog's own look at the
	// source, with its words and whether a refused preview starts over.
	const CANNOT_MOVE: Record<string, readonly [string, boolean]> = {
		agent_project_move_already_in_project: ["agents.projectMove.alreadyThere", false],
		agent_project_move_project_not_registered: [
			"agents.projectMove.projectNotRegistered",
			true,
		],
		agent_project_move_history_unavailable: [
			"agents.projectMove.historyUnavailable",
			false,
		],
		agent_project_move_structured_unsupported: [
			"agents.projectMove.kindUnsupported",
			false,
		],
		conversation_project_move_unsupported: [
			"agents.projectMove.kindUnsupported",
			false,
		],
		agent_project_move_provider_version_unsupported: [
			"agents.projectMove.versionRequired",
			false,
		],
		agent_project_move_provider_version_unavailable: [
			"agents.projectMove.versionUnchecked",
			false,
		],
		agent_project_move_background_session: [
			"agents.projectMove.backgroundSession",
			false,
		],
		agent_project_move_source_unavailable: [
			"agents.projectMove.sourceChanging",
			true,
		],
		client_project_move_source_unavailable: [
			"agents.projectMove.sourceChanging",
			true,
		],
	};

	it.each(Object.entries(CANNOT_MOVE))(
		"says why the backend can't move it for %s (#2662)",
		(code, [key, startOver]) => {
			// Only the version is a limit no destination or retry changes (#3893).
			const limit = code === "agent_project_move_provider_version_unsupported" && {
				limit: true,
			};
			const message = t(key, { folder: "…" });
			const command = code === "agent_project_move_background_session" && {
				commands: ["claude agents --json --all", "claude stop <ID>"],
			};
			expect(agentProjectMoveFailure({ code }, "prepare")).toEqual({
				message,
				startOver,
				...limit,
				...command,
			});
			expect(message).not.toBe(key);
			// A reviewed plan keeps its plan unless a read found nothing changed.
			expect(agentProjectMoveFailure({ code })).toEqual({
				message,
				startOver: false,
				...limit,
				...command,
			});
			expect(agentProjectMoveFailure({ code, submitted: false })).toEqual({
				message,
				startOver: true,
				...limit,
				...command,
			});
		},
	);

	it("names the background session to stop when the backend is sure of it, across the window bridge too (#3893)", () => {
		const refused = (backgroundSessionId: string) => ({
			code: "agent_project_move_background_session",
			details: {
				backgroundSessionId,
				accountFolder: "/home/ada/accounts/claude-ada",
				agentFolder: "my-project",
				name: "private words",
			},
		});
		const crossed = agentSessionWindowCommandRefusal(refused("1a2b3c4d"));
		expect(crossed.details).toEqual({
			backgroundSessionId: "1a2b3c4d",
			accountFolder: "/home/ada/accounts/claude-ada",
			agentFolder: "my-project",
		});
		const claude = "CLAUDE_CONFIG_DIR=/home/ada/accounts/claude-ada claude";
		for (const cause of [refused("1a2b3c4d"), crossed])
			expect(agentProjectMoveFailure(cause, "prepare")).toMatchObject({
				message: t("agents.projectMove.backgroundSessionStop"),
				commands: [`${claude} stop 1a2b3c4d`],
			});
		expect(agentProjectMoveFailure(refused("a; b"), "prepare")).toMatchObject({
			message: t("agents.projectMove.backgroundSession", {
				folder: "my-project",
			}),
			commands: [`${claude} agents --json --all`, `${claude} stop <ID>`],
		});
	});

	it("words every cause the move contract lists, and only those (#2662)", () => {
		expect(
			Object.keys(CANNOT_MOVE)
				.filter((code) => !code.startsWith("client_"))
				.sort(),
		).toEqual([...agentProjectMoveRefusalCodes()].sort());
	});
});
