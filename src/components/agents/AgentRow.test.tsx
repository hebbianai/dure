// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentRow, agentRecoveryText } from "@/components/agents/AgentRow";
import { activityLabel } from "@/components/agents/StatusBits";
import { agentRowModel } from "@/lib/agents/agentRowModel";
import { t } from "@/lib/i18n";

afterEach(cleanup);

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
			const button = screen.getByRole("button");
			expect(button.getAttribute("data-variant")).toBe(variant);
			expect(button.textContent).toContain("coordinator › lead");
			expect(button.textContent).toContain("Fix the build");
			expect(button.textContent).toContain(
				[activityLabel("blocked"), "repo", "Review"].join(" · "),
			);
			expect(button.textContent).toContain(
				[
					t("agents.row.manages", { n: 4 }),
					t("agents.row.managedNeedYou", { n: 1 }),
					t("agents.row.managedWorking", { n: 2 }),
				].join(" · "),
			);
			expect(button.textContent).toContain(t("agents.row.approval", { tool: "Bash" }));
			cleanup();
		}
	});

	it("fits on one line inside another agent's conversation", () => {
		render(<AgentRow row={row} variant="line" />);
		const button = screen.getByRole("button");
		expect(button.getAttribute("data-variant")).toBe("line");
		expect(button.textContent).toContain("coordinator › lead ›");
		expect(button.textContent).toContain("Fix the build");
		expect(button.textContent).toContain(
			[
				activityLabel("blocked"),
				"repo",
				"Review",
				t("agents.row.manages", { n: 4 }),
				t("agents.row.managedNeedYou", { n: 1 }),
				t("agents.row.managedWorking", { n: 2 }),
			].join(" · "),
		);
		expect(button.textContent).not.toContain(t("agents.row.approval", { tool: "Bash" }));
	});

	it("says the state in words on a card that nothing lists for attention", () => {
		const working = agentRowModel({
			agentId: "a",
			title: "Plain",
			state: "working",
			projectName: "repo",
		});
		render(<AgentRow row={working} variant="card" />);
		expect(screen.getByRole("button").textContent).toContain(
			[activityLabel("working"), "repo"].join(" · "),
		);
		cleanup();
		// A list or line row leaves the state to its dot.
		render(<AgentRow row={working} variant="list" />);
		expect(screen.getByRole("button").textContent).not.toContain(
			activityLabel("working"),
		);
	});

	it("adds nothing for facts it lacks", () => {
		render(<AgentRow row={agentRowModel({ agentId: "a", title: "Plain" })} />);
		expect(screen.getByRole("button").textContent).toBe("Plain");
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
		const text = screen.getByRole("button").textContent ?? "";
		expect(text).toContain(
			[agentRecoveryText({ continuesAtMs: atMs }), "repo"].join(" · "),
		);
		// It replaces the bare state a card would otherwise say.
		expect(text).not.toContain(activityLabel("error"));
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
			const text = screen.getByRole("button").textContent ?? "";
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
		const text = screen.getByRole("button").textContent ?? "";
		expect(text).toContain(activityLabel("signedOut"));
		expect(text).not.toContain(t("agents.row.switchingAccount"));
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
		expect(screen.getByRole("button").textContent).toContain(
			t("agents.row.signInExit"),
		);
	});

	it("leaves selecting to the caller", () => {
		const onSelect = vi.fn();
		render(<AgentRow row={row} onSelect={onSelect} />);
		fireEvent.click(screen.getByRole("button"));
		expect(onSelect).toHaveBeenCalledWith("worker");
	});
});
