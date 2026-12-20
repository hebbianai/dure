import { describe, expect, it } from "vitest";
import { agentProjectMoveFailure } from "@/lib/agents/agentProjectMoveFailure";
import { t } from "@/lib/i18n";

const kept = (reasonCode?: string) => ({
	code: "agent_runtime_source_retained",
	...(reasonCode ? { details: { reasonCode } } : {}),
});
// The Agent's large window gets the step's refusal over the window bridge,
// with the backend's reason at the top level.
const keptAcrossWindows = (reasonCode: string) => ({
	code: "agent_runtime_source_retained",
	reasonCode,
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
			"kept on its own login, across windows",
			keptAcrossWindows("codex_app_server_credential_unavailable"),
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

	it("starts over after any step that wasn't submitted", () => {
		expect(
			agentProjectMoveFailure({
				code: "client_project_move_pending_input",
				submitted: false,
			}),
		).toEqual({ message: t("agents.projectMove.failed"), startOver: true });
	});

	it("keeps the plan when the outcome is unknown or the provider version is unsafe", () => {
		expect(agentProjectMoveFailure(new Error("response lost"))).toEqual({
			message: t("agents.projectMove.failed"),
			startOver: false,
		});
		expect(agentProjectMoveFailure(undefined)).toEqual({
			message: t("agents.projectMove.failed"),
			startOver: false,
		});
		expect(
			agentProjectMoveFailure({
				code: "agent_project_move_provider_version_unverified",
			}),
		).toEqual({
			message: t("agents.projectMove.versionRequired"),
			startOver: false,
		});
	});
});
