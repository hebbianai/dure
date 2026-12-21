// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentPendingRequestCard } from "@/components/agents/chat/AgentPendingRequestCard";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";

vi.mock("@/lib/platform/externalOpen", () => ({
	openExternalUrl: vi.fn(async () => {}),
}));

function pending(
	kind: "permission" | "question",
	payload: unknown,
	requestId = "request-1",
): AgentPendingRequestV1 {
	return {
		interactionSessionId: "interaction-1",
		runtime: {
			runtimeGeneration: "runtime-1",
			providerEpoch: "query-1",
		},
		request: {
			requestId,
			kind,
			turnId: null,
			clientMessageId: "message-1",
			payload,
			createdAtMs: 1,
		},
	};
}

function questionPayload(question = "Which database should we use?") {
	return {
		toolName: "AskUserQuestion",
		input: {
			questions: [
				{
					header: "Database",
					multiSelect: false,
					options: [
						{
							description: "Use the local database",
							label: "SQLite",
						},
						{
							description: "Use the server database",
							label: "Postgres",
						},
					],
					question,
				},
			],
		},
	};
}

/** Lets a drawn card stand until it takes an answer. */
const letItStand = () => act(() => vi.advanceTimersByTime(500));

beforeEach(() => vi.useFakeTimers({ shouldAdvanceTime: true }));

