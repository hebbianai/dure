// @vitest-environment jsdom
// All questions a terminal agent asks at once, answered on one card where its
// Host takes the answers (#2359), against what the person sees.

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	ANSWER_QUESTIONS_CAPABILITY,
	useNativeAgentQuestionAnswering,
} from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import type { AgentQuestionRequest } from "@/lib/agents/questionRequest";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { remoteHmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { personIsWriting } from "@/lib/workspace/window/personIsWriting";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({
	pick: vi.fn(),
	answers: vi.fn(),
	open: vi.fn(),
}));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	answerNativeAgentApproval: vi.fn(),
	answerNativeAgentQuestion: (...args: unknown[]) => mocks.pick(...args),
	answerNativeAgentQuestions: (...args: unknown[]) => mocks.answers(...args),
}));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/windows")>()),
	openAgentSessionWindow: (...args: unknown[]) => mocks.open(...args),
}));

import { WorkAgentAsks } from "@/components/work/WorkAgentAsks";

const agents = ["helper", "other"].map((id) =>
	managedAgentFixture({
		id,
		sessionId: `s-${id}`,
		runtimeBinding: managedBindingFixture({ sessionId: `s-${id}` }),
	}),
);
const [helper, other] = agents;
const target = {
	agentId: "helper",
	backendProfileId: "local",
	expectedTerminalEpoch: "epoch-1",
};

const database = {
	question: "Which database?",
	options: [{ label: "Postgres" }, { label: "SQLite" }],
	otherAnswer: true,
} as const;
const checks = {
	question: "Which checks?",
	options: [{ label: "Lint, fast" }, { label: "Types" }, { label: "Tests" }],
	multiSelect: true,
	otherAnswer: true,
} as const;
const name = {
	question: "What is it called?",
	options: [],
	otherAnswer: true,
} as const;
const all: AgentQuestionRequest = {
	questions: [database, checks, name],
	takesAnswers: true,
};
const one: AgentQuestionRequest = {
	questions: [database],
	dialogName: "answer: Which database?",
	takesAnswers: true,
};
/** The Host's word once it has answers, or a key was typed. */
const taken = ({ questions }: AgentQuestionRequest): AgentQuestionRequest => ({
	questions,
});

function hostSays(
	questionRequest: AgentQuestionRequest | undefined,
	patch: Partial<HmuxAgentRuntimeState> = {},
) {
	act(() => {
		useStore.setState({
			sessionAgentRuntimeState: {
				"s-helper": {
					terminalEpoch: "epoch-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					lifecycle: "running",
					activity: questionRequest ? "waiting" : "working",
					attention: questionRequest ? "input_required" : "none",
					source: "provider_event",
					...(questionRequest
						? { attentionId: "attention-8", questionRequest }
						: {}),
					...patch,
				},
			},
		});
	});
}

const conversation = (agent = helper) => (
	<WorkAgentAsks
		key={agent.id}
		agent={agent}
		title={agent.id}
		line={<p data-slot="the-line" />}
	/>
);
const card = () => document.querySelector("[data-slot=work-agent-asks]");
const option = (label: string) =>
	screen.getByLabelText<HTMLInputElement>(label);
const ownWords = () => screen.getAllByRole<HTMLInputElement>("textbox");
const button = (key: string) =>
	screen.queryByRole<HTMLButtonElement>("button", { name: t(key) });
const send = () => button("agents.chat.submitAnswer");
const openTerminal = () => button("agents.nativeChat.answer.openTerminal");
const write = (field: HTMLInputElement | undefined, value: string) =>
	fireEvent.change(field as HTMLInputElement, { target: { value } });
/** Lets the card take presses, or its timers run. */
const pass = (ms: number) =>
	act(async () => {
		await vi.advanceTimersByTimeAsync(ms);
	});
async function press(control: HTMLElement | null) {
	await pass(500);
	fireEvent.click(control as HTMLElement);
	await pass(0);
}
/** A send whose outcome the test gives. */
function pendingSend() {
	let settle!: { resolve(): void; reject(cause: unknown): void };
	mocks.answers.mockImplementationOnce(
		() =>
			new Promise((resolve, reject) => {
				settle = { resolve: () => resolve({}), reject };
			}),
	);
	return {
		resolve: () => act(async () => settle.resolve()),
		refuse: (code: string, details?: Record<string, unknown>) =>
			act(async () =>
				settle.reject(
					new DureBackendRequestError(
						code,
						"refused",
						{ kind: "operation", disposition: "terminal" },
						details,
					),
				),
			),
	};
}

