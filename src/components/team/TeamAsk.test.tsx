// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { untilTime } from "@/components/team/SecretLifetime";
import { SecretCard, TeamAsk } from "@/components/team/TeamAsk";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamDecidedCount, TeamDecisionsProvider } from "@/components/team/TeamDecisions";
import { t } from "@/lib/i18n";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { createProjectDecisions, type ProjectDecisions, type TeamDecision } from "@/lib/team/projectDecisions";
import { momentLabel } from "@/lib/ui/moment";
import { useStore } from "@/store";
import { letItStand } from "@/test/letItStand";
import {
	type TeamAsk as Ask,
	type ServerOnce,
	type TeamChannelsActions,
	type TeamHeldSecret,
	type TeamMessage,
	type TeamSecretActions,
	conversationKey,
} from "@/lib/team/teamModel";

const viewer = "prn-me";
const key = conversationKey("o", "dm-1");

function message(seq: number, author: string, extra: Partial<TeamMessage> = {}): TeamMessage {
	return {
		id: `m-${seq}`,
		conversation: "dm-1",
		seq,
		author,
		body: `Message ${seq}`,
		mentions: [],
		clientId: `c-${seq}`,
		createdAtMs: seq,
		replies: 0,
		...extra,
	};
}

const yesNo: Ask["response"] = {
	kind: "select",
	options: [
		{ id: "o1", label: "Yes" },
		{ id: "o2", label: "Not now" },
	],
	minSelections: 1,
	maxSelections: 1,
};

type Outcome = Awaited<ReturnType<TeamChannelsActions["answer"]>>;

/** The card under `asked`, in a conversation holding `messages` too, whose
 * answers end as `outcome`. */
function shows(
	asked: TeamMessage,
	messages: TeamMessage[] = [],
	outcome: Outcome = { taken: true },
	decisions?: ProjectDecisions,
) {
	const answer = vi.fn<TeamChannelsActions["answer"]>(async () => outcome);
	const source = {
		snapshot: {
			viewer,
			organizations: [{ id: "o", name: "Me", personal: true, granted: [] }],
			conversations: new Map([["o", [{ key, conversation: { id: "dm-1", kind: "dm" } }]]]),
			directory: new Map(),
			messages: new Map([[key, [asked, ...messages]]]),
		},
		actions: { answer },
	} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
	render(
		<TeamChannelsProvider source={source}>
			<TeamDecisionsProvider decisions={decisions}>
				<TeamAsk conversation={key} message={asked} />
			</TeamDecisionsProvider>
		</TeamChannelsProvider>,
	);
	return answer;
}

const button = (name: string) => screen.getByRole("button", { name });

afterEach(cleanup);

describe("the card under an agent's question", () => {
	it("sends a single choice with one click", async () => {
		const answer = shows(message(3, "agent", { ask: { response: yesNo, state: "open" } }));
		const options = screen.getByRole("group", { name: t("team.question.options") });
		expect(options.contains(button("Not now"))).toBe(true);
		expect(button("Not now").getAttribute("aria-pressed")).toBe("false");
		expect(button("Not now").getAttribute("data-variant")).toBe("outline");
		// It may be meant for what stood there before.
		fireEvent.click(button("Not now"));
		await letItStand();
		expect(answer).not.toHaveBeenCalled();
		fireEvent.click(button("Not now"));
		await waitFor(() => expect(answer).toHaveBeenCalledWith(key, 3, { kind: "select", optionIds: ["o2"] }));
	});

	it("takes one answer: one the host took or keeps to send again is the answer", async () => {
		for (const outcome of [{ taken: true }, { taken: false, notice: { reason: "not_sent" } }] as Outcome[]) {
			const answer = shows(message(3, "agent", { ask: { response: yesNo, state: "open" } }), [], outcome);
			await letItStand();
			fireEvent.click(button("Not now"));
			await waitFor(() => expect(button("Yes")).toHaveProperty("disabled", true));
			fireEvent.click(button("Yes"));
			expect(answer).toHaveBeenCalledTimes(1);
			cleanup();
		}
		// A refusal leaves the question to answer again.
		shows(message(3, "agent", { ask: { response: yesNo, state: "open" } }), [], {
			taken: false,
			notice: { reason: "unavailable" },
		});
		await letItStand();
		fireEvent.click(button("Not now"));
		await waitFor(() => expect(button("Yes")).toHaveProperty("disabled", false));
	});

	it("sends several choices together, within the question's bounds", async () => {
		const answer = shows(
			message(3, "agent", { ask: { response: { ...yesNo, minSelections: 1, maxSelections: 2 }, state: "open" } }),
		);
		expect(button(t("team.question.send"))).toHaveProperty("disabled", true);
		// It sends the card, on its own line: it is not one of the choices.
		expect(screen.getByRole("group").contains(button(t("team.question.send")))).toBe(false);
		await letItStand();
		fireEvent.click(button("Yes"));
		fireEvent.click(button("Not now"));
		fireEvent.click(button(t("team.question.send")));
		await waitFor(() => expect(answer).toHaveBeenCalledWith(key, 3, { kind: "select", optionIds: ["o1", "o2"] }));
	});

	it("sends its fields at once, filled in as the agent filled them and trimmed", async () => {
		const answer = shows(
			message(3, "agent", {
				ask: {
					response: {
						kind: "fields",
						fields: [
							{ id: "when", label: "When should it go out?", value: "Tomorrow, 9:00 AM" },
							{ id: "who", label: "Who signs it off?" },
						],
					},
					state: "open",
				},
			}),
		);
		expect(screen.getByLabelText("When should it go out?")).toHaveProperty("value", "Tomorrow, 9:00 AM");
		fireEvent.change(screen.getByLabelText("Who signs it off?"), { target: { value: "  Ana " } });
		fireEvent.click(button(t("team.question.send")));
		await waitFor(() =>
			expect(answer).toHaveBeenCalledWith(key, 3, {
				kind: "fields",
				values: [
					{ id: "when", value: "Tomorrow, 9:00 AM" },
					{ id: "who", value: "Ana" },
				],
			}),
		);
	});

	it("shows what was chosen or filled in once answered, and takes no other answer", () => {
		shows(message(3, "agent", { ask: { response: yesNo, state: "answered", settledBy: 4 } }), [
			message(4, viewer, { body: "Not now", answers: { seq: 3, value: { kind: "select", optionIds: ["o2"] } } }),
		]);
		expect(button("Not now").getAttribute("aria-pressed")).toBe("true");
		expect(button("Yes")).toHaveProperty("disabled", true);
		cleanup();
		shows(
			message(3, "agent", {
				ask: { response: { kind: "fields", fields: [{ id: "when", label: "When?" }] }, state: "answered", settledBy: 4 },
			}),
			[message(4, viewer, { answers: { seq: 3, value: { kind: "fields", values: [{ id: "when", value: "Monday" }] } } })],
		);
		expect(screen.getByLabelText("When?")).toHaveProperty("value", "Monday");
		expect(screen.getByLabelText("When?")).toHaveProperty("disabled", true);
		expect(screen.queryByRole("button", { name: t("team.question.send") })).toBeNull();
	});

	it("says a question was answered in words, withdrawn, or not answered in time", () => {
		shows(message(3, "agent", { ask: { response: yesNo, state: "answered", settledBy: 4 } }), [message(4, viewer)]);
		screen.getByText(t("team.question.answeredInWords"));
		cleanup();
		shows(message(3, "agent", { ask: { response: yesNo, state: "withdrawn" } }));
		screen.getByText(t("team.question.withdrawn"));
		expect(button("Yes")).toHaveProperty("disabled", true);
		cleanup();
		shows(message(3, "agent", { ask: { response: yesNo, state: "passed" } }));
		screen.getByText(t("team.question.passed"));
	});

	it("shows a form it can't draw as only that a newer Dure can answer: no field, no hint to answer in words", () => {
		shows(message(3, "agent", { ask: { response: { kind: "unknown" }, state: "open" } }));
		const card = document.querySelector("[data-slot=team-ask]");
		expect(card?.textContent).toBe(t("team.question.newerDure"));
		expect(card?.querySelector("input, button")).toBeNull();
	});

	it("is answered only by the person it asks", () => {
		shows(message(3, viewer, { ask: { response: yesNo, state: "open" } }));
		expect(button("Yes")).toHaveProperty("disabled", true);
	});
});

