import { describe, expect, it } from "vitest";
import type { AgentChatProviderResume } from "@/lib/agents/chat/agentChatSessionView";
import { sessionExitDetail } from "@/lib/agents/chat/lifecycleRowPresentation";
import { presentProviderExit } from "@/lib/agents/chat/providerExitPresentation";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";

const EXIT = { itemId: "lifecycle-2", reason: "exit 143" };
const ENDED = { message: t("sessions.recovery.ended"), detail: "exit 143" };
const resume = t("agents.chat.resumeSession");
const resuming = t("agents.chat.resumingSession");

describe("presentProviderExit", () => {
	it.each<
		[
			string,
			AgentChatProviderResume | undefined,
			string,
			boolean,
			ReturnType<typeof presentProviderExit>["outcome"],
		]
	>([
		["no Resume yet", undefined, resume, false, undefined],
		[
			"a Resume running",
			{ exitItemId: "lifecycle-2", state: "resuming" },
			resuming,
			true,
			undefined,
		],
		[
			"a relaunch the conversation does not show yet",
			{
				exitItemId: "lifecycle-2",
				state: "relaunched",
				runtime: { runtimeGeneration: "runtime-2", providerEpoch: "query-2" },
			},
			resuming,
			true,
			undefined,
		],
		[
			"a Resume that did not restart it",
			{ exitItemId: "lifecycle-2", state: "not_restarted" },
			resume,
			false,
			{ message: t("agents.chat.resumeNotRestarted") },
		],
		[
			"a Resume the backend refused in its own words",
			{
				exitItemId: "lifecycle-2",
				state: "failed",
				refusal: {
					code: "agent_conversation_provider_failed",
					message: "launch_failed: Claude needs to sign in again",
				},
			},
			resume,
			false,
			{
				message: t("agents.chat.resumeFailed", {
					reason: "launch_failed: Claude needs to sign in again",
				}),
				detail: "agent_conversation_provider_failed",
			},
		],
		[
			"a Resume refused for a check of the account's folder, without its code",
			{
				exitItemId: "lifecycle-2",
				state: "failed",
				refusal: {
					code: "agent_conversation_runtime_unavailable",
					message: "The account can't be used. Fix it, then try again.",
					loginFailure: "managed_provider_credential_unavailable",
					check: "credential_file_untrusted",
				},
			},
			resume,
			false,
			{
				message: t("agents.chat.resumeFailed", {
					reason: "The account can't be used. Fix it, then try again.",
				}),
			},
		],
		[
			"a Resume refused with a bare code",
			{
				exitItemId: "lifecycle-2",
				state: "failed",
				refusal: {
					code: "agent_conversation_conflict",
					message: "agent_conversation_conflict",
				},
			},
			resume,
			false,
			{
				message: t("agents.chat.resumeFailed", {
					reason: t("agents.chat.error.conflict"),
				}),
				detail: "agent_conversation_conflict",
			},
		],
		[
			"a Resume of an earlier exit",
			{ exitItemId: "lifecycle-0", state: "not_restarted" },
			resume,
			false,
			undefined,
		],
	])("presents %s", (_name, state, action, pending, outcome) => {
		expect(presentProviderExit(EXIT, state)).toEqual({
			ended: ENDED,
			action,
			pending,
			...(outcome && { outcome }),
		});
	});

	it("names no detail for a clean exit", () => {
		expect(
			presentProviderExit({ itemId: "lifecycle-2", reason: null }, undefined)
				.ended,
		).toEqual({ message: t("sessions.recovery.ended") });
	});

	it("says the draft waits for a Resume once the backend refused a message", () => {
		expect(presentProviderExit(EXIT, undefined, true).ended).toEqual({
			message: t("agents.chat.providerExited"),
			detail: "exit 143",
		});
	});

	it("holds Resume until the backend starts the session again", () => {
		const exit = {
			itemId: "lifecycle-2",
			reason: "runtime_start_failed",
			heldUntilMs: 2_000,
		};
		const held = presentProviderExit(exit, undefined, false, 1_999);
		expect(held.ended).toEqual({
			message: t("sessions.recovery.ended"),
			detail: "runtime_start_failed",
			cause: sessionExitDetail("runtime_start_failed", 2_000),
		});
		expect(held.heldUntilMs).toBe(2_000);
		expect(
			presentProviderExit(exit, undefined, false, 2_000).heldUntilMs,
		).toBeUndefined();
	});
});

it("says a Chat that its backend put to rest rests, unless it ended for a reason or refused a message (#3928)", () => {
	const ended = (reason: string | null, refused = false) =>
		presentProviderExit({ itemId: "exit", reason }, undefined, refused, 2_000, 1_000).ended.message;
	expect(ended(null)).toBe(t("sessions.recovery.resting", { time: momentLabel(1_000, 2_000) }));
	expect(ended("exit 143")).toBe(t("sessions.recovery.ended"));
	expect(ended(null, true)).toBe(t("agents.chat.providerExited"));
});