beforeEach(() => {
	vi.useFakeTimers();
	useStore.setState({ agents, agentActivity: {}, sessionAgentRuntimeState: {} });
	useNativeAgentQuestionAnswering.setState({ byAgent: new Map() });
	useBackendCompatibilityStore.setState({ profiles: [] });
	for (const mock of Object.values(mocks)) mock.mockReset().mockResolvedValue({});
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("a terminal agent's questions on one card", () => {
	it("sends every answer whole once each question has one", async () => {
		hostSays(all);
		render(conversation());
		expect(send()?.disabled).toBe(true);
		fireEvent.click(option("SQLite"));
		fireEvent.click(option("Tests"));
		fireEvent.click(option("Lint, fast"));
		write(ownWords()[1], " and the docs ");
		// Several choices and own words stand together.
		expect(option("Tests").checked).toBe(true);
		expect(option("Lint, fast").checked).toBe(true);
		expect(send()?.disabled).toBe(true);
		write(ownWords()[2], "Dure, maybe");
		expect(send()?.disabled).toBe(false);
		await press(send());
		expect(mocks.answers).toHaveBeenCalledExactlyOnceWith(target, "attention-8", [
			{ question: "Which database?", labels: ["SQLite"] },
			{
				question: "Which checks?",
				labels: ["Lint, fast", "Tests"],
				ownWords: " and the docs ",
			},
			{ question: "What is it called?", labels: [], ownWords: "Dure, maybe" },
		]);
		expect(mocks.pick).not.toHaveBeenCalled();
	});

	it("says which questions keep Send shut, once one is answered", () => {
		hostSays(all);
		render(conversation());
		const open = () =>
			screen.queryAllByText(t("agents.chat.questionOpenOrWrite")).length;
		expect(open()).toBe(0);
		fireEvent.click(option("SQLite"));
		expect(open()).toBe(1);
		fireEvent.click(option("Tests"));
		expect(open()).toBe(0);
	});

	it("takes one choice or own words where a question takes one answer", async () => {
		hostSays(one);
		render(conversation());
		fireEvent.click(option("SQLite"));
		write(ownWords()[0], "Redis");
		expect(option("SQLite").checked).toBe(false);
		fireEvent.click(option("Postgres"));
		expect(ownWords()[0]?.value).toBe("");
		// A single choice too: no key beside it.
		await press(send());
		expect(mocks.answers).toHaveBeenCalledExactlyOnceWith(target, "attention-8", [
			{ question: "Which database?", labels: ["Postgres"] },
		]);
		expect(mocks.pick).not.toHaveBeenCalled();
	});

	it("names a question and its choices as the Host holds them", async () => {
		hostSays({
			takesAnswers: true,
			questions: [
				{
					question: "Who?",
					exactQuestion: "Who\u200d?",
					options: [{ label: "👩💻", exactLabel: "👩\u200d💻" }],
				},
			],
		});
		render(conversation());
		fireEvent.click(option("👩💻"));
		await press(send());
		expect(mocks.answers.mock.lastCall?.[2]).toEqual([
			{ question: "Who\u200d?", labels: ["👩\u200d💻"] },
		]);
	});

	it("sends with Enter from the field, and leaves tab and arrow keys to the fields as the Chat card does", async () => {
		hostSays(one);
		render(conversation());
		const [first, second] = screen.getAllByRole<HTMLInputElement>("radio");
		expect(first?.name).toBe(second?.name);
		const controls = [
			...document.querySelectorAll<HTMLElement>("input, button"),
		].filter((control) => control.tabIndex >= 0);
		expect(controls.slice(-1)[0]).toBe(send());
		write(ownWords()[0], "Redis");
		await pass(500);
		fireEvent.keyDown(ownWords()[0] as HTMLElement, { key: "Enter" });
		fireEvent.submit(ownWords()[0]?.form as HTMLFormElement);
		expect(mocks.answers).toHaveBeenCalledOnce();
	});

	it("keeps what the person wrote through a render, another reading and another conversation", () => {
		hostSays(all);
		const { rerender } = render(conversation());
		fireEvent.click(option("Types"));
		write(ownWords()[2], "Dure");
		const kept = () => {
			expect(option("Types").checked).toBe(true);
			expect(ownWords()[2]?.value).toBe("Dure");
		};
		rerender(conversation());
		kept();
		hostSays({ ...all, questions: all.questions.map((asked) => ({ ...asked })) }, { revision: "2" });
		kept();
		rerender(conversation(other));
		expect(card()).toBeNull();
		// An update nobody asked for just now waits for those words.
		vi.spyOn(performance, "now").mockReturnValue(1e9);
		expect(personIsWriting()).toBe(true);
		rerender(conversation());
		kept();
		// While its conversation is away, the question ends.
		rerender(conversation(other));
		hostSays(undefined);
		expect(personIsWriting()).toBe(false);
		vi.mocked(performance.now).mockRestore();
	});
});

describe("questions on an SSH server", () => {
	const remote = (backendProfileId?: string) =>
		managedAgentFixture({
			...helper,
			provider: "claude",
			sessionKind: "ssh",
			runtimeBinding: {
				...remoteHmuxManagedBinding("s-helper", "workspace-1", "host", "bridge"),
				backendProfileId,
			},
		});

	it("checks and sends through the server's profile even when the local backend is older", async () => {
		useBackendCompatibilityStore.setState({
			profiles: [
				testDureBackendProfile("local", "local", {
					missingCapabilities: [ANSWER_QUESTIONS_CAPABILITY],
				}),
				testDureBackendProfile("server", "ssh"),
			],
		});
		hostSays(all);
		render(conversation(remote("server")));
		fireEvent.click(option("SQLite"));
		fireEvent.click(option("Tests"));
		write(ownWords()[2], "Dure");
		await press(send());
		expect(mocks.answers).toHaveBeenCalledExactlyOnceWith(
			{ ...target, backendProfileId: "server" },
			"attention-8",
			[
				{ question: database.question, labels: ["SQLite"] },
				{ question: checks.question, labels: ["Tests"] },
				{ question: name.question, labels: [], ownWords: "Dure" },
			],
		);
	});

	it("sends an older Host's single choice to the same server", async () => {
		hostSays({ ...one, takesAnswers: undefined });
		render(conversation(remote("server")));
		fireEvent.click(option("SQLite"));
		await press(send());
		expect(mocks.pick).toHaveBeenCalledExactlyOnceWith(
			{ ...target, backendProfileId: "server" },
			"attention-8",
			database.question,
			"SQLite",
		);
	});

	it.each([
		["one choice", one],
		["several questions", all],
		["an older Host's choice", { ...one, takesAnswers: undefined }],
	] as const)("shows %s and opens the terminal without a backend", (_, ask) => {
		hostSays(ask);
		render(conversation(remote()));
		for (const { question } of ask.questions) {
			expect(screen.getByText(question)).toBeTruthy();
		}
		expect(send()).toBeNull();
		expect(screen.queryByRole("radio")).toBeNull();
		expect(screen.queryByRole("textbox")).toBeNull();
		expect(
			screen.getByText(t("agents.nativeChat.question.inTerminal")),
		).toBeTruthy();
		fireEvent.click(openTerminal() as HTMLElement);
		expect(mocks.open).toHaveBeenCalledExactlyOnceWith("helper", "helper");
		expect(mocks.pick).not.toHaveBeenCalled();
		expect(mocks.answers).not.toHaveBeenCalled();
	});

	it("keeps own words readable when only the terminal can answer, and editable on return", () => {
		hostSays(one);
		const { rerender } = render(conversation(remote("server")));
		write(ownWords()[0], " Redis ");
		rerender(conversation(remote()));
		expect(send()).toBeNull();
		expect(openTerminal()).toBeTruthy();
		expect(ownWords()[0]?.readOnly).toBe(true);
		expect(ownWords()[0]?.value).toBe(" Redis ");
		rerender(conversation(remote("server")));
		expect(ownWords()[0]?.readOnly).toBe(false);
		expect(ownWords()[0]?.value).toBe(" Redis ");
	});

	it("does not offer a second key when the server's receipt is lost", async () => {
		mocks.pick.mockRejectedValueOnce({
			code: "agent_runtime_native_answer_unconfirmed",
		});
		hostSays({ ...one, takesAnswers: undefined });
		render(conversation(remote("server")));
		fireEvent.click(option("SQLite"));
		await press(send());
		expect(screen.getByRole("alert").textContent).toContain(
			t("agents.nativeChat.answer.error.unconfirmed"),
		);
		expect(send()).toBeNull();
		expect(openTerminal()).toBeTruthy();
		expect(mocks.pick).toHaveBeenCalledOnce();
	});

	it("reports a lost receipt even when the Host has already moved on", async () => {
		const sending = pendingSend();
		hostSays(one);
		render(conversation(remote("server")));
		write(ownWords()[0], "Redis");
		await press(send());
		hostSays(undefined);
		await sending.refuse("agent_runtime_native_answer_unconfirmed");
		expect(screen.getByRole("alert").textContent).toContain(
			t("agents.nativeChat.answer.error.unconfirmed"),
		);
		expect(ownWords()[0]?.value).toBe("Redis");
		expect(send()).toBeNull();
		await pass(5_000);
		expect(card()).toBeNull();
		expect(mocks.answers).toHaveBeenCalledOnce();
	});

	it.each([
		"agent_runtime_native_answer_unconfirmed",
		"backend_request_deadline_exceeded",
	])("keeps an unconfirmed answer after %s without offering to send again", async (code) => {
		const sending = pendingSend();
		hostSays(one);
		render(conversation(remote("server")));
		write(ownWords()[0], "Redis");
		await press(send());
		await sending.refuse(code);
		expect(screen.getByRole("alert").textContent).toContain(
			t("agents.nativeChat.answer.error.unconfirmed"),
		);
		expect(ownWords()[0]?.value).toBe("Redis");
		expect(send()).toBeNull();
		expect(openTerminal()).toBeTruthy();
		await pass(5_000);
		expect(mocks.answers).toHaveBeenCalledOnce();
	});
});

describe("a question someone else answered first", () => {
	const said = () => screen.queryByText(t("agents.nativeChat.question.answered"));

	it.each([
		"agent_runtime_native_already_answered",
		"agent_runtime_native_answer_changed",
	])("says so and goes after %s, and never that something failed", async (code) => {
		const sending = pendingSend();
		hostSays(one);
		render(conversation());
		fireEvent.click(option("SQLite"));
		await press(send());
		// The question may end before the refusal comes back.
		hostSays(undefined);
		expect(card()).toBeTruthy();
		await sending.refuse(code);
		expect(said()?.getAttribute("role")).toBe("status");
		expect(screen.getByText(t("agents.nativeChat.question.notSent"))).toBeTruthy();
		// Nothing asks the person any more.
		expect(screen.queryByText(t("agents.chat.questionRequired"))).toBeNull();
		expect(screen.queryByRole("alert")).toBeNull();
		expect(send()).toBeNull();
		await pass(5_000);
		expect(card()).toBeNull();
	});

	it("says nothing of an answer when only a key was pressed in the terminal", async () => {
		const sending = pendingSend();
		hostSays(one);
		render(conversation());
		fireEvent.click(option("SQLite"));
		await press(send());
		await sending.refuse("agent_runtime_native_answer_changed");
		expect(said()).toBeNull();
		expect(screen.getByRole("alert").textContent).toContain(
			t("agents.nativeChat.answer.error.changed"),
		);
		expect(option("SQLite").checked).toBe(true);
	});

	it("leads to the terminal, with what the person chose, when the question stays open", async () => {
		const sending = pendingSend();
		hostSays({ ...all, questions: [database, name] });
		render(conversation());
		fireEvent.click(option("SQLite"));
		write(ownWords()[1], "Dure");
		await press(send());
		hostSays({ questions: [database, name] });
		await sending.refuse("agent_runtime_native_already_answered");
		await pass(4_999);
		expect(said()).toBeTruthy();
		await pass(1);
		expect(said()).toBeNull();
		expect(screen.getByText(t("agents.nativeChat.question.inTerminal"))).toBeTruthy();
		expect(ownWords()[0]?.value).toBe("Dure");
		expect(send()).toBeNull();
		expect(openTerminal()).toBeTruthy();
	});
});

describe("answers the Host took", () => {
	it("show as sent, and come back with the way to the terminal when the question is still open after 5 seconds", async () => {
		const sending = pendingSend();
		hostSays(all);
		const { rerender } = render(conversation());
		fireEvent.click(option("SQLite"));
		fireEvent.click(option("Types"));
		write(ownWords()[2], "Dure");
		await press(send());
		// The Host takes no more answers from the moment it has these.
		hostSays(taken(all));
		expect(card()).toBeTruthy();
		expect(send()?.disabled).toBe(true);
		await sending.resolve();
		const sent = () => screen.queryByText(t("agents.nativeChat.question.sent"));
		expect(sent()?.getAttribute("role")).toBe("status");
		expect(send()).toBeNull();
		await pass(4_999);
		expect(sent()).toBeTruthy();
		expect(openTerminal()).toBeNull();
		await pass(1);
		expect(sent()).toBeNull();
		expect(screen.getByText(t("agents.nativeChat.question.notTaken"))).toBeTruthy();
		expect(option("SQLite").checked).toBe(true);
		expect(option("Types").checked).toBe(true);
		expect(ownWords().slice(-1)[0]?.value).toBe("Dure");
		// It reads, and changes no more: the Host refuses a second set.
		expect(option("Postgres").disabled).toBe(true);
		expect(ownWords().slice(-1)[0]?.readOnly).toBe(true);
		expect(send()).toBeNull();
		// So it stays in another conversation and back.
		rerender(conversation(other));
		rerender(conversation());
		expect(option("SQLite").checked).toBe(true);
		fireEvent.click(openTerminal() as HTMLElement);
		expect(mocks.open).toHaveBeenCalledWith("helper", "helper");
	});

	it("take the card away with the question, also while they are away", async () => {
		const sending = pendingSend();
		hostSays(one);
		const { rerender } = render(conversation());
		fireEvent.click(option("SQLite"));
		await press(send());
		rerender(conversation(other));
		await sending.resolve();
		rerender(conversation());
		expect(screen.getByText(t("agents.nativeChat.question.sent"))).toBeTruthy();
		hostSays(undefined);
		expect(card()).toBeNull();
		await pass(5_000);
		expect(card()).toBeNull();
	});

	it("say why they were not delivered and lead to the terminal, with the choices kept", async () => {
		const sending = pendingSend();
		hostSays(all);
		render(conversation());
		fireEvent.click(option("SQLite"));
		fireEvent.click(option("Types"));
		write(ownWords()[2], "Dure");
		await press(send());
		hostSays(taken(all));
		await sending.refuse("agent_runtime_native_answer_unavailable");
		expect(screen.getByRole("alert").textContent).toContain(
			t("agents.nativeChat.answer.error.unavailable"),
		);
		expect(option("SQLite").checked).toBe(true);
		expect(send()).toBeNull();
		expect(openTerminal()).toBeTruthy();
	});
});

describe("a Host that takes no answers any more, as when the hook that waited is gone", () => {
	const byKey = { ...one, takesAnswers: undefined };
	const said = () => screen.queryByText(t("agents.nativeChat.question.answered"));

	it("keeps a choice, which then goes as a key", async () => {
		hostSays(one);
		render(conversation());
		fireEvent.click(option("SQLite"));
		hostSays(byKey);
		expect(said()).toBeNull();
		expect(option("SQLite").checked).toBe(true);
		fireEvent.click(option("Postgres"));
		await press(send());
		expect(mocks.pick).toHaveBeenCalledExactlyOnceWith(
			target,
			"attention-8",
			"Which database?",
			"Postgres",
		);
		expect(mocks.answers).not.toHaveBeenCalled();
	});

	it.each([
		["one question", one, byKey],
		["several", all, taken(all)],
	])("keeps own words to %s readable, and leads to the terminal", (_, before, after) => {
		hostSays(before);
		render(conversation());
		write(ownWords()[0], "Redis");
		hostSays(after);
		// Nobody answered it.
		expect(said()).toBeNull();
		expect(ownWords()[0]?.value).toBe("Redis");
		expect(ownWords()[0]?.readOnly).toBe(true);
		expect(screen.getByText(t("agents.nativeChat.question.inTerminal"))).toBeTruthy();
		expect(openTerminal()).toBeTruthy();
		expect(send()).toBeNull();
	});

	it("gives the next question nothing of the choice", () => {
		hostSays(one);
		render(conversation());
		fireEvent.click(option("SQLite"));
		hostSays(byKey, { attentionId: "attention-9" });
		expect(option("SQLite").checked).toBe(false);
		expect(send()?.disabled).toBe(true);
	});
});

describe("a question that ends while the person types", () => {
	it("takes the card away and leaves nothing for the next one", async () => {
		hostSays(all);
		render(conversation());
		write(ownWords()[0], "Redis");
		hostSays(undefined);
		expect(card()).toBeNull();
		expect(useNativeAgentQuestionAnswering.getState().byAgent.size).toBe(0);

		hostSays(all);
		write(ownWords()[0], "Redis");
		// The next one asks the same.
		hostSays(all, { attentionId: "attention-9" });
		expect(ownWords()[0]?.value).toBe("");
		expect(send()?.disabled).toBe(true);
	});

	it("gives the next question nothing of answers still on their way", async () => {
		const sending = pendingSend();
		hostSays(one);
		render(conversation());
		fireEvent.click(option("SQLite"));
		await press(send());
		hostSays(one, { attentionId: "attention-9" });
		await sending.resolve();
		expect(option("SQLite").checked).toBe(false);
		expect(send()).toBeTruthy();
		expect(screen.queryByText(t("agents.nativeChat.question.sent"))).toBeNull();
	});
});

describe("where the Host or the backend is older", () => {
	const byKey = { ...one, takesAnswers: undefined };

	it("picks one option with its key as before", async () => {
		hostSays(byKey);
		render(conversation());
		// Own words are the terminal's.
		expect(screen.queryByRole("textbox")).toBeNull();
		fireEvent.click(option("SQLite"));
		await press(send());
		expect(mocks.pick).toHaveBeenCalledExactlyOnceWith(
			target,
			"attention-8",
			"Which database?",
			"SQLite",
		);
		expect(mocks.answers).not.toHaveBeenCalled();
		expect(card()).toBeNull();
	});

	it("leaves everything else to the terminal as before", () => {
		hostSays(taken(all));
		render(conversation());
		expect(screen.getByText(t("agents.nativeChat.question.inTerminal"))).toBeTruthy();
		expect(screen.queryByRole("checkbox")).toBeNull();
		expect(send()).toBeNull();
	});

	it("does the same for a backend known to predate the answers", async () => {
		useBackendCompatibilityStore.setState({
			profiles: [
				testDureBackendProfile("local", "local", {
					missingCapabilities: [ANSWER_QUESTIONS_CAPABILITY],
				}),
			],
		});
		hostSays(one);
		const { unmount } = render(conversation());
		expect(screen.queryByRole("textbox")).toBeNull();
		fireEvent.click(option("SQLite"));
		await press(send());
		expect(mocks.pick).toHaveBeenCalledOnce();
		expect(mocks.answers).not.toHaveBeenCalled();
		unmount();
		hostSays(all);
		render(conversation());
		expect(screen.getByText(t("agents.nativeChat.question.inTerminal"))).toBeTruthy();
	});

	it("falls back to the key, or the terminal, when the backend refuses for want of the capability", async () => {
		const missing = { capability: ANSWER_QUESTIONS_CAPABILITY };
		let sending = pendingSend();
		hostSays(one);
		render(conversation());
		fireEvent.click(option("SQLite"));
		await press(send());
		await sending.refuse("backend_transport_capability_missing", missing);
		expect(mocks.pick).toHaveBeenCalledExactlyOnceWith(
			target,
			"attention-8",
			"Which database?",
			"SQLite",
		);

		sending = pendingSend();
		hostSays({ ...one, dialogName: undefined }, { attentionId: "attention-9" });
		write(ownWords()[0], "Redis");
		await press(send());
		await sending.refuse("backend_transport_capability_missing", missing);
		expect(mocks.pick).toHaveBeenCalledOnce();
		expect(screen.getByText(t("agents.nativeChat.question.inTerminal"))).toBeTruthy();
		expect(ownWords()[0]?.value).toBe("Redis");
	});

	it("keeps what the person wrote when the backend turns out older meanwhile", () => {
		hostSays(one);
		render(conversation());
		write(ownWords()[0], "Redis");
		act(() =>
			useBackendCompatibilityStore.setState({
				profiles: [
					testDureBackendProfile("local", "local", {
						missingCapabilities: [ANSWER_QUESTIONS_CAPABILITY],
					}),
				],
			}),
		);
		expect(ownWords()[0]?.value).toBe("Redis");
		expect(send()).toBeNull();
		expect(openTerminal()).toBeTruthy();
	});
});
