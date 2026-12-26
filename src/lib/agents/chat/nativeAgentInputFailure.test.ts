import { describe, expect, it } from "vitest";
import { backendFailureCause } from "@/lib/agents/chat/backendFailure";
import {
	type NativeAgentInputFailure,
	nativeAgentInputFailure,
	nativeAgentInputFailureOver,
	nativeAgentInputMayHaveBeenWritten,
	nativeAgentUnreportedSinceStart,
	presentNativeAgentInputFailure,
} from "@/lib/agents/chat/nativeAgentInputFailure";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";

const AT = 1_797_144_120_000;
const failed = (code: string, message?: string): NativeAgentInputFailure =>
	message ? { code, message, atMs: AT } : { code, atMs: AT };
const UNCONFIRMED = [
	"agent_runtime_native_input_unconfirmed",
	"backend_request_deadline_exceeded",
	"backend_request_worker_failed",
	"backend_transport_eof",
	"backend_transport_timeout",
];
// What the app's backend coordinator answered while its CLI bootstrap kept
// failing (#1736).
const STARTUP_FAILED = failed(
	"backend_reconcile_cli_bootstrap_failed",
	"the local backend could not start; check the CLI installation and retry",
);
const OLDER = {
	version: "0.2.99",
	appVersion: "0.2.116",
} as const;

describe("an unconfirmed send", () => {
	it.each(UNCONFIRMED)("treats %s as possibly written and says so", (code) => {
		expect(nativeAgentInputMayHaveBeenWritten(failed(code))).toBe(true);
		expect(presentNativeAgentInputFailure(failed(code))).toEqual({
			message: t("agents.nativeChat.error.unconfirmed"),
			detail: code,
			atMs: AT,
			retry: false,
		});
		// It may be in the terminal: never offered again, and never blamed on
		// a backend that is down.
		expect(backendFailureCause(code)).toBeUndefined();
	});

	it("treats a refusal as not written", () => {
		expect(
			nativeAgentInputMayHaveBeenWritten(failed("hmux_agent_prompt_refused")),
		).toBe(false);
	});
});

describe("a send to an agent that has reported nothing since it started (#4104)", () => {
	const RESTS = {
		lifecycle: "running",
		activity: "waiting",
		source: "process_lifecycle",
	} as const;

	it("is told from one that reported, works or doesn't run", () => {
		expect(nativeAgentUnreportedSinceStart(RESTS)).toBe(true);
		// The person answered a startup question.
		expect(nativeAgentUnreportedSinceStart({ ...RESTS, source: "controller_input" })).toBe(true);
		for (const other of [
			{ source: "provider_event" },
			{ activity: "working", source: "controller_input" },
			{ lifecycle: "starting" },
			{ lifecycle: "exited" },
		] as const) {
			expect(nativeAgentUnreportedSinceStart({ ...RESTS, ...other })).toBe(false);
		}
	});

	it("changes the words of that refusal and of no other", () => {
		const notice = (code: string) =>
			presentNativeAgentInputFailure(failed(code), {}, false, true);
		expect(notice("agent_runtime_native_not_idle")).toMatchObject({
			message: t("agents.nativeChat.error.notReported"),
			inTerminal: true,
		});
		expect(notice("hmux_input_draft_pending")).toEqual(
			presentNativeAgentInputFailure(failed("hmux_input_draft_pending")),
		);
	});
});