describe("AgentPendingRequestCard", () => {
	afterEach(() => {
		cleanup();
		vi.useRealTimers();
	});

	it("names the files it changes, those outside the working folder first and under words of their own", () => {
		const card = (presentation: object) => {
			cleanup();
			render(
				<AgentPendingRequestCard
					pending={pending("permission", { presentation })}
					busy={false}
					onAnswer={vi.fn()}
				/>,
			);
			return screen.getByRole("region");
		};
		const outside = {
			path: "/Users/someone/notes/today.md",
			change: "add",
			outsideWorkspace: true,
		};
		const inside = { path: "/work/a.ts", change: "update" };
		const both = card({ files: [outside, inside], moreFilesOutside: 2 });
		const said = both.textContent ?? "";
		const order = [
			t("agents.chat.files.outside"),
			`${t("agents.chat.files.add")}${outside.path}`,
			t("agents.chat.files.more", { count: 2 }),
			t("agents.chat.files.inside"),
			`${t("agents.chat.files.update")}${inside.path}`,
		].map((text) => said.indexOf(text));
		expect(order).toEqual([...order].sort((a, b) => a - b));
		expect(order).not.toContain(-1);

		const linked = card({
			files: [{ ...outside, path: "/work/link", target: "/etc/hosts" }],
		});
		expect(linked.textContent).toContain(
			`/work/link${t("agents.chat.files.actualLocation")} /etc/hosts`,
		);
		const moved = card({ files: [{ ...inside, movedTo: "/work/b.ts" }] });
		expect(moved.textContent).toContain(t("agents.chat.files.move"));
		expect(moved.textContent).toContain("/work/b.ts");
		// Nothing lies outside, so it needs no heading.
		expect(moved.textContent).not.toContain(t("agents.chat.files.inside"));
		expect(card({ files: [] }).textContent).toContain(
			t("agents.chat.files.unknown"),
		);
	});

	it.each(["permission", "question"] as const)(
		"defers a collapsed %s payload across 20 updates and shows current JSON when expanded",
		async (kind) => {
			const serialized = vi.fn();
			const largeText = "x".repeat(32 * 1024);
			const payload = (revision: string) => {
				const value = {
					...(kind === "question"
						? questionPayload()
						: { toolName: "Bash", input: { command: "pwd" } }),
					largeText,
					revision,
				};
				return {
					...value,
					toJSON: () => {
						serialized();
						return value;
					},
				};
			};
			const onAnswer = vi.fn();
			const content = (value: unknown, busy = false) => (
				<AgentPendingRequestCard
					pending={pending(kind, value)}
					busy={busy}
					onAnswer={onAnswer}
				/>
			);
			const initial = payload("initial");
			const view = render(null);
			for (let update = 0; update < 20; update += 1) {
				view.rerender(content(initial, update % 2 === 0));
			}
			expect(serialized.mock.calls).toHaveLength(0);
			expect(view.container.querySelector("pre")).toBeNull();
			const summary = screen.getByText(t("agents.chat.requestDetails"));
			fireEvent.click(summary);
			await waitFor(() =>
				expect(view.container.querySelector("pre")?.textContent).toContain(
					'"revision": "initial"',
				),
			);
			expect(serialized.mock.calls).toHaveLength(1);
			expect(view.container.querySelector("pre")?.textContent).toContain(
				largeText,
			);
			view.rerender(content(payload("expanded update")));
			expect(view.container.querySelector("pre")?.textContent).toContain(
				'"revision": "expanded update"',
			);

			fireEvent.click(summary);
			await waitFor(() =>
				expect(view.container.querySelector("pre")).toBeNull(),
			);
			serialized.mockClear();
			const latest = payload("latest");
			for (let update = 0; update < 20; update += 1) {
				view.rerender(content(latest, update % 2 === 0));
			}
			expect(serialized.mock.calls).toHaveLength(0);
			fireEvent.click(summary);
			await waitFor(() =>
				expect(view.container.querySelector("pre")?.textContent).toContain(
					'"revision": "latest"',
				),
			);
			expect(serialized.mock.calls).toHaveLength(1);
			expect(onAnswer).not.toHaveBeenCalled();
		},
	);

	it("projects permission presentation and an exact decision", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={pending("permission", {
					presentation: {
						description: "Claude will inspect the working directory",
						title: "Run pwd",
					},
					toolName: "Bash",
				})}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();

		expect(screen.getByText("Run pwd")).toBeTruthy();
		expect(
			screen.getByText("Claude will inspect the working directory"),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.allow") }),
		);
		expect(onAnswer).toHaveBeenCalledWith({ decision: "allow" });
	});

	it("shows a command's lines and blanks as they are", () => {
		const command = "echo start # build the docs\nls    -la";
		render(
			<AgentPendingRequestCard
				pending={pending("permission", {
					toolName: "Bash",
					presentation: { description: command },
				})}
				busy={false}
				onAnswer={vi.fn()}
			/>,
		);
		const shown = screen.getByText(
			(_, node) => node?.textContent === command && node.tagName === "P",
		);
		expect(shown.className).toContain("whitespace-pre-wrap");
	});

	describe("a press meant for another card", () => {
		const onAnswer = vi.fn();
		const asks = (requestId: string, stack?: string[]) => (
			<AgentPendingRequestCard
				pending={pending("permission", { toolName: "Bash" }, requestId)}
				busy={false}
				onAnswer={(answer) => onAnswer(requestId, answer)}
				stack={stack}
			/>
		);
		const allow = () =>
			screen.getByRole("button", { name: t("agents.chat.allow") });
		const held = () => allow().getAttribute("aria-disabled") === "true";
		const press = (button: HTMLElement) => {
			fireEvent.pointerDown(button);
			fireEvent.click(button, { detail: 1 });
		};
		beforeEach(() => onAnswer.mockClear());

		it("answers no request it did not begin on", () => {
			const card = render(asks("request-a"));
			letItStand();
			const first = allow();
			fireEvent.pointerDown(first);
			card.rerender(asks("request-b"));
			letItStand();
			expect(allow()).not.toBe(first);
			fireEvent.click(allow(), { detail: 1 });
			expect(onAnswer).not.toHaveBeenCalled();
			press(allow());
			expect(onAnswer.mock.calls).toEqual([
				["request-b", { decision: "allow" }],
			]);
		});

		it("answers once when pressed twice, though the next card follows", () => {
			const card = render(asks("request-a"));
			letItStand();
			press(allow());
			// Its card goes, and the next request's comes up in its place.
			card.rerender(<div />);
			card.rerender(asks("request-b"));
			expect(held()).toBe(true);
			press(allow());
			expect(onAnswer.mock.calls.map(([request]) => request)).toEqual([
				"request-a",
			]);
			letItStand();
			press(allow());
			expect(onAnswer).toHaveBeenLastCalledWith("request-b", {
				decision: "allow",
			});
		});

		it("answers nothing for a card that just moved up", () => {
			const card = render(asks("request-b", ["request-a", "request-b"]));
			letItStand();
			expect(held()).toBe(false);
			card.rerender(asks("request-b", ["request-b"]));
			expect(held()).toBe(true);
			press(allow());
			expect(onAnswer).not.toHaveBeenCalled();
			letItStand();
			press(allow());
			expect(onAnswer).toHaveBeenCalledOnce();
		});

		it("answers nothing for a press that began while it was held", () => {
			render(asks("request-a"));
			act(() => vi.advanceTimersByTime(450));
			fireEvent.pointerDown(allow());
			act(() => vi.advanceTimersByTime(100));
			expect(held()).toBe(false);
			fireEvent.click(allow(), { detail: 1 });
			expect(onAnswer).not.toHaveBeenCalled();
			press(allow());
			expect(onAnswer).toHaveBeenCalledOnce();
		});

		it("holds again when the cards change and change back at once", () => {
			const both = ["request-a", "request-b"];
			const card = render(asks("request-b", both));
			letItStand();
			card.rerender(asks("request-b", ["request-b"]));
			card.rerender(asks("request-b", both));
			press(allow());
			expect(onAnswer).not.toHaveBeenCalled();
		});

		it("keeps the focus and what is typed while the cards change", () => {
			const question = (stack: string[]) => (
				<AgentPendingRequestCard
					pending={pending(
						"question",
						{
							input: {
								questions: [
									{ id: "q", isOther: true, options: [], question: "Which?" },
								],
							},
						},
						"request-a",
					)}
					busy={false}
					onAnswer={onAnswer}
					stack={stack}
				/>
			);
			const card = render(question(["request-a"]));
			letItStand();
			const other = screen.getByRole("textbox");
			other.focus();
			fireEvent.change(other, { target: { value: "half a" } });
			card.rerender(question(["request-a", "request-b"]));
			expect((other as HTMLInputElement).disabled).toBe(false);
			expect(document.activeElement).toBe(other);
			fireEvent.change(other, { target: { value: "half a sentence" } });
			fireEvent.submit(other.closest("form") as HTMLFormElement);
			expect(onAnswer).not.toHaveBeenCalled();
			letItStand();
			fireEvent.submit(other.closest("form") as HTMLFormElement);
			expect(onAnswer).toHaveBeenCalledOnce();

			cleanup();
			const permission = render(asks("request-b", ["request-b"]));
			allow().focus();
			permission.rerender(asks("request-b", ["request-b", "request-c"]));
			expect(document.activeElement).toBe(allow());
		});

		it("forgets typing, a scroll and a press that came to nothing", () => {
			const card = render(asks("request-a", ["request-a"]));
			const clickOfATool = () => fireEvent.click(allow(), { detail: 0 });
			// Both began while the card was held.
			fireEvent.pointerDown(allow());
			fireEvent.pointerCancel(allow());
			letItStand();
			clickOfATool();
			expect(onAnswer).toHaveBeenCalledTimes(1);
			card.rerender(asks("request-a", ["request-a", "request-b"]));
			fireEvent.pointerDown(allow());
			act(() => vi.advanceTimersByTime(5_000));
			clickOfATool();
			expect(onAnswer).toHaveBeenCalledTimes(2);
			cleanup();

			render(
				<AgentPendingRequestCard
					pending={pending("question", questionPayload())}
					busy={false}
					onAnswer={onAnswer}
				/>,
			);
			const option = screen.getByRole("radio", { name: "SQLite" });
			expect(option.closest(".pointer-events-none")).not.toBeNull();
			fireEvent.keyDown(option, { key: " " });
			letItStand();
			expect(option.closest(".pointer-events-none")).toBeNull();
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.chat.declineQuestion") }),
				{ detail: 0 },
			);
			expect(onAnswer).toHaveBeenCalledTimes(3);
		});

		it("takes Enter in a field after a click there during the hold, once", () => {
			render(
				<AgentPendingRequestCard
					pending={pending("question", {
						input: {
							questions: [
								{ id: "q", isOther: true, options: [], question: "Which?" },
							],
						},
					})}
					busy={false}
					onAnswer={onAnswer}
				/>,
			);
			const field = screen.getByRole("textbox");
			const enter = (repeat = false) => {
				// What a browser does with Enter in a form's field.
				if (fireEvent.keyDown(field, { key: "Enter", repeat }))
					fireEvent.submit(field.closest("form") as HTMLFormElement);
			};
			fireEvent.pointerDown(field);
			fireEvent.change(field, { target: { value: "yes" } });
			enter();
			expect(onAnswer).not.toHaveBeenCalled();
			letItStand();
			enter(true);
			expect(onAnswer).not.toHaveBeenCalled();
			enter();
			expect(onAnswer).toHaveBeenCalledOnce();
			enter(true);
			enter(true);
			expect(onAnswer).toHaveBeenCalledOnce();
		});

		it("chooses no option for a touch that began during the hold", () => {
			render(
				<AgentPendingRequestCard
					pending={pending("question", questionPayload())}
					busy={false}
					onAnswer={onAnswer}
				/>,
			);
			const option = () =>
				screen.getByRole("radio", { name: "SQLite" }) as HTMLInputElement;
			const label = () => option().closest("label") as HTMLElement;
			fireEvent.pointerDown(label());
			letItStand();
			fireEvent.click(label(), { detail: 1 });
			expect(option().checked).toBe(false);
			fireEvent.click(option(), { detail: 1 });
			expect(option().checked).toBe(false);
			fireEvent.pointerDown(label());
			fireEvent.click(label(), { detail: 1 });
			expect(option().checked).toBe(true);
		});

		it("is another card in another terminal", () => {
			const inTerminal = (runtimeGeneration: string) => {
				const asked = pending(
					"permission",
					{ toolName: "Bash" },
					"attention-7",
				);
				return (
					<AgentPendingRequestCard
						pending={{
							...asked,
							runtime: { ...asked.runtime, runtimeGeneration },
						}}
						busy={false}
						onAnswer={onAnswer}
					/>
				);
			};
			const card = render(inTerminal("epoch-1"));
			letItStand();
			const before = allow();
			fireEvent.pointerDown(before);
			card.rerender(inTerminal("epoch-2"));
			expect(allow()).not.toBe(before);
			letItStand();
			fireEvent.click(allow(), { detail: 1 });
			expect(onAnswer).not.toHaveBeenCalled();
		});

		it("takes a key, and a held one only once", () => {
			const card = render(asks("request-a"));
			fireEvent.click(allow());
			expect(onAnswer).not.toHaveBeenCalled();
			letItStand();
			fireEvent.click(allow());
			expect(onAnswer).toHaveBeenCalledOnce();
			expect(fireEvent.keyDown(allow(), { key: "Enter" })).toBe(true);
			expect(fireEvent.keyDown(allow(), { key: "Enter", repeat: true })).toBe(
				false,
			);
			// The key's focus goes with the answered card.
			allow().focus();
			card.rerender(asks("request-b"));
			expect(document.activeElement).toBe(document.body);
		});
	});

	it.each([
		["permission", { toolName: "Bash", presentation: { title: "Run pwd" } }],
		["question", questionPayload()],
	] as const)(
		"draws a %s with the status table's needs-you mark on the chat glass",
		(kind, payload) => {
			render(
				<AgentPendingRequestCard
					pending={pending(kind, payload)}
					busy={false}
					onAnswer={vi.fn()}
				/>,
			);

			const card = screen.getByRole("region");
			const mark = card.querySelector(".agent-status-dot");
			expect(mark?.getAttribute("data-agent-tone")).toBe("attention");
			expect(mark?.getAttribute("aria-hidden")).toBe("true");
			for (const token of CHAT_GLASS_SURFACE.split(" ")) {
				expect(card.classList.contains(token)).toBe(true);
			}
			expect(card.classList.contains("bg-background")).toBe(false);
		},
	);

	it("submits an option under the exact question and separates its description", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={pending("question", questionPayload())}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();
		const sqlite = screen.getByRole("radio", {
			name: "SQLite",
		}) as HTMLInputElement;
		const description = screen.getByText("Use the local database");
		expect(sqlite.getAttribute("aria-describedby")).toBe(description.id);
		sqlite.focus();
		fireEvent.click(sqlite);
		expect(document.activeElement).toBe(sqlite);
		expect(sqlite.checked).toBe(true);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.submitAnswer") }),
		);

		expect(onAnswer).toHaveBeenCalledWith({
			answers: { "Which database should we use?": "SQLite" },
		});
	});

	it("supports provider-order multi-select and a mutually exclusive Other answer", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={pending("question", {
					input: {
						questions: [
							{
								multiSelect: true,
								options: [{ label: "Read" }, { label: "Test" }],
								question: "Which checks should run?",
							},
							{
								allowOther: true,
								multiSelect: false,
								options: [{ label: "Known target" }],
								question: "Which target should we use?",
							},
						],
					},
				})}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();

		fireEvent.click(screen.getByRole("checkbox", { name: "Read" }));
		fireEvent.click(screen.getByRole("checkbox", { name: "Test" }));
		const knownTarget = screen.getByRole("radio", {
			name: "Known target",
		}) as HTMLInputElement;
		fireEvent.click(knownTarget);
		fireEvent.change(screen.getByLabelText(t("agents.chat.otherAnswer")), {
			target: { value: "Fresh target" },
		});
		expect(knownTarget.checked).toBe(false);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.submitAnswer") }),
		);

		expect(onAnswer).toHaveBeenCalledWith({
			answers: {
				"Which checks should run?": "Read, Test",
				"Which target should we use?": "Fresh target",
			},
		});
	});

	it("declines a valid question without manufacturing an answer", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={pending("question", questionPayload())}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();

		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.declineQuestion") }),
		);
		expect(onAnswer).toHaveBeenCalledWith({ decision: "deny" });
	});

	it("keeps malformed payload inspectable and offers only an explicit decline", () => {
		render(
			<AgentPendingRequestCard
				pending={pending("question", {
					input: { questions: [{ malformed: true }] },
				})}
				busy={false}
				onAnswer={vi.fn()}
			/>,
		);

		expect(
			screen.queryByRole("button", { name: t("agents.chat.submitAnswer") }),
		).toBeNull();
		expect(screen.getByText(t("agents.chat.requestDetails"))).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.chat.declineQuestion") }),
		).toBeTruthy();
	});

	it("never captures or persists a provider-declared secret answer", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={pending("question", {
					input: {
						questions: [
							{
								id: "token",
								isSecret: true,
								options: [],
								question: "API token?",
							},
						],
					},
				})}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();

		expect(document.querySelector("input, textarea")).toBeNull();
		expect(
			screen.queryByRole("button", { name: t("agents.chat.submitAnswer") }),
		).toBeNull();
		expect(
			screen.getByText(t("agents.chat.sensitiveAnswerUnsupported")),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.declineQuestion") }),
		);
		expect(onAnswer).toHaveBeenCalledWith({ decision: "deny" });
	});

	it("disables every answer control while the controller lane is busy", () => {
		render(
			<AgentPendingRequestCard
				pending={pending("question", {
					input: {
						questions: [
							{
								allowOther: true,
								options: [{ label: "SQLite" }],
								question: "Database?",
							},
						],
					},
				})}
				busy
				onAnswer={vi.fn()}
			/>,
		);

		for (const control of [
			...screen.getAllByRole("radio"),
			...screen.getAllByRole("textbox"),
			...screen.getAllByRole("button"),
		]) {
			expect((control as HTMLInputElement | HTMLButtonElement).disabled).toBe(
				true,
			);
		}
	});

	it("names simultaneous question regions by their first exact question", () => {
		render(
			<>
				<AgentPendingRequestCard
					pending={pending("question", questionPayload(), "request-1")}
					busy={false}
					onAnswer={vi.fn()}
				/>
				<AgentPendingRequestCard
					pending={pending(
						"question",
						questionPayload("Which runtime should we use?"),
						"request-2",
					)}
					busy={false}
					onAnswer={vi.fn()}
				/>
			</>,
		);

		expect(
			screen.getByRole("region", { name: /Which database should we use/ }),
		).toBeTruthy();
		expect(
			screen.getByRole("region", { name: /Which runtime should we use/ }),
		).toBeTruthy();
	});

	it("wraps provider text and actions inside a narrow card", () => {
		const longQuestion = "WhichDatabase".repeat(24);
		render(
			<AgentPendingRequestCard
				pending={pending("question", questionPayload(longQuestion))}
				busy={false}
				onAnswer={vi.fn()}
			/>,
		);

		const card = screen.getByText(longQuestion).closest("section");
		expect(card?.className).toContain("[overflow-wrap:anywhere]");
		const actions = screen.getByRole("button", {
			name: t("agents.chat.submitAnswer"),
		}).parentElement;
		expect(actions?.className).toContain("flex-wrap");
	});

	it("says an aside on the way to the answers, which stay together, and is as before without one", () => {
		const aside = "Only the file is shown. The change is in the terminal.";
		const card = (props: { aside?: string; permissionDecisions?: [] }) => (
			<AgentPendingRequestCard
				pending={pending("permission", {
					toolName: "Write",
					presentation: { title: "Allow Write?", description: "/tmp/a.ts" },
				})}
				busy={false}
				onAnswer={vi.fn()}
				{...props}
			/>
		);
		const answer = (name: "allow" | "deny") =>
			screen.getByRole("button", { name: t(`agents.chat.${name}`) });
		const view = render(card({}));
		const plain = answer("allow").parentElement as HTMLElement;
		expect(plain.className).toBe("mt-3 flex flex-wrap justify-end gap-2");
		expect(plain.querySelector("p")).toBeNull();

		view.rerender(card({ aside }));
		const line = screen.getByText(aside);
		expect(line.tagName).toBe("P");
		// Read before either answer, and wrapped apart from them as one group.
		for (const name of ["deny", "allow"] as const) {
			expect(
				line.compareDocumentPosition(answer(name)) &
					Node.DOCUMENT_POSITION_FOLLOWING,
			).toBeTruthy();
		}
		const answers = answer("allow").parentElement as HTMLElement;
		expect(answer("deny").parentElement).toBe(answers);
		expect(answers.className).toBe("flex flex-wrap justify-end gap-2");
		expect(line.nextElementSibling).toBe(answers);
		expect(line.parentElement?.className).toContain("flex-wrap");

		// It stands beside answers: a card without any says where it is answered.
		view.rerender(card({ aside, permissionDecisions: [] }));
		expect(screen.queryByText(aside)).toBeNull();
	});
});

