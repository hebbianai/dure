import { beforeEach, describe, expect, it } from "vitest";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import type { HmuxSessionSummary } from "@/lib/ipc";
import {
	hmuxPaneSessionLabel,
	paneHealthDetail,
} from "@/lib/workspace/pane/paneHealthDetail";

const metadata: HmuxSessionSummary = {
	sessionId: "standalone_abc",
	sessionName: "web-dev",
	workspaceId: "ws-1",
	sessionClass: "standalone",
	lifecycle: "ready",
	hostBuildVersion: "0.1.1+abcdef123456",
	terminalEpoch: "1",
	outputSeq: "0",
	capabilities: [],
};

describe("hmuxPaneSessionLabel", () => {
	it("names the session, falls back to its id, then to the runtime", () => {
		expect(hmuxPaneSessionLabel("web-dev", "s1")).toBe("web-dev");
		expect(hmuxPaneSessionLabel("", "s1")).toBe("Hmux s1");
		expect(hmuxPaneSessionLabel(undefined, "s1")).toBe("Hmux s1");
		expect(hmuxPaneSessionLabel(undefined, undefined)).toBe("Hmux");
	});
});

const nothing = { sessionLabel: "Hmux", metadata: undefined, health: undefined };
const lines = (detail: ReturnType<typeof paneHealthDetail>) =>
	detail.groups.flatMap(({ facts }) => facts.map(({ label }) => label));

describe("paneHealthDetail", () => {
	beforeEach(() => setLang("en"));

	it.each([
		["notResponding", "This pane's session stopped answering."],
		["recovering", "Dure is trying to connect this pane to its session."],
		[
			"connectionError",
			"This pane isn't connected to its session. If the pane shows Reconnect or Resume session, select it.",
		],
	] as const)("says %s first, with the step a person can take", (chip, says) => {
		expect(paneHealthDetail({ chip, ...nothing }).says).toBe(says);
	});

	it("names the step as the button does in the person's language", async () => {
		await ensureLangLoaded("ko");
		setLang("ko");
		const { says } = paneHealthDetail({ chip: "connectionError", ...nothing });
		expect(says).toContain(t("terminal.recovery.reconnect"));
		expect(says).toContain(t("terminal.recovery.resume"));
	});

	it("lists the reason, identity, host build, policy and every health receipt it has", () => {
		const detail = paneHealthDetail({
			chip: "connectionError",
			sessionLabel: "web-dev",
			metadata: {
				...metadata,
				retirementPolicy: {
					kind: "after_graceful_last_client_departure_v1",
					gracePeriodMs: 5_000,
				},
				health: "stale_transport",
				diagnostic: {
					code: "hmux_stale_transport",
					message: "health check failed",
					retry: "refresh_session_census",
				},
			},
			health: {
				reason: "transport_closed",
				terminalEpoch: "1",
				receivedSequence: 5,
				presentedSequence: 4,
			},
		});
		expect(lines(detail)).toEqual([
			"Reason: The connection to the session closed.",
			"Session name: web-dev",
			"Session type: Standalone",
			"Host build: 0.1.1+abcdef123456",
			"Auto-clean up after closing the last pane",
			"Pane connection: Connection error",
			"Terminal epoch: 1",
			"Received seq: 5",
			"Presented seq: 4",
			"Details: transport_closed",
			"Diagnostic: stale_transport · hmux_stale_transport · health check failed · refresh_session_census",
		]);
		// The reason stands alone, and only the codes wrap as codes.
		expect(detail.groups.map(({ facts }) => facts.length)).toEqual([1, 10]);
		expect(
			detail.groups.flatMap(({ facts }) =>
				facts.filter(({ code }) => code).map(({ id }) => id),
			),
		).toEqual(["details", "diagnostic"]);
	});

	it("says a managed session's type in words", () => {
		expect(
			lines(
				paneHealthDetail({
					chip: "notResponding",
					sessionLabel: "web-dev",
					metadata: { ...metadata, sessionClass: "managed" },
					health: undefined,
				}),
			),
		).toContain("Session type: Managed");
	});

	it("keeps a reason it has no words for as it came", () => {
		const facts = lines(
			paneHealthDetail({
				chip: "connectionError",
				...nothing,
				health: { reason: "something_new: it broke" },
			}),
		);
		expect(facts[0]).toBe("Reason: something_new: it broke");
		expect(facts.join("\n")).not.toContain("Details");
	});

	it("says the state and the pane's connection when nothing else is known", () => {
		const detail = paneHealthDetail({ chip: "notResponding", ...nothing });
		expect(detail.says).toBe("This pane's session stopped answering.");
		expect(lines(detail)).toEqual([
			"Session name: Hmux",
			"Pane connection: Not responding",
		]);
	});

	it("keeps a sequence of zero", () => {
		expect(
			lines(
				paneHealthDetail({
					chip: "recovering",
					...nothing,
					health: { receivedSequence: 0 },
				}),
			),
		).toContain("Received seq: 0");
	});
});
