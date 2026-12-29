// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentRow, agentRecoveryText } from "@/components/agents/AgentRow";
import { activityLabel } from "@/components/agents/StatusBits";
import { agentRowModel } from "@/lib/agents/agentRowModel";
import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { takeHeldDraftReview } from "@/lib/workspace/pane/paneHeldDraft";

afterEach(cleanup);

/** The one row rendered: a button when it can be selected, a plain box
 * otherwise. */
function agentRow(): HTMLElement {
	const element = document.querySelector<HTMLElement>('[data-slot="agent-row"]');
	if (!element) throw new Error("no agent row rendered");
	return element;
}

const row = agentRowModel({
	agentId: "worker",
	title: "Fix the build",
	state: "blocked",
	needsPerson: { reason: "approval" },
	projectName: "repo",
	spaceName: "Review",
	path: ["coordinator", "lead"],
	managed: { count: 4, needsPerson: 1, working: 2 },
	approval: { toolName: "Bash" },
});

describe("AgentRow", () => {
	it("reads the same in every variant: status, place, path, team and activity", () => {
		for (const variant of ["list", "compact", "card"] as const) {
			render(<AgentRow row={row} variant={variant} />);
			const element = agentRow();
			expect(element.getAttribute("data-variant")).toBe(variant);
			expect(element.textContent).toContain("coordinator › lead");
			expect(element.textContent).toContain("Fix the build");
			expect(element.textContent).toContain(
				[activityLabel("blocked"), "repo", "Review"].join(" · "),
			);
			expect(element.textContent).toContain(
				[
					t("agents.row.manages", { n: 4 }),
					t("agents.row.managedNeedYou.one"),
					t("agents.row.managedWorking", { n: 2 }),
				].join(" · "),
			);
			expect(element.textContent).toContain(t("agents.row.approval", { tool: "Bash" }));
			cleanup();
		}
	});

	it("says what a pending question asks, and how many more, never cut with it", () => {
		const asks = t("agents.row.asks", { question: "Which database?" });
		for (const [questions, count] of [
			[["Which database?"], undefined],
			[["Which database?", "Which checks?"], t("agents.row.asksMore", { n: 1 })],
		] as const) {
			render(
				<AgentRow
					row={agentRowModel({
						agentId: "worker",
						title: "Plan the service",
						state: "input",
						needsPerson: { reason: "input" },
						questions,
					})}
					variant="compact"
				/>,
			);
			const question = screen.getByText(asks);
			expect(question.className).toContain("line-clamp-1");
			// The count stands beside the clamped text, so a long question is
			// cut before it.
			expect(question.nextElementSibling?.textContent).toBe(count);
			cleanup();
		}
	});

	it("fits on one line inside another agent's conversation", () => {
		render(<AgentRow row={row} variant="line" />);
		const element = agentRow();
		expect(element.getAttribute("data-variant")).toBe("line");
		expect(element.textContent).toContain("coordinator › lead ›");
		expect(element.textContent).toContain("Fix the build");
		expect(element.textContent).toContain(
			[
				activityLabel("blocked"),
				"repo",
				"Review",
				t("agents.row.manages", { n: 4 }),
				t("agents.row.managedNeedYou.one"),
				t("agents.row.managedWorking", { n: 2 }),
			].join(" · "),
		);
		expect(element.textContent).not.toContain(t("agents.row.approval", { tool: "Bash" }));
	});

	it("says the state in words on a card that nothing lists for attention", () => {
		const working = agentRowModel({
			agentId: "a",
			title: "Plain",
			state: "working",
			projectName: "repo",
		});
		render(<AgentRow row={working} variant="card" />);
		expect(agentRow().textContent).toContain(
			[activityLabel("working"), "repo"].join(" · "),
		);
		cleanup();
		// A list or line row leaves the state to its dot.
		render(<AgentRow row={working} variant="list" />);
		expect(agentRow().textContent).not.toContain(
			activityLabel("working"),
		);
	});

	it("says what Claude asks once, whole on a card however narrow", () => {
		const asking = agentRowModel({
			agentId: "agent-1",
			title: "Fix the build",
			state: "input",
			needsPerson: { reason: "input" },
			hostWait: { reason: "first_run_prompt" },
			prompt: "Fix the checkout test",
		});
		const line = () => screen.getByText(t("agents.row.terminalWait.codeMode"));
		render(<AgentRow row={asking} variant="card" />);
		expect(line().className).not.toContain("line-clamp");
		cleanup();
		render(<AgentRow row={asking} />);
		expect(line().className).toContain("line-clamp-2");
	});

	it("keeps a card's controls beside its first line only", () => {
		render(
			<AgentRow
				row={row}
				variant="card"
				actions={<button type="button">Close</button>}
			/>,
		);
		const card = agentRow();
		const controls = screen.getByRole("button", { name: "Close" });
		// A row can be a button, and a button cannot hold buttons: the card's
		// frame holds both, the controls in its top-trailing corner.
		expect(card.contains(controls)).toBe(false);
		expect(controls.parentElement?.className).toContain("absolute");
		expect(controls.parentElement?.parentElement).toBe(card.parentElement);
		// Only the first line keeps clear of them, by their width held on the
		// frame from the moment they mount; the lines below run the card's
		// full width.
		const lines = card.lastElementChild as HTMLElement;
		expect(lines.className).toContain(
			"[&>:first-child]:pe-[var(--agent-card-clearance,0px)]",
		);
		expect(lines.firstElementChild?.textContent).toBe("coordinator › lead");
		const frame = card.parentElement as HTMLElement;
		expect(frame.style.getPropertyValue("--agent-card-clearance")).toBe(
			"calc(0px + 0.25rem)",
		);
		cleanup();
		// A card without controls reserves nothing.
		render(<AgentRow row={row} variant="card" />);
		expect(
			(agentRow().parentElement as HTMLElement).style.getPropertyValue(
				"--agent-card-clearance",
			),
		).toBe("");
	});

	it("puts a managing row's chevron in its leading column, on the line that says what it manages", () => {
		const onOpenChange = vi.fn();
		const { rerender } = render(
			<AgentRow
				row={row}
				onSelect={() => {}}
				managedFold={{ open: false, onOpenChange }}
			/>,
		);
		const toggle = screen.getByRole("button", {
			name: t("agents.row.showManaged.other", { n: 4, name: "Fix the build" }),
		});
		// A row is a button, and a button cannot hold buttons: they stand side
		// by side in one frame.
		expect(agentRow().contains(toggle)).toBe(false);
		expect(toggle.parentElement).toBe(agentRow().parentElement);
		expect(toggle.getAttribute("aria-expanded")).toBe("false");
		// The path, title and meta lines stand above the managed line.
		expect(toggle.style.top).toBe("3.5rem");
		// That place is computed from the row's own metrics: 6px above the
		// lines, lines 16px tall, one line each above the managed one, 2px
		// between. Change them and the place must change with them.
		expect(agentRow().className).toContain("py-1.5");
		const lines = agentRow().lastElementChild as HTMLElement;
		expect(lines.className).toContain("gap-0.5");
		const managedLine = Array.from(lines.children).find((line) =>
			line.textContent?.startsWith(t("agents.row.manages", { n: 4 })),
		);
		const above = Array.from(lines.children).slice(
			0,
			Array.from(lines.children).indexOf(managedLine as Element),
		);
		expect(above).toHaveLength(3);
		for (const line of [...above, managedLine as Element]) {
			// One 16px line: a truncated text line, or the title's line, which is
			// as tall as its title.
			const text = line.className.includes("truncate")
				? line
				: (line.firstElementChild as Element);
			expect(text.className).toMatch(/\bleading-4\b/);
			expect(text.className).toMatch(/\btruncate\b/);
		}
		fireEvent.click(toggle);
		expect(onOpenChange).toHaveBeenLastCalledWith(true);
		fireEvent.keyDown(toggle, { key: "ArrowRight" });
		expect(onOpenChange).toHaveBeenLastCalledWith(true);
		onOpenChange.mockClear();
		// Left on a closed one has nothing to close.
		fireEvent.keyDown(toggle, { key: "ArrowLeft" });
		expect(onOpenChange).not.toHaveBeenCalled();

		const one = agentRowModel({
			agentId: "lead",
			title: "Lead",
			managed: { count: 1, needsPerson: 0, working: 0 },
		});
		rerender(
			<AgentRow row={one} onSelect={() => {}} managedFold={{ open: true, onOpenChange }} />,
		);
		const open = screen.getByRole("button", {
			name: t("agents.row.hideManaged.one", { n: 1, name: "Lead" }),
		});
		expect(open.getAttribute("aria-expanded")).toBe("true");
		// Only the title stands above it.
		expect(open.style.top).toBe("1.25rem");
		fireEvent.keyDown(open, { key: "ArrowLeft" });
		expect(onOpenChange).toHaveBeenLastCalledWith(false);

		// A row that manages none draws no chevron, whatever it is given.
		rerender(
			<AgentRow
				row={agentRowModel({ agentId: "solo", title: "Solo" })}
				onSelect={() => {}}
				managedFold={{ open: false, onOpenChange }}
			/>,
		);
		expect(
			document.querySelector('[data-slot="agent-row-managed-toggle"]'),
		).toBeNull();
	});

	it("adds nothing for facts it lacks", () => {
		render(<AgentRow row={agentRowModel({ agentId: "a", title: "Plain" })} />);
		expect(agentRow().textContent).toBe("Plain");
	});

	it("says when an agent its backend continues after the limit resets goes on", () => {
		const atMs = Date.now() + 60 * 60_000;
		render(
			<AgentRow
				row={agentRowModel({
					agentId: "a",
					title: "Overnight",
					state: "error",
					continuesAtMs: atMs,
					projectName: "repo",
				})}
				variant="card"
			/>,
		);
		const text = agentRow().textContent ?? "";
		expect(text).toContain(
			[agentRecoveryText({ continuesAtMs: atMs }), "repo"].join(" · "),
		);
		// It replaces the bare state a card would otherwise say, and its dot
		// reads as waiting rather than error while recovery continues it.
		expect(text).not.toContain(activityLabel("error"));
		expect(text).not.toContain(t("agents.chat.lifecycle.turn_failed"));
		const dot = agentRow().querySelector(".agent-status-dot");
		expect(dot?.getAttribute("data-agent-tone")).toBe("rest");
	});

	it("says a limit stopped an agent nothing continues, and when it resets", () => {
		const atMs = Date.now() + 60 * 60_000;
		const time = clockTimeLabel(atMs, currentLang());
		expect(agentRecoveryText({ limitResetsAtMs: atMs })).toBe(
			t("agents.row.limitReached", { time }),
		);
		expect(t("agents.row.limitReached", { time })).toContain(time);
		for (const variant of ["list", "card"] as const) {
			render(
				<AgentRow
					row={agentRowModel({
						agentId: "a",
						title: "Overnight",
						state: "error",
						needsPerson: { reason: "error" },
						limitResetsAtMs: atMs,
						projectName: "repo",
					})}
					variant={variant}
				/>,
			);
			const text = agentRow().textContent ?? "";
			// It says why the row is listed in place of the bare error, the way
			// a wait says when the agent continues.
			expect(text).toContain(
				[t("agents.row.limitReached", { time }), "repo"].join(" · "),
			);
			expect(text).not.toContain(activityLabel("error"));
			expect(text).not.toContain(t("agents.chat.lifecycle.turn_failed"));
			cleanup();
		}
	});

	it("names the account a held agent waits for, and why, after its time", () => {
		const atMs = Date.now() + 60 * 60_000;
		const time = clockTimeLabel(atMs, currentLang());
		expect(
			agentRecoveryText({
				continuesAtMs: atMs,
				heldReason: "other_organization",
				heldAccount: "Work",
			}),
		).toBe(
			t("agents.row.heldOtherOrganization", { account: "Work", time }),
		);
		expect(
			agentRecoveryText({
				continuesAtMs: atMs,
				heldReason: "outside_group",
				heldAccount: "Work",
			}),
		).toBe(t("agents.row.heldOutsideGroup", { account: "Work", time }));
		expect(
			agentRecoveryText({
				continuesAtMs: atMs,
				heldReason: "unlisted",
				heldAccount: "Work",
			}),
		).toBe(t("agents.row.heldUnlisted", { account: "Work", time }));
		// The provider's own login, kept there by a person.
		expect(
			agentRecoveryText({ continuesAtMs: atMs, heldReason: "pinned" }),
		).toBe(
			t("agents.row.heldPinned", { account: t("common.default"), time }),
		);
		// No other account of this project has room (#4643).
		expect(
			agentRecoveryText({ continuesAtMs: atMs, heldReason: "project_accounts" }),
		).toBe(t("agents.row.heldProjectAccounts"));
	});

	it("says why an agent recovery is moving to another account reads connecting", () => {
		const moving = { agentId: "a", title: "API client retries", projectName: "repo" };
		for (const variant of ["list", "card"] as const) {
			render(
				<AgentRow
					row={agentRowModel({ ...moving, state: "connecting", switchingAccount: true })}
					variant={variant}
				/>,
			);
			const text = agentRow().textContent ?? "";
			expect(text).toContain(
				[t("agents.row.switchingAccount"), "repo"].join(" · "),
			);
			expect(text).not.toContain(activityLabel("connecting"));
			cleanup();
		}
		// Once recovery cannot move it, the row says why it needs a person.
		render(
			<AgentRow
				row={agentRowModel({
					...moving,
					state: "signedOut",
					needsPerson: { reason: "sign_in" },
					switchingAccount: true,
				})}
			/>,
		);
		const text = agentRow().textContent ?? "";
		expect(text).toContain(activityLabel("signedOut"));
		expect(text).not.toContain(t("agents.row.switchingAccount"));
	});

	it("shows the attention dot and limit label for a usage-limit stop, and Turn failed for a real failure (#4724)", () => {
		const { container, rerender } = render(
			<AgentRow
				row={agentRowModel({
					agentId: "limited",
					title: "Worker",
					state: "limit",
					needsPerson: { reason: "error" },
				})}
			/>,
		);
		expect(
			container.querySelector(".agent-status-dot")?.getAttribute("data-agent-tone"),
		).toBe("attention");
		expect(agentRow().textContent).toContain(activityLabel("limit"));

		rerender(
			<AgentRow
				row={agentRowModel({
					agentId: "failed",
					title: "Worker",
					state: "error",
					needsPerson: { reason: "error" },
				})}
			/>,
		);
		const failedDot = container.querySelector(".agent-status-dot");
		expect(failedDot?.getAttribute("data-agent-tone")).toBe("danger");
		expect(failedDot?.getAttribute("aria-hidden")).toBe("true");
		expect(failedDot?.getAttribute("aria-label")).toBeNull();
		expect(agentRow().textContent).toContain(
			t("agents.chat.lifecycle.turn_failed"),
		);

		// A card without needsPerson still names the state in words, so its dot
		// stays decorative instead of duplicating a different "Error" tooltip.
		rerender(
			<AgentRow
				variant="card"
				row={agentRowModel({
					agentId: "failed",
					title: "Worker",
					state: "error",
				})}
			/>,
		);
		const cardDot = container.querySelector(".agent-status-dot");
		expect(cardDot?.getAttribute("aria-hidden")).toBe("true");
		expect(cardDot?.getAttribute("aria-label")).toBeNull();
		expect(agentRow().textContent).toContain(
			t("agents.chat.lifecycle.turn_failed"),
		);

		// A plain list row without status words still leaves the state on its dot.
		rerender(
			<AgentRow
				row={agentRowModel({
					agentId: "working",
					title: "Worker",
					state: "working",
				})}
			/>,
		);
		const workingDot = container.querySelector(".agent-status-dot");
		expect(workingDot?.getAttribute("aria-hidden")).toBeNull();
		expect(workingDot?.getAttribute("aria-label")).toBe(activityLabel("working"));

		const resetsAtMs = Date.now() + 3_600_000;
		rerender(
			<AgentRow
				row={agentRowModel({
					agentId: "limited",
					title: "Worker",
					state: "limit",
					needsPerson: { reason: "error" },
					limitResetsAtMs: resetsAtMs,
				})}
			/>,
		);
		expect(
			container.querySelector(".agent-status-dot")?.getAttribute("data-agent-tone"),
		).toBe("attention");
		expect(agentRow().textContent).toContain(
			agentRecoveryText({ limitResetsAtMs: resetsAtMs }),
		);
	});

	it("names an exit by its cause", () => {
		render(
			<AgentRow
				row={agentRowModel({
					agentId: "a",
					title: "Signed out",
					state: "exited",
					needsPerson: { reason: "unexpected_exit", signIn: true },
				})}
			/>,
		);
		expect(agentRow().textContent).toContain(
			t("agents.row.signInExit"),
		);
	});

	it("opens a row for held messages with their popover asked for", () => {
		const held = agentRowModel({
			agentId: "held-worker",
			title: "Fix the build",
			state: "input",
			needsPerson: { reason: "input" },
			hostWait: { reason: "held_prompts", count: 6 },
		});
		const onSelect = vi.fn();
		render(<AgentRow row={held} onSelect={onSelect} />);
		fireEvent.click(screen.getByRole("button"));
		expect(onSelect).toHaveBeenCalledWith("held-worker", expect.anything());
		expect(takeHeldDraftReview("held-worker")).toBe(true);

		cleanup();
		render(<AgentRow row={row} onSelect={onSelect} />);
		fireEvent.click(screen.getByRole("button"));
		expect(takeHeldDraftReview("worker"), "other rows ask for nothing").toBe(false);
	});

	it("is a button only when selecting it does something, and otherwise can hold a name control", () => {
		for (const variant of ["list", "compact", "card", "line"] as const) {
			render(<AgentRow row={row} variant={variant} onSelect={vi.fn()} />);
			expect(agentRow().tagName, variant).toBe("BUTTON");
			cleanup();
			// Nothing happens on a press: no tab stop, no hover.
			render(<AgentRow row={row} variant={variant} />);
			expect(agentRow().tagName, variant).toBe("DIV");
			expect(agentRow().className, variant).not.toContain("hover:");
			expect(screen.queryByRole("button"), variant).toBeNull();
			cleanup();
		}
		render(
			<AgentRow
				row={row}
				variant="card"
				name={<button type="button">Rename me</button>}
			/>,
		);
		const name = screen.getByRole("button", { name: "Rename me" });
		// The control stands where the title's text would, and the title's
		// text is not shown beside it.
		expect(agentRow().contains(name)).toBe(true);
		expect(agentRow().textContent).not.toContain("Fix the build");
		expect(name.parentElement?.className).not.toContain("truncate");
	});

	it("leaves selecting to the caller, with the click's modifiers", () => {
		const onSelect = vi.fn();
		render(<AgentRow row={row} onSelect={onSelect} />);
		fireEvent.click(screen.getByRole("button"), { metaKey: true });
		expect(onSelect).toHaveBeenCalledWith(
			"worker",
			expect.objectContaining({ metaKey: true }),
		);
	});

	it("shows a picked row as picked over the selection", () => {
		const onSelect = vi.fn();
		const { rerender } = render(
			<AgentRow row={row} selected onSelect={onSelect} />,
		);
		const button = screen.getByRole("button");
		expect(button.getAttribute("aria-current")).toBe("true");
		expect(button.hasAttribute("data-picked")).toBe(false);
		rerender(<AgentRow row={row} selected picked="alone" onSelect={onSelect} />);
		expect(button.dataset.picked).toBe("alone");
		expect(button.className).toContain("bg-glass-pane/75");
		expect(button.className).not.toContain("bg-glass-tint-selected");
		// Inside a run of picks it keeps its outer edges only.
		rerender(<AgentRow row={row} selected picked="middle" onSelect={onSelect} />);
		expect(button.classList.contains("rounded-none")).toBe(true);
		expect(button.classList.contains("inset-ring-1")).toBe(false);
	});

	it("leaves an unreported quiet mark unnamed on a card", () => {
		render(
			<AgentRow
				row={agentRowModel({
					agentId: "shell:1",
					title: "app",
					state: "waiting",
					stateUnreported: true,
					projectName: "app",
					spaceName: "Main",
				})}
				variant="card"
			/>,
		);
		const el = agentRow();
		expect(el.textContent).not.toContain(activityLabel("waiting"));
		expect(el.textContent).toContain("app · Main");
		const dot = el.querySelector(".agent-status-dot");
		expect(dot?.getAttribute("data-agent-tone")).toBe("rest");
		expect(dot?.getAttribute("aria-hidden")).toBe("true");
	});
});
