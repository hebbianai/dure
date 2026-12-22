import { describe, expect, it } from "vitest";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";

type Facts = Parameters<typeof chatComposerGate>[0];

/** A connected conversation with something written and nothing in the way. */
const OPEN: Facts = {
	disabled: false,
	draftMoving: false,
	replacing: false,
	switching: false,
	submitting: false,
	sessionReady: true,
	sessionSending: false,
	unconfirmedSend: false,
	providerExited: false,
	hasContent: true,
};

const READY = { kind: "ready" };
const closed = (reason: string) => ({ kind: "closed", reason });

describe("chatComposerGate", () => {
	it("takes text and opens Send for a connected conversation with something written", () => {
		expect(chatComposerGate(OPEN)).toEqual({ input: READY, send: READY });
	});

	it("closes the field and Send while the surface closed the conversation", () => {
		expect(chatComposerGate({ ...OPEN, disabled: true })).toEqual({
			input: closed("disabled"),
			send: closed("disabled"),
		});
	});

	it("closes the field and Send while the draft moves between windows", () => {
		expect(chatComposerGate({ ...OPEN, draftMoving: true })).toEqual({
			input: closed("draftMoving"),
			send: closed("draftMoving"),
		});
	});

	it("closes only the field while the runtime is replaced", () => {
		expect(chatComposerGate({ ...OPEN, replacing: true })).toEqual({
			input: closed("replacing"),
			send: READY,
		});
	});

	it("closes only Send while a pick waits for the backend's answer", () => {
		expect(chatComposerGate({ ...OPEN, switching: true })).toEqual({
			input: READY,
			send: closed("switching"),
		});
	});

	it("closes the field and Send while the composer's own send is on its way", () => {
		expect(chatComposerGate({ ...OPEN, submitting: true })).toEqual({
			input: closed("submitting"),
			send: closed("submitting"),
		});
	});

	it("closes the field and Send while the session is not ready", () => {
		expect(chatComposerGate({ ...OPEN, sessionReady: false })).toEqual({
			input: closed("sessionNotReady"),
			send: closed("sessionNotReady"),
		});
	});

	it("closes the field and Send while the session has a send in flight", () => {
		expect(chatComposerGate({ ...OPEN, sessionSending: true })).toEqual({
			input: closed("sending"),
			send: closed("sending"),
		});
	});

	it("closes only Send while the session keeps an unconfirmed send", () => {
		expect(chatComposerGate({ ...OPEN, unconfirmedSend: true })).toEqual({
			input: READY,
			send: closed("unconfirmed"),
		});
	});

	it("closes only Send once the provider has exited", () => {
		expect(chatComposerGate({ ...OPEN, providerExited: true })).toEqual({
			input: READY,
			send: closed("providerExited"),
		});
	});

	it("closes only Send while nothing is written or attached", () => {
		expect(chatComposerGate({ ...OPEN, hasContent: false })).toEqual({
			input: READY,
			send: closed("empty"),
		});
	});

	it("names the surface's own closing first, and an empty draft last", () => {
		expect(
			chatComposerGate({
				disabled: true,
				draftMoving: true,
				replacing: true,
				switching: true,
				submitting: true,
				sessionReady: false,
				sessionSending: true,
				unconfirmedSend: true,
				providerExited: true,
				hasContent: false,
			}),
		).toEqual({ input: closed("disabled"), send: closed("disabled") });
		expect(
			chatComposerGate({ ...OPEN, providerExited: true, hasContent: false }).send,
		).toEqual(closed("providerExited"));
	});
});
