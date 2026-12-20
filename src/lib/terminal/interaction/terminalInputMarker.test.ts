// @vitest-environment jsdom

import { describe, expect, it } from "vitest";
import {
	isTerminalInput,
	TERMINAL_INPUT_ATTRIBUTE,
	terminalInputMarker,
} from "./terminalInputMarker";

describe("terminal input marker", () => {
	it("tells a terminal's input from an ordinary text field", () => {
		const terminal = document.createElement("textarea");
		terminal.setAttribute(TERMINAL_INPUT_ATTRIBUTE, "");
		const chatBox = document.createElement("textarea");
		chatBox.setAttribute("aria-label", "Message");

		expect(isTerminalInput(terminal)).toBe(true);
		expect(isTerminalInput(chatBox)).toBe(false);
		expect(isTerminalInput(null)).toBe(false);
		expect(isTerminalInput(window)).toBe(false);
	});

	it("gives React the same attribute as the DOM check", () => {
		expect(terminalInputMarker).toEqual({ [TERMINAL_INPUT_ATTRIBUTE]: "" });
	});
});