describe("how long Allow holds", () => {
	afterEach(() => cleanup());

	it.each([
		[undefined, "agents.chat.allow"],
		["turn", "agents.chat.allowForTurn"],
	] as const)("with the scope %s the answer is called %s", (allowScope, key) => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={pending("permission", {
					presentation: { description: "Needs the network", allowScope },
				})}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();
		fireEvent.click(screen.getByRole("button", { name: t(key) }));
		expect(onAnswer).toHaveBeenLastCalledWith({ decision: "allow" });
	});
});

describe("always allow", () => {
	afterEach(() => cleanup());

	const asked = pending("permission", {
		presentation: { title: "Allow Bash?", description: "npm run build" },
		toolName: "Bash",
	});
	const decisions = ["allow", "deny", "allow_always"] as const;

	it("is offered with the rule it saves, and answers with it", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={asked}
				busy={false}
				onAnswer={onAnswer}
				permissionDecisions={decisions}
				alwaysRule="Bash(npm run *)"
			/>,
		);
		letItStand();
		expect(screen.getByText(t("agents.chat.allowAlwaysSaves"))).toBeTruthy();
		expect(screen.getByText("Bash(npm run *)").tagName).toBe("CODE");
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.allowAlways") }),
		);
		expect(onAnswer).toHaveBeenLastCalledWith({ decision: "allow_always" });
	});

	it("shows a broad rule exactly as it is saved", () => {
		for (const rule of ["Bash(*)", "Bash(/opt/tools/*)"]) {
			render(
				<AgentPendingRequestCard
					pending={asked}
					busy={false}
					onAnswer={vi.fn()}
					permissionDecisions={decisions}
					alwaysRule={rule}
				/>,
			);
			expect(screen.getByText(rule).textContent).toBe(rule);
			cleanup();
		}
	});

	it("holds the card again when it comes, as the answers move under the pointer", () => {
		const onAnswer = vi.fn();
		const card = (alwaysRule?: string) => (
			<AgentPendingRequestCard
				pending={asked}
				busy={false}
				onAnswer={onAnswer}
				permissionDecisions={alwaysRule ? decisions : ["allow", "deny"]}
				alwaysRule={alwaysRule}
			/>
		);
		const view = render(card());
		letItStand();
		view.rerender(card("Bash(npm run *)"));
		const always = screen.getByRole("button", {
			name: t("agents.chat.allowAlways"),
		});
		fireEvent.click(always);
		expect(onAnswer).not.toHaveBeenCalled();
		letItStand();
		fireEvent.click(always);
		expect(onAnswer).toHaveBeenLastCalledWith({ decision: "allow_always" });
	});

	it("holds the card again when why it asks comes, as that moves the answers", () => {
		const onAnswer = vi.fn();
		const card = (decisionReason?: string) => (
			<AgentPendingRequestCard
				pending={pending("permission", {
					presentation: {
						title: "Allow Bash?",
						description: "npm run build",
						...(decisionReason ? { decisionReason } : {}),
					},
					toolName: "Bash",
				})}
				busy={false}
				onAnswer={onAnswer}
				permissionDecisions={["allow", "deny"]}
			/>
		);
		const view = render(card());
		letItStand();
		view.rerender(card("Rule Bash from user settings says to ask."));
		const allow = screen.getByRole("button", { name: t("agents.chat.allow") });
		fireEvent.click(allow);
		expect(onAnswer).not.toHaveBeenCalled();
		letItStand();
		fireEvent.click(allow);
		expect(onAnswer).toHaveBeenLastCalledWith({ decision: "allow" });
	});

	it("is not offered without the rule, nor while the request is answered elsewhere", () => {
		for (const props of [
			{ alwaysRule: undefined },
			{ alwaysRule: "Bash(npm run *)", answersElsewhere: true },
		]) {
			render(
				<AgentPendingRequestCard
					pending={asked}
					busy={false}
					onAnswer={vi.fn()}
					permissionDecisions={decisions}
					{...props}
				/>,
			);
			letItStand();
			expect(
				screen.queryByRole("button", { name: t("agents.chat.allowAlways") }),
			).toBeNull();
			expect(screen.queryByText("Bash(npm run *)")).toBeNull();
			cleanup();
		}
	});
});

