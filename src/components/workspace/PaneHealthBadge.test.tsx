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
	"says %s in its text and first in its tooltip, so a header that shows only the glyph still says it",
	async (chip, word, warns) => {
		render(<PaneHealthBadge chip={chip} detail="web-dev · Hmux state" />);

		const text = screen.getByText(word);
		// Hidden from sight in a narrow header, never from a screen reader.
		expect(text.className).toBe("@max-[460px]/pane-chrome:sr-only");
		// A failure warns; what passes by itself only turns.
		expect(
			text.previousElementSibling?.classList.contains("text-status-error"),
		).toBe(warns);
		expect(await hoverHint(text)).toBe(`${word} · web-dev · Hmux state`);
	},
);