const PROJECT = "/work/dure/.git";

const decided = (number: number, extra: Partial<TeamDecision> = {}): TeamDecision => ({
	number,
	project: PROJECT,
	question: `Question ${number}?`,
	answer: "Yes",
	askedBy: "agent",
	decidedAtMs: Date.now(),
	conversation: "dm-1",
	seq: 3,
	...extra,
});

/** A backend whose list for the project starts as `list`: a keep adds the
 * question it names under the next number, and lets `left` go. */
function backend(list: TeamDecision[], left?: TeamDecision) {
	const query = vi.fn(async () => ({ schemaVersion: 1, answer: { answer: "decisions", with: list } }));
	const command = vi.fn(async (change: unknown) => {
		const asked = change as { do: string; number?: number; seq?: number };
		if (asked.do === "keep_decision") {
			const number = Math.max(0, ...list.map((each) => each.number)) + 1;
			list = [...list.filter((each) => each !== left), decided(number, { seq: asked.seq })];
			return { schemaVersion: 1, reply: { reply: "decided", number, ...(left ? { left } : {}) } };
		}
		list = list.filter((each) => each.number !== asked.number);
		return { schemaVersion: 1, reply: { reply: "done" } };
	});
	return { calls: { query, command }, decisions: createProjectDecisions({ query, command }) };
}

const answeredYes = (extra: Partial<Ask> = {}) =>
	message(3, "agent", { ask: { response: yesNo, state: "answered", settledBy: 4, project: PROJECT, ...extra } });
const yes = message(4, viewer, { answers: { seq: 3, value: { kind: "select", optionIds: ["o1"] } } });

describe("keeping an answer for the project (#2846)", () => {
	it("keeps an answer chosen on its card in one click, says where, and takes it back", async () => {
		const { calls, decisions } = backend([]);
		shows(answeredYes(), [yes], { taken: true }, decisions);
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.keep") }));
		await screen.findByRole("button", { name: t("team.decisions.kept", { project: "dure" }) });
		expect(calls.command).toHaveBeenCalledWith({ do: "keep_decision", conversation: "dm-1", seq: 3 });
		fireEvent.click(button(t("team.decisions.undo")));
		await screen.findByRole("button", { name: t("team.decisions.keep") });
		expect(calls.command).toHaveBeenLastCalledWith({ do: "remove_decision", number: 1 });
	});

	it("shows one kept before as kept, without an Undo of its own", async () => {
		const { decisions } = backend([decided(7)]);
		shows(answeredYes(), [yes], { taken: true }, decisions);
		await screen.findByRole("button", { name: t("team.decisions.kept", { project: "dure" }) });
		expect(screen.queryByRole("button", { name: t("team.decisions.undo") })).toBeNull();
	});

	it("names the oldest decision a full list let go, and still does after Undo: it stays gone", async () => {
		const oldest = decided(1, { question: "Store notes: English only?", seq: 9 });
		const { decisions } = backend([oldest], oldest);
		shows(answeredYes(), [yes], { taken: true }, decisions);
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.keep") }));
		const left = t("team.decisions.left", { question: "Store notes: English only?" });
		await screen.findByText(left);
		fireEvent.click(button(t("team.decisions.undo")));
		await screen.findByRole("button", { name: t("team.decisions.keep") });
		expect(screen.getByText(left)).toBeDefined();
	});

	it("offers nothing until the project's list was read: a kept answer never offers itself first", async () => {
		const query = vi.fn(() => new Promise<unknown>(() => {}));
		shows(answeredYes(), [yes], { taken: true }, createProjectDecisions({ query, command: vi.fn() }));
		await waitFor(() => expect(query).toHaveBeenCalled());
		expect(screen.queryByRole("button", { name: t("team.decisions.keep") })).toBeNull();
	});

	it("keeps the list open when its own decision is taken away there, and offers it again once closed", async () => {
		const { decisions } = backend([]);
		const onContextMenu = vi.fn();
		const source = {
			snapshot: {
				viewer,
				organizations: [{ id: "o", name: "Me", personal: true, granted: [] }],
				conversations: new Map(),
				directory: new Map(),
				messages: new Map([[key, [answeredYes(), yes]]]),
			},
			actions: { answer: vi.fn() },
		} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
		render(
			// The message the card is on, with its own menu.
			<div onContextMenu={onContextMenu}>
				<TeamChannelsProvider source={source}>
					<TeamDecisionsProvider decisions={decisions}>
						<TeamAsk conversation={key} message={answeredYes()} />
					</TeamDecisionsProvider>
				</TeamChannelsProvider>
			</div>,
		);
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.keep") }));
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.kept", { project: "dure" }) }));
		const list = await screen.findByRole("dialog", { name: t("team.decisions.title", { project: "dure" }) });
		// A right click in the list is not one on the message, nor on the page:
		// the web view's own menu stays closed too.
		expect(fireEvent.contextMenu(list)).toBe(false);
		expect(onContextMenu).not.toHaveBeenCalled();
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.remove") }));
		await screen.findByText(t("team.decisions.removed"));
		expect(list.isConnected).toBe(true);
		fireEvent.keyDown(list, { key: "Escape" });
		await screen.findByRole("button", { name: t("team.decisions.keep") });
	});

	it("lists what was decided from the line, and takes one away there", async () => {
		const { calls, decisions } = backend([decided(1, { seq: 9, question: "Which login?", answer: "Start fresh" }), decided(2)]);
		shows(answeredYes(), [yes], { taken: true }, decisions);
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.kept", { project: "dure" }) }));
		const list = await screen.findByRole("dialog", { name: t("team.decisions.title", { project: "dure" }) });
		// The list takes the focus, never its first ×.
		await waitFor(() => expect(document.activeElement).toBe(list));
		const rows = await waitFor(() => {
			const found = list.querySelectorAll('[data-slot="team-decided-row"]');
			expect(found).toHaveLength(2);
			return found;
		});
		// The newest first.
		expect(rows[0]?.textContent).toContain("Question 2?");
		expect(rows[1]?.textContent).toContain("Start fresh");
		const removes = screen.getAllByRole("button", { name: t("team.decisions.remove") });
		fireEvent.click(removes[1] as HTMLElement);
		// Taken away, it says so in its place, with the way to keep it again.
		const removed = await waitFor(() => {
			const found = list.querySelector('[data-slot="team-decided-removed"]');
			expect(found?.textContent).toContain(t("team.decisions.removed"));
			return found as HTMLElement;
		});
		expect(list.querySelectorAll('[data-slot="team-decided-row"]')).toHaveLength(1);
		expect(calls.command).toHaveBeenLastCalledWith({ do: "remove_decision", number: 1 });
		fireEvent.click(removed.querySelector("button") as HTMLElement);
		await waitFor(() => expect(list.querySelectorAll('[data-slot="team-decided-row"]')).toHaveLength(2));
		expect(calls.command).toHaveBeenLastCalledWith({ do: "keep_decision", conversation: "dm-1", seq: 9 });
		expect(list.querySelector('[data-slot="team-decided-removed"]')).toBeNull();
	});

	it("counts what stands in the head, only while one does, and keeps the list open past its last ×", async () => {
		const empty = backend([]);
		const { container } = render(
			<TeamDecisionsProvider decisions={empty.decisions}>
				<TeamDecidedCount project={PROJECT} />
			</TeamDecisionsProvider>,
		);
		await waitFor(() => expect(empty.calls.query).toHaveBeenCalled());
		expect(container.textContent).toBe("");
		cleanup();
		const { calls, decisions } = backend([decided(4)]);
		render(
			<TeamDecisionsProvider decisions={decisions}>
				<TeamDecidedCount project={PROJECT} />
			</TeamDecisionsProvider>,
		);
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.count", { n: 1 }) }));
		const list = await screen.findByRole("dialog", { name: t("team.decisions.title", { project: "dure" }) });
		fireEvent.click(await screen.findByRole("button", { name: t("team.decisions.remove") }));
		await waitFor(() => expect(calls.command).toHaveBeenLastCalledWith({ do: "remove_decision", number: 4 }));
		await screen.findByText(t("team.decisions.removed"));
		expect(list.isConnected).toBe(true);
		// Closed, nothing stands, and nothing is shown.
		fireEvent.keyDown(list, { key: "Escape" });
		await waitFor(() => expect(screen.queryByRole("button", { name: t("team.decisions.count", { n: 0 }) })).toBeNull());
	});

	it("offers nothing for leave, for an answer in words, for the person's own question, or where nothing is kept", async () => {
		const offered = () => screen.queryByRole("button", { name: t("team.decisions.keep") });
		const { decisions } = backend([]);
		shows(answeredYes({ permission: true }), [yes], { taken: true }, decisions);
		expect(offered()).toBeNull();
		cleanup();
		shows(answeredYes(), [message(4, viewer, { answers: { seq: 3 } })], { taken: true }, decisions);
		expect(offered()).toBeNull();
		cleanup();
		shows({ ...answeredYes(), author: viewer }, [yes], { taken: true }, decisions);
		expect(offered()).toBeNull();
		cleanup();
		shows(answeredYes(), [yes]);
		expect(offered()).toBeNull();
		cleanup();
		// The same answer, where the backend keeps decisions, is offered.
		shows(answeredYes(), [yes], { taken: true }, decisions);
		expect(await screen.findByRole("button", { name: t("team.decisions.keep") })).toBeDefined();
	});
});

