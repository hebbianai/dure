import { t } from "@/lib/i18n";
import { privateDetail } from "@/lib/platform/errorIncident";
import { escapeCodePoint, isUnsafeDisplayCharacter } from "@/lib/ui/visibleText";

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

/** A hint for the person reading the answer, never a claim that it is safe.
 * Also check credentials written as prose and paths wrapped in inline code. */
export function answerWarning(answer: string): string | undefined {
	for (const [index, text] of answer.split("\n").entries()) {
		const line = index + 1;
		const detail = privateDetail(text.replace(/[`*“‘]/g, " "));
		if (detail === "credential" || /-----BEGIN [\w ]*PRIVATE KEY-----|\b(?:api[ _-]?key|password|passphrase|secret|token)\s*(?:is\s+|[:=]\s*)\S/i.test(text))
			return t("work.teammate.credential", { line });
		if (detail === "path" || /~\/\S+|\b[A-Z]:\/\S+/i.test(text))
			return t("work.teammate.path", { line });
	}
	return undefined;
}