describe("answers that do not fit on one row", () => {
	afterEach(() => {
		cleanup();
		vi.restoreAllMocks();
		vi.unstubAllGlobals();
	});

	it("stand in one full-width column with the main answer on top, and go back to a row once they fit", () => {
		const resized: (() => void)[] = [];
		vi.stubGlobal(
			"ResizeObserver",
			class {
				constructor(measure: () => void) {
					resized.push(measure);
				}
				observe() {}
				disconnect() {}
			},
		);
		const [deny, always, once] = [
			t("agents.chat.deny"),
			t("agents.chat.allowAlways"),
			t("agents.chat.allow"),
		];
		// Each answer's width, and the row it stands on.
		const laidOut = new Map([
			[deny, { width: 60, row: 0 }],
			[always, { width: 100, row: 0 }],
			[once, { width: 90, row: 1 }],
		]);
		let cardWidth = 200;
		const measured = (element: HTMLElement) =>
			laidOut.get(element.textContent ?? "");
		vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(
			function (this: HTMLElement) {
				return measured(this)?.width ?? 0;
			},
		);
		vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(
			function (this: HTMLElement) {
				return (measured(this)?.row ?? 0) * 40;
			},
		);
		vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(
			() => cardWidth,
		);
		render(
			<AgentPendingRequestCard
				pending={pending("permission", {
					presentation: { title: "Allow Bash?", description: "npm run build" },
					toolName: "Bash",
				})}
				busy={false}
				onAnswer={vi.fn()}
				permissionDecisions={["allow", "deny", "allow_always"]}
				alwaysRule="Bash(npm run *)"
			/>,
		);
		const answers = () =>
			screen
				.getAllByRole("button")
				.map((button) => button.textContent)
				.filter((name) => name && laidOut.has(name));
		expect(answers()).toEqual([once, always, deny]);
		const column = screen.getByRole("button", { name: once }).parentElement;
		expect(column?.className).toContain("flex-col");

		// Wide enough for all three side by side.
		cardWidth = 300;
		laidOut.set(once, { width: 90, row: 0 });
		act(() => {
			for (const measure of resized) measure();
		});
		expect(answers()).toEqual([deny, always, once]);
		const row = screen.getByRole("button", { name: once }).parentElement;
		expect(row?.className).not.toContain("flex-col");
	});
});