describe("the card of a value an agent's command asks for (#2843)", () => {
	const secret: Extract<Ask["response"], { kind: "secret" }> = {
		kind: "secret",
		label: "npm token",
		name: "NPM_TOKEN",
		command: "npm publish --tag next",
		folder: "/work/app",
	};
	const asked = (ask: Partial<Ask> = {}) => message(3, "agent", { ask: { response: secret, state: "open", ...ask } });
	const gave = message(4, viewer, { createdAtMs: Date.now(), answers: { seq: 3, value: { kind: "secret", given: true } } });
	const held = (state: TeamHeldSecret["state"], untilMs = Date.now() + 3_600_000): TeamHeldSecret => ({
		seq: 3,
		givenAtMs: 1,
		untilMs,
		state,
	});

	/** The card under `card`, where this computer's backend takes values when
	 * `holds` is given: what it holds of the conversation's cards, read
	 * again after each change. `server`: the conversation is on a server's
	 * backend, named so. */
	function showsSecret(
		card: TeamMessage,
		messages: TeamMessage[] = [],
		holds?: () => TeamHeldSecret[],
		server?: { name: string; watch: TeamChannelsActions["watchAnsweringPhone"]; once?: ServerOnce; profile?: string },
		release: TeamSecretActions["release"] = "once",
		more?: Pick<TeamSecretActions, "check" | "sent" | "kept">,
	) {
		const answer = vi.fn<TeamChannelsActions["answer"]>(async () => ({ taken: true }));
		const secrets = holds && {
			...more,
			release,
			give: vi.fn<TeamSecretActions["give"]>(async () => ({ taken: true })),
			takeBack: vi.fn<TeamSecretActions["takeBack"]>(async () => ({ taken: true })),
			held: vi.fn<TeamSecretActions["held"]>(async () => holds()),
		};
		const source = {
			snapshot: {
				viewer,
				organizations: [{ id: "o", name: "Me", personal: true, granted: [], ...(server ? { server: server.name } : {}) }],
				conversations: new Map([["o", [{ key, conversation: { id: "dm-1", kind: "dm", parties: [viewer, "partner"] } }]]]),
				directory: new Map([["partner", { name: "Mint" }], ["agent", { name: server ? "Writer" : "agent", kind: "agent", agentId: "agent-1" }]]),
				messages: new Map([[key, [card, ...messages]]]),
			},
			actions: { answer, serverOnce: server?.once && { profile: server.profile ?? server.name, exchange: server.once }, watchAnsweringPhone: server?.watch, ...(secrets ? { secrets } : {}) },
		} as unknown as NonNullable<Parameters<typeof TeamChannelsProvider>[0]["source"]>;
		const show = (current: TeamMessage, heard: TeamMessage[]) => (
			<TeamChannelsProvider source={{ ...source, snapshot: { ...source.snapshot, messages: new Map([[key, [current, ...heard]]]) } }}>
				{more?.sent ? (
					<SecretCard message={current} conversation={key} closed={false}>fallback</SecretCard>
				) : <TeamAsk conversation={key} message={current} />}
			</TeamChannelsProvider>
		);
		const { rerender } = render(show(card, messages));
		return { answer, secrets, update: (current: TeamMessage, heard: TeamMessage[]) => rerender(show(current, heard)) };
	}

	it("defaults to Once and gives only for a valid chosen minute on an Until backend", async () => {
		const nowMs = new Date(2026, 0, 1, 9, 30).getTime();
		const { secrets } = showsSecret(asked(), [], () => [], undefined, "once", {
			check: async () => ({ taken: true, nowMs }),
		});
		await screen.findByText(t("team.secret.restart"));
		expect(screen.getByRole("radio", { name: t("team.secret.once") }).getAttribute("aria-checked")).toBe("true");
		fireEvent.click(screen.getByRole("radio", { name: t("team.secret.until") }));
		const picker = screen.getByDisplayValue("2026-01-01T10:30");
		fireEvent.change(picker, { target: { value: "2026-01-12T11:10" } });
		fireEvent.change(screen.getByLabelText("npm token"), { target: { value: crypto.randomUUID() } });
		expect(screen.getByText(t("team.secret.invalidTime"))).toBeTruthy();
		expect(button(t("team.secret.give"))).toHaveProperty("disabled", true);
		fireEvent.change(picker, { target: { value: "2026-01-03T11:10" } });
		fireEvent.click(button(t("team.secret.give")));
		await waitFor(() => expect(secrets?.give.mock.calls[0]?.[3]).toBe(new Date(2026, 0, 3, 11, 10).getTime()));
	});

	it("puts who asks and the whole command apart from the kept value, and gives it with one press", async () => {
		const project = "/work/app/.git";
		const kept = vi.fn(async () => ({ taken: true as const, project, values: [{ id: "a", label: "npm token", project }] }));
		const { secrets } = showsSecret(asked(), [], () => [], undefined, "once", { kept });
		expect(await screen.findByText(`agent · app · ${t("common.backend.thisComputer")}`)).toBeTruthy();
		expect(kept).toHaveBeenCalledExactlyOnceWith(key, { seq: 3 });
		expect(screen.getByText("npm publish --tag next").textContent).not.toContain("npm token");
		expect(screen.getByText(t("team.secret.canCopy"))).toBeTruthy();
		fireEvent.click(button(t("team.secret.give")));
		await waitFor(() => expect(secrets?.give).toHaveBeenCalledExactlyOnceWith(key, 3, { project, entry: "a" }));
	});

	it("chooses no kept value ahead whose name isn't the request's", async () => {
		const project = "/work/app/.git";
		const kept = vi.fn(async () => ({ taken: true as const, project, values: [{ id: "a", label: "Another key", project }] }));
		showsSecret(asked(), [], () => [], undefined, "once", { kept });
		expect((await screen.findByRole("combobox")).textContent).toContain(t("team.secret.chooseOrType"));
		expect(button(t("team.secret.give"))).toHaveProperty("disabled", true);
	});

	it("asks for nothing kept and says no more on an older backend", () => {
		showsSecret(asked(), [], () => []);
		expect(screen.queryByText(t("team.secret.canCopy"))).toBeNull();
		expect(screen.queryByRole("checkbox")).toBeNull();
	});

	it("waits for room before accepting an answer and still allows declining", async () => {
		let full = true;
		showsSecret(asked(), [], () => [], undefined, "once", {
			check: async () => full ? { taken: false, notice: { reason: "secret.no_room" } } : { taken: true },
		});
		expect(screen.queryByLabelText("npm token")).toBeNull();
		expect(await screen.findByText(t("team.secret.noRoom"))).toBeTruthy();
		expect(screen.queryByLabelText("npm token")).toBeNull();
		expect(button(t("team.secret.decline"))).toBeTruthy();
		full = false;
		fireEvent.click(button(t("common.retry")));
		expect(await screen.findByLabelText("npm token")).toBeTruthy();
	});

	it("keeps Take it back while a server Once offer is live on the server clock", async () => {
		showsSecret(message(3, viewer), [], () => [], undefined, "once", {
			sent: async () => ({ label: "publish", held: held("held", Date.now() - 10_000), offset: -45_000 }),
		});
		await screen.findByText("publish");
		expect(button(t("team.secret.takeBack"))).toHaveProperty("disabled", false);
	});

	it("keeps the take-back action when the follow-up status is unavailable", async () => {
		let offline = false;
		const { secrets } = showsSecret(message(3, viewer), [], () => [], undefined, "once", {
			sent: async () => offline ? undefined : { label: "publish", held: held("held") },
		});
		await screen.findByText("publish");
		offline = true;
		secrets?.takeBack.mockResolvedValueOnce({ taken: false, notice: { reason: "unavailable", profile: "local" } });
		fireEvent.click(button(t("team.secret.takeBack")));
		expect(await screen.findByText(t("team.secret.statusUnknown"))).toBeTruthy();
		expect(screen.getByText(t("team.notice.localUnavailable"))).toBeTruthy();
		expect(button(t("team.secret.takeBack"))).toHaveProperty("disabled", false);
	});

	it("reads the sent label from the local record and follows a take-back", async () => {
		let taken = false;
		const { secrets } = showsSecret(message(3, viewer), [], () => [], undefined, "once", {
			sent: async () => ({ label: "publish", held: held(taken ? "taken_back" : "held") }),
		});
		expect(await screen.findByText("publish")).toBeTruthy();
		expect(screen.queryByText("fallback")).toBeNull();
		taken = true;
		fireEvent.click(button(t("team.secret.takeBack")));
		expect(await screen.findByText(t("team.secret.takenBack"))).toBeTruthy();
		expect(screen.queryByText(t("team.secret.fromComputer"))).toBeNull();
		expect(secrets?.takeBack).toHaveBeenCalledWith(key, 3);
	});

	it("keeps Take it back between uses and keeps the recorded commands afterwards", async () => {
		let taken = false;
		const until = Date.now() + 60_000;
		const history = { uses: Array.from({ length: 32 }, (_, i) => ({ command: `deploy ${34 - i}`, atMs: 100_000 - i })), earlier: 2 };
		showsSecret(message(3, viewer), [], () => [], undefined, "once", {
			sent: async () => ({ label: "publish", held: { ...held(taken ? "taken_back" : "held", until), timed: true }, history }),
		});
		const words = t("team.secret.waitingUntil", { time: untilTime(until) });
		const note = await screen.findByText((_, node) => node?.tagName === "P" && node.textContent === words);
		expect(note.querySelector("time")?.classList.contains("whitespace-nowrap")).toBe(true);
		expect(screen.getAllByRole("listitem")).toHaveLength(32);
		expect(screen.getByText(t("team.secret.earlierUses", { count: 2 }))).toBeTruthy();
		taken = true;
		fireEvent.click(button(t("team.secret.takeBack")));
		await screen.findByText(t("team.secret.takenBack"));
		expect(screen.getByText("deploy 34")).toBeTruthy();
		expect(screen.queryByText(t("team.secret.takeBack"))).toBeNull();
	});

	it("names the other party on a stopped offer", async ({ onTestFinished }) => {
		vi.stubGlobal("IntersectionObserver", class {
			observe() {}
			disconnect() {}
		});
		onTestFinished(() => { vi.unstubAllGlobals(); });
		showsSecret(message(3, viewer), [], () => [], undefined, "once", {
			sent: async () => ({ label: "publish", held: { ...held("stopped"), timed: true }, history: { uses: [{ atMs: 900, command: "deploy" }], earlier: 1 } }),
		});
		await screen.findByText(t("team.secret.stopped", { label: "publish", agent: "Mint" }));
		expect(screen.getByText(t("team.secret.earlierUses.one"))).toBeTruthy();
	});

	it("shows the command only on the released card", async () => {
		showsSecret(message(3, viewer), [], () => [], undefined, "once", {
			sent: async () => ({ label: "publish", held: held("used"), command: "./ship" }),
		});
		expect(await screen.findByText("./ship")).toBeTruthy();
		expect(screen.getByText(t("team.secret.released"))).toBeTruthy();
		expect(screen.queryByText(t("team.secret.takeBack"))).toBeNull();
	});

	it("clears a refused give and explains that nothing was sent before another try", async () => {
		const { secrets } = showsSecret(asked(), [], () => []);
		secrets?.give.mockResolvedValueOnce({
			taken: false,
			notice: { reason: "hosting.secret_not_sent" },
		});
		const box = screen.getByLabelText("npm token") as HTMLInputElement;
		const give = () => fireEvent.click(button(t("team.secret.give")));
		const enter = () =>
			fireEvent.change(box, { target: { value: crypto.randomUUID() } });
		enter();
		give();
		const text = t("team.notice.secretNotSent");
		expect(await screen.findByText(text)).toBeTruthy();
		expect(box.value).toBe("");
		expect(button(t("team.secret.give"))).toHaveProperty("disabled", true);
		enter();
		give();
		await waitFor(() => expect(screen.queryByText(text)).toBeNull());
		expect(box.value).toBe("");
		expect(secrets?.give).toHaveBeenCalledTimes(2);
	});

	it("shows the command and its folder exactly, and gives the value once from a masked box, never as an answer", async () => {
		const { answer, secrets } = showsSecret(asked(), [], () => []);
		expect(screen.getByText("npm publish --tag next")).toBeTruthy();
		expect(screen.getByText("/work/app")).toBeTruthy();
		expect(screen.getByText("NPM_TOKEN")).toBeTruthy();
		const box = screen.getByLabelText("npm token") as HTMLInputElement;
		expect(box.type).toBe("password");
		expect(box.autocomplete).toBe("off");
		fireEvent.change(box, { target: { value: "tok-3141" } });
		fireEvent.click(button(t("team.secret.give")));
		await waitFor(() => expect(secrets?.give).toHaveBeenCalledWith(key, 3, "tok-3141"));
		// Out of the box at once, and read again from the backend.
		expect(box.value).toBe("");
		await waitFor(() => expect(secrets?.held).toHaveBeenCalledTimes(2));
		expect(answer).not.toHaveBeenCalled();
	});

	it("gives no value the backend would refuse, and joins no pasted lines into one", async () => {
		const { secrets } = showsSecret(asked(), [], () => []);
		const box = screen.getByLabelText("npm token");
		fireEvent.change(box, { target: { value: "abc" } });
		expect(screen.getByText(t("team.secret.valueShort"))).toBeTruthy();
		expect(button(t("team.secret.give"))).toHaveProperty("disabled", true);
		fireEvent.change(box, { target: { value: "" } });
		fireEvent.paste(box, { clipboardData: { getData: () => "-----BEGIN KEY-----\nabc\n-----END KEY-----\n" } });
		expect(screen.getByText(t("team.secret.valueLines"))).toBeTruthy();
		fireEvent.click(button(t("team.secret.give")));
		expect(secrets?.give).not.toHaveBeenCalled();
	});

	it("clears the old entry when a replacement paste spans lines", async () => {
		const { secrets } = showsSecret(asked(), [], () => []);
		const box = screen.getByLabelText("npm token") as HTMLInputElement;
		fireEvent.change(box, { target: { value: "fixture-alpha" } });
		expect(button(t("team.secret.give"))).toHaveProperty("disabled", false);
		fireEvent.paste(box, { clipboardData: { getData: () => "two\nlines" } });
		expect(box.value).toBe("");
		expect(button(t("team.secret.give"))).toHaveProperty("disabled", true);
		fireEvent.submit(box.form!);
		expect(secrets?.give).not.toHaveBeenCalled();
	});

	it("is declined as an answer, also where this computer's backend can't take the value", async () => {
		const here = showsSecret(asked(), [], () => []);
		fireEvent.click(button(t("team.secret.decline")));
		await waitFor(() => expect(here.answer).toHaveBeenCalledWith(key, 3, { kind: "secret", given: false }));
		cleanup();
		const elsewhere = showsSecret(asked());
		expect(screen.getByText(t("team.secret.elsewhereUnnamed"))).toBeTruthy();
		expect(document.querySelector('input[type="password"]')).toBeNull();
		fireEvent.click(button(t("team.secret.decline")));
		await waitFor(() => expect(elsewhere.answer).toHaveBeenCalledWith(key, 3, { kind: "secret", given: false }));
	});

	it("shows the verified project and gives its kept value only on a press", async () => {
		const project = "/srv/atlas";
		const kept = { taken: true as const, project, values: [{ id: "saved", project, label: secret.label }] };
		const server = { computer: "deploy@stage:22", project, kept, user: "deploy", host: "stage", port: 22 };
		const preview = { binding: "checked", nowMs: Date.now(), ready: true, server };
		const once = vi.fn<ServerOnce>().mockResolvedValueOnce(preview)
			.mockRejectedValueOnce({ code: "team_hosting_failed", because: "kept_store" })
			.mockResolvedValue({ ...preview, ready: false, held: held("held") });
		showsSecret(asked(), [], undefined, { name: "Staging", profile: "kept", watch: undefined, once });
		await screen.findByRole("combobox");
		expect(document.body.textContent).toContain("Writer");
		expect(document.body.textContent).toContain(t("team.secret.keptForServer", { login: "deploy", server: "Staging", project: "atlas" }));
		expect(document.body.textContent).not.toContain(server.computer);
		expect(screen.getByText("/work/app")).toBeTruthy();
		expect(document.querySelector('input[type="password"]')).toBeNull();
		expect(once).toHaveBeenCalledTimes(1);
		fireEvent.click(button(t("team.secret.give")));
		await screen.findByText(t("team.secret.keptUnreadable"));
		expect(once.mock.calls[1].slice(1)).toEqual([{
			give: { value: { project, entry: "saved" }, latestStartMs: expect.any(Number), submissionId: expect.any(String) },
		}, "checked"]);
		expect(screen.queryByRole("checkbox")).toBeNull();
		fireEvent.change(screen.getByLabelText(secret.label), { target: { value: "fixture-alpha" } });
		fireEvent.click(button(t("team.secret.give")));
		await screen.findByRole("button", { name: t("team.secret.takeBack") });
		expect(once).toHaveBeenCalledTimes(3);
	});

	it("keeps the not-kept warning on a server answer through status refreshes", async () => {
		const project = "/srv/atlas";
		const server = { user: "deploy", host: "stage", port: 22, computer: "deploy@stage:22", project,
			kept: { taken: true as const, project, values: [] } };
		const reply = { binding: "checked", nowMs: Date.now(), ready: false, held: held("held") };
		const once = vi.fn<ServerOnce>().mockResolvedValueOnce({ ...reply, server, ready: true, held: undefined })
			.mockResolvedValueOnce({ ...reply, notice: { reason: "not_kept.kept_store" } })
			.mockResolvedValue(reply);
		showsSecret(asked(), [], undefined, { name: "Staging", profile: "not-kept", watch: undefined, once });
		fireEvent.click(await screen.findByRole("checkbox"));
		fireEvent.change(screen.getByLabelText(secret.label), { target: { value: "fixture-beta" } });
		fireEvent.click(button(t("team.secret.give")));
		await screen.findByText(t("team.secret.notKept"));
		await act(async () => window.dispatchEvent(new Event("focus")));
		expect(once).toHaveBeenCalledTimes(3);
		expect(screen.getByText(t("team.secret.notKept"))).toBeTruthy();
	});

	it("waits for the server preview and inspects a lost receipt without giving again", async () => {
		const preview = { binding: "one", nowMs: Date.now(), ready: true };
		const once = vi.fn<ServerOnce>()
			.mockResolvedValueOnce(preview).mockRejectedValueOnce(new Error("lost")).mockResolvedValueOnce({ ...preview, nowMs: preview.nowMs + 65_000 })
			.mockResolvedValue({ binding: "one", nowMs: Date.now(), ready: false, held: held("held") });
		showsSecret(asked(), [], undefined, { name: "Staging", profile: "retry", watch: undefined, once });
		expect(document.querySelector('input[type="password"]')).toBeNull();
		await screen.findByText("Writer");
		expect(document.body.textContent).toContain(t("team.secret.serverAs", { server: "Staging", name: secret.name }));
		expect(screen.getByText("Writer")).toBeTruthy();
		expect(screen.queryByRole("checkbox")).toBeNull();
		expect(screen.queryByRole("radio")).toBeNull();
		const press = () => {
			const input = document.querySelector<HTMLInputElement>('input[type="password"]')!;
			fireEvent.change(input, { target: { value: "example-marker" } });
			fireEvent.click(button(t("team.secret.give")));
			expect(input.value).toBe("");
		};
		press();
		await screen.findByText(t("team.secret.serverCheck", { server: "Staging" }));
		expect(once).toHaveBeenCalledTimes(3);
		expect(once.mock.calls[1][0]).toMatchObject({ conversation: "dm-1", seq: 3, message: "m-3", agent: "agent-1", command: secret.command });
		expect(once.mock.calls[2][1]).toEqual({ inspect: {} });
		expect(once.mock.calls[2][2]).toBe("one");
		press();
		await screen.findByRole("button", { name: t("team.secret.takeBack") });
		expect(once.mock.calls[3][1]).toMatchObject({ give: { submissionId: expect.any(String) } });
		const first = once.mock.calls[1][1];
		expect("give" in first && first.give.submissionId).toBeTruthy();
		expect(once.mock.calls[3][1]).toMatchObject({ give: { submissionId: "give" in first && first.give.submissionId } });
		expect(document.body.textContent).not.toContain("example-marker");
	});

	it("preserves a possible delivery with its latest expiry when the check also fails", async () => {
		const preview = { binding: "one", nowMs: Date.now(), ready: true };
		const once = vi.fn<ServerOnce>()
			.mockResolvedValueOnce(preview).mockRejectedValueOnce(new Error("lost")).mockRejectedValueOnce(new Error("offline"))
			.mockResolvedValueOnce(preview)
			.mockResolvedValue({ ...preview, ready: false, held: held("taken_back") });
		showsSecret(asked(), [], undefined, { name: "Staging", watch: undefined, once });
		await screen.findByText("Writer");
		fireEvent.change(document.querySelector('input[type="password"]')!, { target: { value: "example-marker" } });
		fireEvent.click(button(t("team.secret.give")));
		await screen.findByRole("button", { name: t("common.recheck") });
		expect(screen.queryByText(t("team.secret.serverCheck", { server: "Staging" }))).toBeNull();
		const sent = once.mock.calls[1][1];
		if (!("give" in sent)) throw new Error("missing give");
		expect(document.body.textContent).toContain(t("team.secret.serverMayUse", { server: "Staging", time: untilTime(sent.give.latestStartMs + 3_600_000) }));
		expect(document.querySelector('input[type="password"]')).toBeNull();
		await act(async () => { fireEvent.click(button(t("common.recheck"))); });
		expect(once.mock.calls[3].slice(1)).toEqual([{ inspect: {} }, "one"]);
		expect(document.querySelector('input[type="password"]')).toBeNull();
		fireEvent.click(button(t("team.secret.takeBack")));
		await screen.findByText(t("team.secret.takenBack"));
		expect(once.mock.calls[4].slice(1)).toEqual([{ takeBack: {} }, "one"]);
	});

	it("keeps the possible expiry and bound take-back on returning to an offline server", async () => {
		const preview = { binding: "original", nowMs: Date.now(), ready: true };
		const once = vi.fn<ServerOnce>()
			.mockResolvedValueOnce(preview).mockRejectedValue(new Error("offline"));
		const server = { name: "Staging", watch: undefined, once };
		showsSecret(asked(), [], undefined, server);
		fireEvent.change(await screen.findByLabelText(secret.label), { target: { value: "example-marker" } });
		fireEvent.click(button(t("team.secret.give")));
		await screen.findByRole("button", { name: t("common.recheck") });
		const sent = once.mock.calls[1][1];
		if (!("give" in sent)) throw new Error("missing give");
		const warning = t("team.secret.serverMayUse", { server: server.name, time: untilTime(sent.give.latestStartMs + 3_600_000) });
		expect(document.body.textContent).toContain(warning);
		cleanup();

		await act(async () => { showsSecret(asked(), [], undefined, server); });
		expect(document.body.textContent).toContain(warning);
		expect(document.querySelector('input[type="password"]')).toBeNull();
		expect(once.mock.calls.slice(3).map((call) => call.slice(1))).toEqual([[{ inspect: {} }, "original"]]);
		once.mockResolvedValueOnce({ ...preview, ready: false, held: held("taken_back") });
		fireEvent.click(button(t("team.secret.takeBack")));
		await screen.findByText(t("team.secret.takenBack"));
		expect(once.mock.lastCall?.slice(1)).toEqual([{ takeBack: {} }, "original"]);
		cleanup();
		await act(async () => { showsSecret(asked(), [], undefined, server); });
		expect(document.body.textContent).not.toContain(warning);
	});

	it("follows a pending give only on the same profile and exact request", async () => {
		const preview = { binding: "original", nowMs: Date.now(), ready: true };
		let lose!: () => void;
		const once = vi.fn<ServerOnce>().mockResolvedValueOnce(preview)
			.mockImplementationOnce(() => new Promise((_, reject) => { lose = () => reject(new Error("lost")); }))
			.mockRejectedValue(new Error("offline"));
		const server = { name: "Staging", profile: "first", watch: undefined, once };
		showsSecret(asked(), [], undefined, server);
		fireEvent.change(await screen.findByLabelText(secret.label), { target: { value: "example-marker" } });
		fireEvent.click(button(t("team.secret.give")));
		await waitFor(() => expect(once).toHaveBeenCalledTimes(2));
		cleanup();

		for (const [profile, command] of [["second", secret.command], ["first", "./other"]]) {
			showsSecret(asked({ response: { ...secret, command } }), [], undefined, { ...server, profile });
			await screen.findByText(t("team.secret.serverUnavailable", { server: server.name }));
			expect(once.mock.lastCall?.slice(1)).toEqual([{ inspect: {} }, undefined]);
			cleanup();
		}
		showsSecret(asked(), [], undefined, server);
		await act(async () => lose());
		await screen.findByRole("button", { name: t("team.secret.takeBack") });
		expect(once.mock.lastCall?.slice(1)).toEqual([{ inspect: {} }, "original"]);
		expect(once.mock.calls.filter(([, action]) => "give" in action)).toHaveLength(1);
		expect(document.body.textContent).not.toContain("example-marker");
	});

	it("remembers a late confirmation and failed take-back only until the server deadline", async () => {
		vi.useFakeTimers();
		try {
			const preview = { binding: "original", nowMs: Date.now(), ready: true };
			const value = held("held", preview.nowMs + 1000);
			let finish!: () => void;
			const once = vi.fn<ServerOnce>().mockResolvedValueOnce(preview)
				.mockImplementationOnce(() => new Promise((resolve) => {
					finish = () => resolve({ ...preview, ready: false, held: value });
				})).mockRejectedValue(new Error("offline"));
			const server = { name: "Staging", profile: "late", watch: undefined, once };
			await act(async () => { showsSecret(asked(), [], undefined, server); });
			fireEvent.change(screen.getByLabelText(secret.label), { target: { value: "example-marker" } });
			fireEvent.click(button(t("team.secret.give")));
			cleanup();
			await act(async () => finish());
			const reopen = () => act(async () => { showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], undefined, server); });
			await reopen();
			await act(async () => { fireEvent.click(button(t("team.secret.takeBack"))); });
			cleanup();
			await reopen();
			expect(document.body.textContent).toContain(t("team.secret.serverTakeBack", { time: untilTime(value.untilMs) }));
			expect(once.mock.lastCall?.slice(1)).toEqual([{ inspect: {} }, "original"]);
			cleanup();
			await act(() => vi.advanceTimersByTimeAsync(1100));
			await reopen();
			expect(screen.queryByRole("button", { name: t("team.secret.takeBack") })).toBeNull();
			expect(once.mock.lastCall?.slice(1)).toEqual([{ inspect: {} }, undefined]);
		} finally {
			vi.useRealTimers();
		}
	});

	it("accepts a release check already in flight when the card reopens offline", async () => {
		const preview = { binding: "original", nowMs: Date.now(), ready: true };
		let finish!: () => void;
		const once = vi.fn<ServerOnce>().mockResolvedValueOnce(preview)
			.mockResolvedValueOnce({ ...preview, ready: false, held: held("held") })
			.mockImplementationOnce(() => new Promise((resolve) => {
				finish = () => resolve({ ...preview, ready: false, held: held("used") });
			})).mockRejectedValue(new Error("offline"));
		const server = { name: "Staging", profile: "release", watch: undefined, once };
		showsSecret(asked(), [], undefined, server);
		fireEvent.change(await screen.findByLabelText(secret.label), { target: { value: "example-marker" } });
		fireEvent.click(button(t("team.secret.give")));
		await screen.findByRole("button", { name: t("team.secret.takeBack") });
		fireEvent.focus(window);
		cleanup();
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], undefined, server);
		await act(async () => finish());
		expect(screen.getByText(t("team.secret.released"))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("team.secret.takeBack") })).toBeNull();
		expect(once).toHaveBeenCalledTimes(3);
	});

	it("keeps the give receipt across the answer watch and reads release on focus", async () => {
		const preview = { binding: "one", nowMs: Date.now(), ready: true };
		let finish!: () => void;
		const once = vi.fn<ServerOnce>()
			.mockResolvedValueOnce(preview)
			.mockImplementationOnce(() => new Promise((resolve) => {
				finish = () => resolve({ ...preview, ready: false, held: held("held") });
			}))
			.mockResolvedValue({ ...preview, ready: false, held: held("used") });
		const { update } = showsSecret(asked(), [], undefined, { name: "Staging", watch: undefined, once });
		await screen.findByText("Writer");
		fireEvent.change(document.querySelector('input[type="password"]')!, { target: { value: "example-marker" } });
		fireEvent.click(button(t("team.secret.give")));
		update(asked({ state: "answered", settledBy: 4 }), [gave]);
		expect(once).toHaveBeenCalledTimes(2);
		await act(async () => finish());
		await screen.findByRole("button", { name: t("team.secret.takeBack") });
		fireEvent.focus(window);
		await screen.findByText(t("team.secret.released"));
		expect(once.mock.calls[2].slice(1)).toEqual([{ inspect: {} }, "one"]);
	});

	it("skips old answers and offers only a check after an unavailable or full first preview", async () => {
		const once = vi.fn().mockRejectedValueOnce(new Error("offline")).mockRejectedValue({ because: "no_room" });
		const server = { name: "Staging", watch: undefined, once };
		showsSecret(asked({ state: "answered", settledBy: 4 }), [{ ...gave, createdAtMs: 1 }], undefined, server);
		expect(once).not.toHaveBeenCalled();
		cleanup();
		showsSecret(asked(), [], undefined, server);
		await screen.findByText(t("team.secret.serverUnavailable", { server: "Staging" }));
		fireEvent.click(button(t("common.recheck")));
		await screen.findByText(t("team.secret.noRoom"));
		expect(document.querySelector('input[type="password"]')).toBeNull();
	});

	it("keeps the server deadline and a retry after an unreachable take-back", async () => {
		const value = held("held");
		const once = vi.fn<ServerOnce>()
			.mockResolvedValueOnce({ binding: "one", nowMs: Date.now(), ready: false, held: value })
			.mockRejectedValueOnce(new Error("offline"))
			.mockResolvedValueOnce({ binding: "one", nowMs: Date.now(), ready: false, held: held("taken_back") });
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], undefined, { name: "Staging", watch: undefined, once });
		fireEvent.click(await screen.findByRole("button", { name: t("team.secret.takeBack") }));
		await waitFor(() => expect(document.body.textContent).toContain(t("team.secret.serverTakeBack", { time: untilTime(value.untilMs) })));
		const retry = button(t("team.secret.takeBack"));
		fireEvent.click(retry);
		await screen.findByText(t("team.secret.takenBack"));
		expect(once.mock.calls[2]).toEqual(once.mock.calls[1]);
	});

	it.each(["server_update", "secret_not_sent"])("keeps the fallback without a field for %s", async (because) => {
		const once = vi.fn().mockRejectedValue({ because });
		showsSecret(asked(), [], undefined, { name: "Staging", watch: undefined, once });
		await screen.findByText(t(because === "server_update" ? "team.secret.serverUpdate" : "team.secret.serverChanged", { server: "Staging" }));
		expect(document.querySelector('input[type="password"]')).toBeNull();
		expect(button(t("team.secret.decline"))).toBeTruthy();
	});

	it("points to a directly paired phone only while it may answer", async () => {
		const server = "build box";
		const watch = vi.fn<NonNullable<TeamChannelsActions["watchAnsweringPhone"]>>(() => () => {});
		const { answer } = showsSecret(asked(), [], undefined, { name: server, watch });
		const reason = t("team.secret.server", { server });
		const step = t("team.secret.serverPhone", { server });
		expect(screen.getByText((_, node) => node?.tagName === "P" && node.textContent === reason)).toBeTruthy();
		expect(document.body.textContent).not.toContain(step);
		expect(watch).toHaveBeenCalledOnce();
		const tell = watch.mock.calls[0]![0];
		act(() => tell(true));
		expect(document.body.textContent).toContain(step);
		act(() => tell(false));
		expect(document.body.textContent).not.toContain(step);
		expect(document.querySelector('input[type="password"]')).toBeNull();
		fireEvent.click(button(t("team.secret.decline")));
		await waitFor(() => expect(answer).toHaveBeenCalledWith(key, 3, { kind: "secret", given: false }));
	});

	it("leaves the value in no store, draft, storage or markup once given, and empties the box when it goes", async () => {
		const marker = "qa-marker-5ef1c0de";
		/** Every string `value` holds, through objects, arrays, maps and sets. */
		const strings = (value: unknown, seen = new WeakSet<object>()): string[] => {
			if (typeof value === "string") return [value];
			if (value === null || typeof value !== "object" || seen.has(value)) return [];
			seen.add(value);
			const inner = value instanceof Map ? [...value.entries()] : value instanceof Set ? [...value] : Object.values(value);
			return inner.flatMap((each) => strings(each, seen));
		};
		const stored = (storage: Storage) =>
			Array.from({ length: storage.length }, (_, at) => `${storage.key(at)}=${storage.getItem(storage.key(at) ?? "")}`);
		const left = () => [
			document.documentElement.outerHTML,
			...strings(useStore.getState()),
			...strings(useComposerDrafts.getState()),
			...stored(localStorage),
			...stored(sessionStorage),
		];
		const { secrets } = showsSecret(asked(), [], () => []);
		const box = screen.getByLabelText("npm token") as HTMLInputElement;
		fireEvent.change(box, { target: { value: marker } });
		// Typed, it is in the box alone, not in the page's markup.
		expect(box.getAttribute("value")).toBeNull();
		expect(left().filter((each) => each.includes(marker))).toEqual([]);
		fireEvent.click(button(t("team.secret.give")));
		await waitFor(() => expect(secrets?.give).toHaveBeenCalledWith(key, 3, marker));
		expect(box.value).toBe("");
		expect(left().filter((each) => each.includes(marker))).toEqual([]);
		cleanup();
		// Typed and never given: the box is emptied as the card goes.
		showsSecret(asked(), [], () => []);
		const unsent = screen.getByLabelText("npm token") as HTMLInputElement;
		fireEvent.change(unsent, { target: { value: marker } });
		cleanup();
		expect(unsent.value).toBe("");
	});

	it("keeps the earlier wording for a backend that reports command success", async () => {
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], () => [{ ...held("used"), endedAtMs: Date.now() }], undefined, "onSuccess");
		expect(await screen.findByText(t("team.secret.used"))).toBeTruthy();
		expect(screen.getByText(t("team.secret.used")).querySelector("time")).toBeNull();
	});

	it("shows the recorded approval time alongside the release status", async () => {
		const endedAtMs = Date.now() - 2 * 86_400_000;
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], () => [{ ...held("used"), endedAtMs }]);
		const words = t("team.secret.releasedAt", { time: momentLabel(endedAtMs, Date.now()) });
		const note = await screen.findByText((_, node) => node?.tagName === "P" && node.textContent === words);
		const time = note.querySelector("time");
		expect(time?.dateTime).toBe(new Date(endedAtMs).toISOString());
		expect(time?.textContent).toBe(momentLabel(endedAtMs, Date.now()));
	});

	it("uses a localized sentence for a phone without a visible name", async () => {
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], () => [{ ...held("held"), phoneName: "Phone" }]);
		expect(await screen.findByText(t("team.secret.fromUnnamedPhone"))).toBeTruthy();
	});

	it("shows uncertainty on a missed deadline read and retries once", async () => {
		vi.useFakeTimers();
		try {
			const untilMs = Date.now() + 1000;
			const { secrets } = showsSecret(asked({ state: "answered", settledBy: 4 }), [gave],
				() => [{ ...held("held", untilMs), timed: true }]);
			await act(async () => {});
			secrets!.held.mockResolvedValueOnce(undefined).mockResolvedValueOnce([{ ...held("time_up", untilMs), timed: true }]);
			await act(() => vi.advanceTimersByTimeAsync(2100));
			expect(screen.getByText(t("team.secret.statusUnknown"))).toBeTruthy();
			await act(() => vi.advanceTimersByTimeAsync(2100));
			expect(screen.getByText(t("team.secret.expired"))).toBeTruthy();
			expect(secrets!.held).toHaveBeenCalledTimes(3);
		} finally {
			vi.useRealTimers();
		}
	});

	it("says where a value given stands, and takes it back while it is held", async () => {
		let holds = [held("held")];
		const { secrets } = showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], () => holds);
		expect(await screen.findByText(t("team.secret.fromComputer"))).toBeTruthy();
		fireEvent.click(await screen.findByRole("button", { name: t("team.secret.takeBack") }));
		holds = [held("taken_back")];
		await waitFor(() => expect(secrets?.takeBack).toHaveBeenCalledWith(key, 3));
		expect(await screen.findByText(t("team.secret.takenBack"))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("team.secret.takeBack") })).toBeNull();
		cleanup();
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], () => [held("used")]);
		expect(await screen.findByText(t("team.secret.released"))).toBeTruthy();
		expect(screen.getByText(t("team.secret.released")).querySelector("time")).toBeNull();
		cleanup();
		// Held past its hour: gone, though the backend has not said so yet.
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], () => [held("held", Date.now() - 1)]);
		expect(await screen.findByText(t("team.secret.timeUp"))).toBeTruthy();
		cleanup();
		// Given, and held by no backend any more, as after it restarted.
		showsSecret(asked({ state: "answered", settledBy: 4 }), [gave], () => []);
		expect(await screen.findByText(t("team.secret.gone"))).toBeTruthy();
		cleanup();
		showsSecret(asked({ state: "answered", settledBy: 5 }), [
			message(5, viewer, { answers: { seq: 3, value: { kind: "secret", given: false } } }),
		]);
		expect(screen.getByText(t("team.secret.declined"))).toBeTruthy();
	});
});
