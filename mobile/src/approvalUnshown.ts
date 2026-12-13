/**
 * The line of an approval card that does not show its whole request: what is
 * missing, and the way to it. A card that takes Allow once says so on the way
 * to its answers, and a press on the line opens the agent's terminal, where
 * the whole request is. Home's card and the chat's draw the same line, so a
 * request reads the same in both places.
 */

import {
	type AgentApprovalRequest,
	approvalUnshown,
} from "@/lib/agents/approvalRequest";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import "./approvalUnshown.css";

/**
 * The line for the card of `request`, which heads the card's actions, or
 * nothing when the card shows the whole request or only leads to the
 * terminal. Opening the terminal answers nothing, so the line takes a press
 * at once, while the answers under it are still held.
 */
export function approvalUnshownLine(
	request: AgentApprovalRequest,
	openTerminal: () => void,
): HTMLButtonElement | undefined {
	const unshown = approvalUnshown(request);
	if (!unshown) return undefined;
	const line = element("button", "approval-unshown");
	line.type = "button";
	line.append(
		element(
			"span",
			"approval-unshown__text",
			t(`chat.approval.unshown.${unshown}`),
		),
		glyph(iconChevronRight, 12, "approval-unshown__chevron"),
	);
	line.addEventListener("click", () => openTerminal());
	return line;
}
