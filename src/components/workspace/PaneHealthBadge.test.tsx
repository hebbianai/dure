// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import { PaneHealthBadge } from "@/components/workspace/PaneHealthBadge";
import { setLang } from "@/lib/i18n";
import { hoverHint } from "@/test/tooltip";

beforeEach(() => setLang("en"));
afterEach(cleanup);

it.each([
	["recovering", "Recovering", false],
	["connectionError", "Connection error", true],
	["notResponding", "Not responding", true],
] as const)(
	"says %s in its text and the state first in its tooltip, so a header that shows only the glyph still says it",
	async (chip, word, warns) => {
		render(
			<PaneHealthBadge
				chip={chip}
				detail={{
					says: "This is what happened.",
					groups: [
						{ facts: [{ id: "reason", label: "Reason: it broke" }] },
						{
							facts: [
								{ id: "session", label: "Session name: web-dev" },
								{ id: "details", label: "Details: it_broke", code: true },
							],
						},
					],
				}}
			/>,
		);

		const text = screen.getByText(word);
		// Hidden from sight in a narrow header, never from a screen reader.
		expect(text.className).toBe("@max-[460px]/pane-chrome:sr-only");
		// A failure warns; what passes by itself only turns.
		expect(
			text.previousElementSibling?.classList.contains("text-status-error"),
		).toBe(warns);
		await hoverHint(text);
		const bubble = document.querySelector("[data-slot='tooltip-content']");
		// The facts stand in the tooltip's quiet part, under the sentence.
		const description = bubble?.querySelector(
			"[data-slot='tooltip-description']",
		);
		expect(
			bubble?.querySelector("[data-slot='tooltip-label']")?.textContent,
		).toBe("This is what happened.");
		expect(
			[...(description?.querySelectorAll("[data-slot='hover-fact']") ?? [])].map(
				(fact) => [...fact.children].map((part) => part.textContent),
			),
		).toEqual([["Reason: it broke"], ["Session name: web-dev"], ["Details: it_broke"]]);
	},
);
