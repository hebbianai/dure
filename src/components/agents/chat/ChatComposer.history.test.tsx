// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { chatInputLatency } from "@/lib/agents/chat/chatInputLatency";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { chatComposerSessionFixture as session } from "@/test/chatComposerSessionFixture";
import { agentLaunchSelectionFixture } from "@/test/agentLaunchSelectionFixture";
import { openSelect } from "@/test/select";

// The pane's composer: it owns the Agent's launch selection.
const launch = agentLaunchSelectionFixture();

beforeEach(() => {
	useStore.setState((state) => ({
		chatDrafts: {},
		uiPrefs: { ...state.uiPrefs, interfaceMode: "pro", hiddenToolbarControls: [] },
	}));
});

afterEach(() => {
	cleanup();
	chatInputLatency.resetMeasurements();
});

function row(
	sequence: number,
	body: AgentTimelineRowV1["item"]["body"],
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: "turn-1",
			clientMessageId: "message-1",
			providerMessageId: null,
			createdAtMs: sequence,
			body,
		},
	};
}

function countedRows(rows: AgentTimelineRowV1[]) {
	let reads = 0;
	return {
		rows: new Proxy(rows, {
			get(target, key, receiver) {
				if (typeof key === "string" && /^\d+$/.test(key)) reads += 1;
				return Reflect.get(target, key, receiver);
			},
		}),
		reads: () => reads,
	};
}

it("does not revisit 4096 history rows for 20 draft edits or a live-text snapshot", () => {
	const history = countedRows(
		Array.from({ length: 4096 }, (_, index) =>
			row(index + 1, {
				type: "message",
				role: "assistant",
				markdown: "History",
			}),
		),
	);
	const value = session("codex");
	value.page = { ...value.page!, rows: history.rows };
	const view = render(<ChatComposer launch={launch} session={value} disabled={false} />);
	const initialReads = history.reads();
	expect(initialReads).toBeGreaterThan(0);
	const input = screen.getByRole<HTMLTextAreaElement>("textbox");
	for (let index = 1; index <= 20; index += 1) {
		fireEvent.change(input, { target: { value: "a".repeat(index) } });
	}
	expect(input.value).toBe("a".repeat(20));
	expect(history.reads() - initialReads).toBe(0);

	view.rerender(
		<ChatComposer
			launch={launch}
			session={{
				...value,
				page: {
					...value.page!,
					liveText: [
						{
							streamId: "stream-1",
							itemId: "streamed-item",
							kind: "assistant",
							text: "Streaming",
							turnId: "turn-1",
							clientMessageId: "message-1",
							providerMessageId: "provider-message-1",
							updatedAtMs: 4097,
						},
					],
				},
			}}
			disabled={false}
		/>,
	);
	expect(history.reads() - initialReads).toBe(0);
});

function facts(sequence: number, model: string, label: string, reason: string) {
	return [
		row(sequence, {
			type: "provider_evidence",
			namespace: "provider.codex",
			kind: "provider_session_initialized",
			value: { model },
		}),
		row(sequence + 1, {
			type: "provider_evidence",
			namespace: "provider.codex",
			kind: "provider_catalog",
			value: { models: [{ value: model, displayName: label }] },
		}),
		row(sequence + 2, {
			type: "lifecycle",
			state: "turn_failed",
			detail: reason,
		}),
	];
}

function expectModelOption(label: string, absent?: string) {
	openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
	expect(screen.getByRole("option", { name: label })).toBeTruthy();
	if (absent)
		expect(screen.queryByRole("option", { name: absent })).toBeNull();
	fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
}