describe("a refused send", () => {
	it("humanizes known refusals, shows a carried message, and keeps bare unknown tokens verbatim", () => {
		expect(
			presentNativeAgentInputFailure(failed("hmux_agent_prompt_refused")),
		).toEqual({
			message: t("agents.nativeChat.error.refused"),
			detail: "hmux_agent_prompt_refused",
			atMs: AT,
			retry: false,
		});
		expect(
			presentNativeAgentInputFailure(
				failed("hmux_input_draft_pending", "Host text"),
			),
		).toMatchObject({
			message: t("agents.nativeChat.error.terminalDraft"),
			detail: "hmux_input_draft_pending",
		});
		expect(
			presentNativeAgentInputFailure(
				failed("agent_runtime_native_request_invalid"),
			),
		).toMatchObject({
			message: t("agents.nativeChat.error.requestInvalid"),
			detail: "agent_runtime_native_request_invalid",
		});
		for (const code of [
			"agent_runtime_native_input_failed",
			"hmux_capability_missing",
		]) {
			expect(
				presentNativeAgentInputFailure(failed(code, "Carried sentence.")),
			).toEqual({
				message: "Carried sentence.",
				detail: code,
				atMs: AT,
				retry: false,
			});
		}
		expect(
			presentNativeAgentInputFailure(failed("hmux_capability_missing")),
		).toEqual({ message: "hmux_capability_missing", atMs: AT, retry: false });
		expect(
			presentNativeAgentInputFailure(
				failed("hmux_capability_missing", "hmux_capability_missing"),
			),
		).toEqual({ message: "hmux_capability_missing", atMs: AT, retry: false });
	});

	it("names what the backend's second look after a Host refusal found", () => {
		// The backend's English sentence goes along for older windows; this
		// one says it in the person's language, and nothing was written.
		for (const [code, key] of [
			[
				"agent_runtime_native_attention_pending",
				"agents.nativeChat.error.attentionPending",
			],
			["agent_runtime_native_not_idle", "agents.nativeChat.error.notIdle"],
			["agent_runtime_native_changed", "agents.nativeChat.error.changed"],
			["hmux_agent_prompt_runtime_changed", "agents.nativeChat.error.changed"],
		] as const) {
			const refusal = failed(code, "Backend sentence.");
			expect(presentNativeAgentInputFailure(refusal)).toEqual({
				message: t(key),
				detail: code,
				atMs: AT,
				retry: false,
			});
			expect(nativeAgentInputMayHaveBeenWritten(refusal)).toBe(false);
			expect(backendFailureCause(code)).toBeUndefined();
		}
	});

	it("stands until the next send, whatever the backend answers since", () => {
		expect(
			nativeAgentInputFailureOver(failed("hmux_agent_prompt_refused"), {
				answeredSince: true,
			}),
		).toBe(false);
		expect(
			nativeAgentInputFailureOver(failed("backend_transport_timeout"), {
				answeredSince: true,
			}),
		).toBe(false);
	});
});

