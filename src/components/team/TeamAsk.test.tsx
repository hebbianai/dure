// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamAsk } from "@/components/team/TeamAsk";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { t } from "@/lib/i18n";
import { type TeamAsk as Ask, type TeamChannelsActions, type TeamMessage, conversationKey } from "@/lib/team/teamModel";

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
function shows(asked: TeamMessage, messages: TeamMessage[] = [], outcome: Outcome = { taken: true }) {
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
			<TeamAsk conversation={key} message={asked} />
		</TeamChannelsProvider>,
	);
	return answer;
}

const button = (name: string) => screen.getByRole("button", { name });

afterEach(cleanup);

describe("the card under an agent's question", () => {
	it("sends a single choice with one click", async () => {
		const answer = shows(message(3, "agent", { ask: { response: yesNo, state: "open" } }));
		fireEvent.click(button("Not now"));
		await waitFor(() => expect(answer).toHaveBeenCalledWith(key, 3, { kind: "select", optionIds: ["o2"] }));
	});

	it("takes one answer: one the host took or keeps to send again is the answer", async () => {
		for (const outcome of [{ taken: true }, { taken: false, notice: { reason: "not_sent" } }] as Outcome[]) {
			const answer = shows(message(3, "agent", { ask: { response: yesNo, state: "open" } }), [], outcome);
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