describe("plan approval", () => {
	afterEach(() => cleanup());

	it("shows a plan-mode exit as a plan to approve, not a generic tool permission", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={pending("permission", {
					toolName: "ExitPlanMode",
					input: {
						plan: "## Steps\n\n1. Add the parser\n2. Wire the card",
						planFilePath: "/workspace/.claude/plans/plan.md",
					},
					presentation: { title: null, displayName: null },
				})}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();
		expect(
			screen.getByRole("heading", { name: t("agents.chat.planApprovalTitle") }),
		).toBeTruthy();
		expect(screen.getByText("Add the parser")).toBeTruthy();
		expect(screen.getByText("/workspace/.claude/plans/plan.md")).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.chat.allow") }),
		).toBeNull();

		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.planKeepPlanning") }),
		);
		expect(onAnswer).toHaveBeenLastCalledWith({ decision: "deny" });
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.planApprove") }),
		);
		expect(onAnswer).toHaveBeenLastCalledWith({ decision: "allow" });
	});

	it("shows a question answered elsewhere without a way to answer it here", () => {
		const checks = {
			header: "Checks",
			question: "Which checks should run?",
			options: [{ label: "Lint", description: "Style and static checks" }, { label: "Tests" }],
			multiSelect: true,
			allowOther: true,
		};
		const database = questionPayload().input.questions[0];
		const onAnswer = vi.fn();
		const view = render(
			<AgentPendingRequestCard
				pending={pending("question", {
					input: { questions: [{ ...database, allowOther: true }, checks] },
				})}
				busy={false}
				onAnswer={onAnswer}
				answersElsewhere
				notice={<p>Answer it in the terminal.</p>}
			/>,
		);
		for (const shown of [
			"Database",
			"Which database should we use?",
			"SQLite",
			"Use the local database",
			"Postgres",
			"Checks",
			"Which checks should run?",
			"Lint",
			"Style and static checks",
			"Tests",
			t("agents.chat.questionSelectAny"),
			"Answer it in the terminal.",
		]) {
			expect(screen.getByText(shown)).toBeTruthy();
		}
		// Each question offers the person's own words, as the terminal does,
		// and every option has the number that picks it there.
		expect(screen.getAllByText(t("agents.chat.questionOtherOption"))).toHaveLength(2);
		expect(
			screen.getAllByRole("list").map((list) =>
				Array.from(list.children, (item) => item.textContent),
			),
		).toEqual([
			["1.SQLiteUse the local database", "2.PostgresUse the server database", `3.${t("agents.chat.questionOtherOption")}`],
			["1.LintStyle and static checks", "2.Tests", `3.${t("agents.chat.questionOtherOption")}`],
		]);
		// Only the one that takes several answers says so.
		expect(screen.getAllByText(t("agents.chat.questionSelectAny"))).toHaveLength(1);
		expect(screen.getAllByRole("heading", { level: 4 }).map((h) => h.textContent)).toEqual([
			"DatabaseWhich database should we use?",
			"ChecksWhich checks should run?",
		]);
		expect(view.container.querySelector("input, textarea, button")).toBeNull();
		// The keyboard reaches what scrolls past the card's height.
		const region = screen.getByRole("group");
		expect(region.tabIndex).toBe(0);
		expect(region.getAttribute("aria-labelledby")).toBe(
			screen.getByRole("heading", { level: 3 }).id,
		);
		// It says all the payload says, so there are no details to open.
		expect(screen.queryByText(t("agents.chat.requestDetails"))).toBeNull();
		expect(onAnswer).not.toHaveBeenCalled();
	});

	it("shows a permission answered elsewhere without its answers", () => {
		render(
			<AgentPendingRequestCard
				pending={pending("permission", { toolName: "Bash", input: { command: "pwd" } })}
				busy={false}
				onAnswer={vi.fn()}
				answersElsewhere
			/>,
		);
		expect(screen.queryByRole("button", { name: t("agents.chat.allow") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("agents.chat.deny") })).toBeNull();
	});
});