describe("a send the backend failed", () => {
	it("keeps a queued send retryable without declaring the backend unreachable", () => {
		const code = "backend_transport_queue_timeout";
		expect(presentNativeAgentInputFailure(failed(code))).toMatchObject({
			message: t("agents.chat.error.deadline"), detail: code, retry: true,
		});
		expect(nativeAgentInputFailureOver(failed(code), { answeredSince: true })).toBe(true);
	});

	it("says the backend did not answer, not that the CLI installation is at fault", () => {
		const notice = presentNativeAgentInputFailure(STARTUP_FAILED);
		expect(notice).toEqual({
			message: t("agents.nativeChat.error.backendUnreachable"),
			detail: "backend_reconcile_cli_bootstrap_failed",
			atMs: AT,
			retry: true,
		});
		expect(notice.message).not.toContain("CLI");
		for (const code of [
			"backend_reconcile_failed",
			"backend_transport_startup_unavailable",
		]) {
			expect(
				presentNativeAgentInputFailure(failed(code, "Carried sentence.")),
			).toMatchObject({
				message: t("agents.nativeChat.error.backendUnreachable"),
				detail: code,
				retry: true,
			});
		}
	});

	it("never says a request that may have been written was not sent", () => {
		for (const code of [
			"backend_transport_unavailable",
			"backend_transport_recovery_timeout",
			"backend_transport_recovery_unavailable",
		]) {
			expect(
				presentNativeAgentInputFailure(failed(code, "Carried sentence.")),
			).toEqual({
				message: "Carried sentence.",
				detail: code,
				atMs: AT,
				retry: false,
			});
			expect(
				nativeAgentInputFailureOver(failed(code), { answeredSince: true }),
			).toBe(false);
		}
	});

	it("names an older backend's release and how the current one starts", () => {
		const older = t("agents.nativeChat.error.backendOlder", {
			version: "0.2.99",
			app: "0.2.116",
		});
		const olderRelease = t("agents.nativeChat.error.backendOlderRelease");
		const command = t("agents.nativeChat.error.backendOlderCommand", {
			command: "dure backend activate",
		});
		const notice = {
			detail: "backend_reconcile_cli_bootstrap_failed",
			atMs: AT,
			retry: true,
		};
		expect(presentNativeAgentInputFailure(STARTUP_FAILED, { older: OLDER })).toEqual({
			...notice,
			message: `${older} ${command}`,
		});
		// A full window starts it itself.
		expect(presentNativeAgentInputFailure(STARTUP_FAILED, { older: OLDER }, true)).toEqual(
			{
				...notice,
				message: older,
				startCurrent: "0.2.116",
			},
		);
		// Which release this computer's backend should run isn't known here, or
		// it is another computer's: nothing to start.
		expect(
			presentNativeAgentInputFailure(
				failed("backend_transport_capability_missing"),
				undefined,
				true,
			),
		).toEqual({
			...notice,
			detail: "backend_transport_capability_missing",
			message: `${olderRelease} ${command}`,
		});
		// A backend that predates the operation is older, whether or not its
		// release is known here.
		expect(
			presentNativeAgentInputFailure(
				failed("backend_transport_capability_missing", "Carried sentence."),
			).message,
		).toBe(`${olderRelease} ${command}`);
		expect(
			presentNativeAgentInputFailure(
				failed("backend_transport_capability_missing"),
				{ older: { ...OLDER, version: null } },
			).message,
		).toBe(`${olderRelease} ${command}`);
	});

	it("says that a current backend runs now, wherever it was started", () => {
		const current = { current: "0.2.116" };
		expect(
			presentNativeAgentInputFailure(
				failed("backend_transport_capability_missing"),
				current,
			),
		).toEqual({
			message: t("agents.nativeChat.error.currentStarted", { app: "0.2.116" }),
			atMs: AT,
			retry: true,
			over: true,
		});
		// What its release can't explain stays as it was.
		expect(presentNativeAgentInputFailure(STARTUP_FAILED, current).message).toBe(
			t("agents.nativeChat.error.backendUnreachable"),
		);
	});

	it("is over once the backend answers again, unless it is older than this app", () => {
		expect(
			nativeAgentInputFailureOver(STARTUP_FAILED, { answeredSince: false }),
		).toBe(false);
		expect(
			nativeAgentInputFailureOver(STARTUP_FAILED, { answeredSince: true }),
		).toBe(true);
		// An older backend keeps answering what it can; that does not make the
		// send possible.
		expect(
			nativeAgentInputFailureOver(
				failed("backend_transport_capability_missing"),
				{ answeredSince: true, older: OLDER },
			),
		).toBe(false);
		// Not even where this window does not know its release.
		expect(
			nativeAgentInputFailureOver(
				failed("backend_transport_capability_missing"),
				{ answeredSince: true },
			),
		).toBe(false);
	});
});

describe("nativeAgentInputFailure", () => {
	it("keeps a failure's token, its carried message and when it failed", () => {
		expect(
			nativeAgentInputFailure(
				new DureBackendRequestError("hmux_capability_missing", "Translated.", {
					kind: "transport",
				}),
				AT,
			),
		).toEqual({
			code: "hmux_capability_missing",
			message: "Translated.",
			atMs: AT,
		});
		expect(
			nativeAgentInputFailure({ code: "hmux_agent_prompt_refused" }, AT),
		).toEqual({ code: "hmux_agent_prompt_refused", atMs: AT });
		expect(nativeAgentInputFailure(new Error(""), AT)).toEqual({
			code: "agent_runtime_native_input_failed",
			atMs: AT,
		});
		expect(nativeAgentInputFailure("boom", AT)).toEqual({
			code: "agent_runtime_native_input_failed",
			atMs: AT,
		});
	});
});