it("refreshes observed model and catalog when the page changes and clears them on detach", () => {
	const value = session("codex");
	value.page = {
		...value.page!,
		rows: facts(1, "reported-one", "Choice One", "usage_limit"),
		recovery: null,
		latestFailure: { itemId: "item-3", createdAtMs: 3, reason: "usage_limit", userInput: null },
	};
	const view = render(<ChatComposer launch={launch} session={value} disabled={false} />);
	expect(screen.getByText("reported-one")).toBeTruthy();
	// The transcript says why the turn failed; the composer does not repeat it.
	expect(screen.queryByText(t("agents.chat.turnFailure.usageLimit"))).toBeNull();
	expectModelOption("Choice One");

	const next = {
		...value,
		page: {
			...value.page,
			rows: facts(4, "reported-two", "Choice Two", "rate_limit"),
			recovery: null,
			latestFailure: { itemId: "item-6", createdAtMs: 6, reason: "rate_limit" as const, userInput: null },
		},
	};
	view.rerender(<ChatComposer launch={launch} session={next} disabled={false} />);
	expect(screen.getByText("reported-two")).toBeTruthy();
	expect(screen.queryByText("reported-one")).toBeNull();
	expectModelOption("Choice Two", "Choice One");

	view.rerender(
		<ChatComposer launch={launch} session={{ ...next, page: undefined }} disabled={false} />,
	);
	expect(screen.queryByText("reported-two")).toBeNull();
	expect(
		screen.queryByRole("combobox", { name: t("agents.chat.modelLabel") }),
	).toBeNull();
});

/** A failed turn whose provider refused the request: the catalog, the
 * failure and the cause rows the backend records with it. */
function refusedModelRows(): AgentTimelineRowV1[] {
	return [
		...facts(1, "reported", "Choice", "provider_error"),
		row(4, {
			type: "provider_evidence",
			namespace: "provider.claude",
			kind: "turn_failure_cause",
			value: { error: "unknown", status: 400, requiredRuntimeVersion: "2.1.290" },
		}),
		row(5, {
			type: "error",
			code: "provider_assistant_error",
			message:
				"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.",
		}),
	];
}

const modelPill = () =>
	screen.queryByRole("combobox", { name: t("agents.chat.modelLabel") });

it("keeps a hidden model pill on screen while the latest failure asks for another model", () => {
	// The person hid the model pill; a failure that asks for another model
	// brings it back, and the composer says nothing more about the failure.
	useStore.setState((state) => ({
		uiPrefs: {
			...state.uiPrefs,
			interfaceMode: "basic",
			hiddenToolbarControls: ["launch-model"],
		},
	}));
	const value = session("codex");
	const failed = (rows: AgentTimelineRowV1[], reason: "provider_error" | "usage_limit") => ({
		...value,
		page: {
			...value.page!,
			rows,
			latestFailure: { itemId: "item-3", createdAtMs: 3, reason, userInput: null },
		},
	});
	const view = render(
		<ChatComposer launch={launch} session={failed(refusedModelRows(), "provider_error")} disabled={false} />,
	);
	expect(modelPill()).toBeTruthy();
	expect(screen.queryByText(t("agents.chat.turnFailure.runtimeOutdated"))).toBeNull();

	view.rerender(
		<ChatComposer
			launch={launch}
			session={failed(facts(1, "reported", "Choice", "usage_limit"), "usage_limit")}
			disabled={false}
		/>,
	);
	expect(modelPill()).toBeNull();
});

it("follows a running turn without revisiting unchanged rows", () => {
	useStore.setState((state) => ({
		uiPrefs: {
			...state.uiPrefs,
			interfaceMode: "basic",
			hiddenToolbarControls: ["launch-model"],
		},
	}));
	const value = session("codex");
	const history = countedRows(refusedModelRows());
	value.page = {
		...value.page!,
		rows: history.rows,
		latestFailure: { itemId: "item-3", createdAtMs: 3, reason: "provider_error", userInput: null },
	};
	const view = render(<ChatComposer launch={launch} session={value} disabled={false} />);
	const initialReads = history.reads();
	expect(modelPill()).toBeTruthy();
	view.rerender(
		<ChatComposer
			launch={launch}
			session={{
				...value,
				activeTurn: { turnId: "turn-2", clientMessageId: "message-2" },
			}}
			disabled={false}
		/>,
	);
	expect(modelPill()).toBeNull();
	view.rerender(<ChatComposer launch={launch} session={value} disabled={false} />);
	expect(modelPill()).toBeTruthy();
	expect(history.reads() - initialReads).toBe(0);
});
