// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { AgentActivityGlyph } from "./AgentActivityGlyph";

const slotOf = (container: HTMLElement) =>
	container.firstElementChild as HTMLElement;

describe("AgentActivityGlyph", () => {
	afterEach(cleanup);

	it("keeps the logo while working and wears the green breathing badge", () => {
		const { container } = render(
			<AgentActivityGlyph provider="claude" activity="working" />,
		);
		const slot = slotOf(container);
		expect(slot.querySelector(".dure-loader")).toBeNull();
		expect(slot.querySelector("svg")).toBeTruthy();
		const badge = slot.querySelector('[role="img"]') as HTMLElement;
		expect(badge.dataset.agentTone).toBe("live");
		expect(badge.dataset.agentMotion).toBe("breathe");
	});

	it("shows the loader in place of the logo while Dure opens the session", () => {
		const { container } = render(
			<AgentActivityGlyph provider="claude" loading />,
		);
		const slot = slotOf(container);
		expect(slot.querySelector(".dure-loader")).toBeTruthy();
		expect(slot.querySelector("svg")).toBeNull();
		expect(slot.querySelector('[role="img"]')).toBeNull();
	});

	it("shows the provider logo with the state as a corner badge otherwise", () => {
		const { container } = render(
			<AgentActivityGlyph provider="claude" activity="blocked" unread />,
		);
		const slot = slotOf(container);
		expect(slot.querySelector("svg")).toBeTruthy();
		expect(slot.querySelector(".dure-loader")).toBeNull();
		const badge = slot.querySelector('[role="img"]') as HTMLElement;
		expect(badge.dataset.agentTone).toBe("attention");
		expect(badge.className).toContain("ring-ring/50");
		expect(badge.className).toContain("absolute");
	});

	it("gives an agent whose provider isn't known the agent's mark with its state, not a terminal's", () => {
		const { container } = render(<AgentActivityGlyph agent activity="input" />);
		const slot = slotOf(container);
		expect(slot.querySelector("svg.lucide-bot")).toBeTruthy();
		expect(slot.querySelector(".terminal-glyph")).toBeNull();
		expect((slot.querySelector('[role="img"]') as HTMLElement).dataset.agentTone).toBe("attention");
		// A plain terminal keeps its own.
		cleanup();
		expect(slotOf(render(<AgentActivityGlyph />).container).querySelector(".terminal-glyph")).toBeTruthy();
	});

	it("draws no badge for the waiting state", () => {
		const { container } = render(
			<AgentActivityGlyph provider="claude" activity="waiting" unread />,
		);
		const slot = slotOf(container);
		expect(slot.querySelector("svg")).toBeTruthy();
		expect(slot.querySelector('[role="img"]')).toBeNull();
	});

	it("keeps the exited hollow dot so a dead session is not read as idle", () => {
		const { container } = render(
			<AgentActivityGlyph provider="codex" activity="exited" />,
		);
		const badge = slotOf(container).querySelector(
			'[role="img"]',
		) as HTMLElement;
		expect(badge.dataset.agentFill).toBe("hollow");
	});

	it("draws a terminal glyph without a provider and no badge when idle", () => {
		const { container } = render(<AgentActivityGlyph />);
		const slot = slotOf(container);
		// The terminal mark (ProviderLogo TerminalGlyph) carries a terminal-glyph class.
		expect(slot.querySelector("svg")?.getAttribute("class")).toMatch(
			/terminal/,
		);
		expect(slot.querySelector('[role="img"]')).toBeNull();
		expect(slot.querySelector(".dure-loader")).toBeNull();
	});
});
