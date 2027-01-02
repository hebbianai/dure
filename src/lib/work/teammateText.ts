import { sentences, t } from "@/lib/i18n";
import { privateDetail } from "@/lib/platform/errorIncident";
import { escapeCodePoint, isUnsafeDisplayCharacter } from "@/lib/ui/visibleText";
import type { PrivateFindingNotice } from "@/lib/work/cloudPlace";

/** Keep line breaks, and spell out controls and direction changes. The owner
 * sends the very same plain text that they read. */
export function visibleTeammateText(text: string): string {
	return Array.from(text.replace(/\r\n?/g, "\n"), (character) => {
		if (character === "\n") return character;
		if (character !== " " && /\p{Zs}/u.test(character)) return " ";
		return isUnsafeDisplayCharacter(character) || /[\p{Cs}\p{Default_Ignorable_Code_Point}]/u.test(character)
			? escapeCodePoint(character)
			: character;
	}).join("");
}

export function teammateName(name: string): string {
	return visibleTeammateText(name).replace(/\n/g, " ");
}

/** All words from the guest, including their name, stay inside the quote. */
export function teammateQuote(teammate: string, question: string): string {
	const name = Array.from(teammateName(teammate)).slice(0, 40).join("");
	const from = t("work.teammate.from", { name });
	return `${from}\n${visibleTeammateText(question)}`.replace(/^/gm, "> ");
}

export function teammateQuestion(teammate: string, question: string): string {
	return `${t("work.teammate.prompt")}\n\n${teammateQuote(teammate, question)}`;
}

/** Keep the local hint on older backends and for details like a password
 * written in prose or a path outside a home folder. Show a kind once per line. */
export function answerWarning(
	answer: string, findings: readonly PrivateFindingNotice[] = [], rulesUnread = false,
): string | undefined {
	const lines = answer.split("\n");
	const warnings = new Map<string, string>();
	for (const { kind, line, text } of findings) {
		if (line <= lines.length) warnings.set(`${kind}:${line}`, text);
	}
	for (const [index, text] of lines.entries()) {
		const line = index + 1;
		const detail = privateDetail(text.replace(/[`*“‘]/g, " "));
		if (detail === "credential" || /-----BEGIN [\w ]*PRIVATE KEY-----|\b(?:api[ _-]?key|password|passphrase|secret|token)\s*(?:is\s+|[:=]\s*)\S/i.test(text)) {
			warnings.set(`key:${line}`, t("work.teammate.credential", { line }));
		}
		if (detail === "path" || /~\/\S+|\b[A-Z]:\/\S+/i.test(text)) {
			warnings.set(`home_path:${line}`, t("work.teammate.path", { line }));
		}
	}
	if (rulesUnread) warnings.set("rules", t("work.teammate.rulesUnread"));
	return warnings.size ? sentences([...warnings.values()]) : undefined;
}
