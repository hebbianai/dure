import { describe, expect, it } from "vitest";
import {
	presentActionError,
	presentBackendRefusal,
} from "@/lib/agents/chat/actionErrorPresentation";
import { cloudInputRefusal } from "@/lib/agents/chat/agentChatConnectionError";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

it("leaves other clouds' refusals and a local Codex limit to their provider", () => {
	const refused = (providerCode: string) => new DureBackendRequestError(
		"agent_conversation_provider_failed",
		"Provider's own words",
		{ kind: "operation", disposition: "terminal" },
		{ providerCode },
	);
	const remote = chatComposerSessionFixture("antigravity").page!;
	remote.place = { kind: "cloud" };
	expect(cloudInputRefusal(refused("cloud_owner_required"), remote)).toBeUndefined();
	expect(cloudInputRefusal(refused("usage_limit"), chatComposerSessionFixture("codex").page)).toBeUndefined();
});

it("keeps an unconfirmed cloud send under its original ID for Retry", () => {
	const retry = new DureBackendRequestError(
		"agent_conversation_provider_failed",
		"Retry the same input",
		{ kind: "operation", disposition: "retry_same" },
		{ providerCode: "cloud_turn_failed", clientMessageId: "prompt" },
	);
	const page = chatComposerSessionFixture("codex").page!;
	page.place = { kind: "cloud" };
	expect(cloudInputRefusal(retry, page)).toBeUndefined();
});

describe("presentActionError", () => {
	it("humanizes catalogued backend tokens and keeps the raw detail", () => {
		expect(presentActionError("agent_conversation_provider_failed")).toEqual({
			message: t("agents.chat.error.providerFailed"),
			detail: "agent_conversation_provider_failed",
		});
		expect(presentActionError("backend_request_deadline_exceeded")).toEqual({
			message: t("agents.chat.error.deadline"),
			detail: "backend_request_deadline_exceeded",
		});
	});

	it("renders unrecognized tokens verbatim with no detail", () => {
		expect(presentActionError("something_novel_went_wrong")).toEqual({
			message: "something_novel_went_wrong",
		});
	});
});

describe("presentBackendRefusal", () => {
	it("keeps a refusal's own words verbatim with its code as the detail", () => {
		expect(
			presentBackendRefusal({
				code: "agent_conversation_provider_failed",
				message: "launch_failed: Claude needs to sign in again",
			}),
		).toEqual({
			message: "launch_failed: Claude needs to sign in again",
			detail: "agent_conversation_provider_failed",
		});
	});

	it("humanizes a refusal that carries only its code", () => {
		expect(
			presentBackendRefusal({
				code: "agent_conversation_conflict",
				message: "agent_conversation_conflict",
			}),
		).toEqual(presentActionError("agent_conversation_conflict"));
	});
});