describe("a connector to reconnect", () => {
	const URL = "https://chatgpt.com/apps/github/connector_1";
	const reconnect = (url = URL) =>
		pending("question", {
			presentation: {
				description:
					"Reconnect GitHub on ChatGPT to restore access for this request.",
			},
			providerRequest: { id: 1, method: "mcpServer/elicitation/request" },
			reconnect: { connector: "GitHub", url },
		});
	const button = (key: string) => screen.getByRole("button", { name: t(key) });
	beforeEach(() => vi.mocked(openExternalUrl).mockClear());
	afterEach(() => {
		cleanup();
		vi.useRealTimers();
	});

	it("names the connector, why it is needed and where its page is", () => {
		render(
			<AgentPendingRequestCard
				pending={reconnect()}
				busy={false}
				onAnswer={vi.fn()}
			/>,
		);
		expect(screen.getByRole("heading", { level: 3 }).textContent).toBe(
			t("agents.chat.reconnect.title", { connector: "GitHub" }),
		);
		expect(
			screen.getByText(
				"Reconnect GitHub on ChatGPT to restore access for this request.",
			),
		).toBeTruthy();
		expect(
			screen.getByText(t("agents.chat.reconnect.opens", { host: "chatgpt.com" })),
		).toBeTruthy();
		expect(openExternalUrl).not.toHaveBeenCalled();
	});

	it("opens the page only when pressed, and answers only once the person says so", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={reconnect()}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		// A press meant for what stood there before opens nothing.
		fireEvent.click(button("agents.chat.reconnect.open"));
		expect(openExternalUrl).not.toHaveBeenCalled();

		letItStand();
		fireEvent.click(button("agents.chat.reconnect.open"));
		expect(openExternalUrl).toHaveBeenCalledExactlyOnceWith(URL);
		// Codex tries the tool again at once, so opening the page says nothing.
		expect(onAnswer).not.toHaveBeenCalled();

		fireEvent.click(button("agents.chat.reconnect.done"));
		expect(onAnswer).toHaveBeenCalledExactlyOnceWith({ decision: "allow" });
		expect(openExternalUrl).toHaveBeenCalledTimes(1);
	});

	it("can be declined", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={reconnect()}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();
		fireEvent.click(button("agents.chat.reconnect.decline"));
		expect(onAnswer).toHaveBeenCalledExactlyOnceWith({ decision: "deny" });
		expect(openExternalUrl).not.toHaveBeenCalled();
	});

	it("does nothing while an answer is on its way", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={reconnect()}
				busy
				onAnswer={onAnswer}
			/>,
		);
		letItStand();
		for (const key of ["open", "done", "decline"]) {
			fireEvent.click(button(`agents.chat.reconnect.${key}`));
		}
		expect(onAnswer).not.toHaveBeenCalled();
		expect(openExternalUrl).not.toHaveBeenCalled();
	});

	it("offers no page it would not open, only a way to decline", () => {
		const onAnswer = vi.fn();
		render(
			<AgentPendingRequestCard
				pending={reconnect("http://chatgpt.com/apps")}
				busy={false}
				onAnswer={onAnswer}
			/>,
		);
		letItStand();
		expect(
			screen.queryByRole("button", { name: t("agents.chat.reconnect.open") }),
		).toBeNull();
		fireEvent.click(button("agents.chat.declineQuestion"));
		expect(onAnswer).toHaveBeenCalledExactlyOnceWith({ decision: "deny" });
	});
});
