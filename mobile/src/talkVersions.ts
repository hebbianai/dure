/**
 * The versions of what an agent sent (#4573): the newest message stands in
 * the conversation, and the earlier ones are on a quiet line of their own
 * under it, which opens on each one's time, words and files. One the person
 * answered stays in its place, with the way to the newest. Which is which is
 * told in `@/lib/team/messageVersions`, as on the desktop.
 */

import type { EarlierVersions } from "@/lib/team/messageVersions";
import type { TeamMessage } from "@/lib/team/teamModel";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import iconArrowDown from "./assets/icon-arrow-down.svg";
import { foldedRow } from "./chatSummaryRow";
import { element, glyph } from "./dom";
import { currentLanguage, t } from "./i18n";

export interface TalkVersionsOptions {
	readonly computer: string;
	readonly now: () => number;
	/** An earlier version's words and files. */
	readonly draw: (version: TeamMessage) => HTMLElement;
	/** Reads the messages before the first one held, and draws them. Whether any came. */
	readonly showOlder: () => Promise<boolean>;
	readonly goTo: (seq: number) => void;
	/** The person opened or closed one: what they see stays where it is. */
	readonly toggled: () => void;
	/** What a fold says may have changed. */
	readonly changed: () => void;
}

/** What is known of one fold, by the number of its first version. */
interface Fold {
	versions: EarlierVersions;
	/** Older ones may come with the messages not read yet. */
	partial: boolean;
	/** The person has it open. A row drawn again open tells so once more. */
	open?: boolean;
	reading?: boolean;
	/** The last read of them did not go through. */
	failed?: boolean;
}

export interface TalkVersionsRow {
	/** Equal while it draws the same. */
	readonly key: string;
	readonly draw: () => HTMLElement;
}

export function createTalkVersions(options: TalkVersionsOptions) {
	/** The folds the person opened. */
	const opened = new Set<string>();
	const folds = new Map<number, Fold>();
	const nameOf = (first: number) => `versions:${first}`;

	/** Reads back until the first version is there, while the person waits for it. */
	async function fill(first: number, fold: Fold): Promise<void> {
		if (fold.reading || !fold.partial) return;
		fold.reading = true;
		fold.failed = false;
		while (opened.has(nameOf(first)) && fold.partial) {
			if (await options.showOlder()) continue;
			fold.failed = fold.partial;
			break;
		}
		fold.reading = false;
		// Every one was read, and none is folded: the person is taken to the
		// last one that stays in its place.
		if (!fold.partial && fold.versions.messages.length === 0 && opened.delete(nameOf(first)))
			options.goTo(fold.versions.stays ?? first);
		fold.open = opened.has(nameOf(first));
		options.changed();
	}

	function drawFold(first: number, fold: Fold): HTMLElement {
		const { messages } = fold.versions;
		const count = messages.length;
		const label = fold.partial
			? t("talk.versions.some")
			: count === 1 ? t("talk.versions.one") : t("talk.versions", { count });
		const body = messages.map((version) => {
			const one = element("div", "talk__version");
			const time = element("time", "talk__version-time", momentLabelIn(currentLanguage(), version.createdAtMs, options.now()));
			time.dateTime = new Date(version.createdAtMs).toISOString();
			one.append(time, options.draw(version));
			return one;
		});
		if (fold.partial)
			body.unshift(element("p", "talk__version-time", fold.failed ? t("talk.unreachable", { computer: options.computer }) : t("chat.loading")));
		const row = foldedRow({ parts: [element("span", "chat__summary-part", label)], body }, opened, nameOf(first));
		row.classList.add("talk__versions");
		row.addEventListener("toggle", () => {
			const open = opened.has(nameOf(first));
			if (open === (fold.open ?? false)) return;
			fold.open = open;
			options.toggled();
			if (open) void fill(first, fold);
		});
		return row;
	}

	return {
		/** The line under the newest version; none where nothing is folded.
		 * `older`: messages before the first one held were not read. */
		fold(message: TeamMessage, versions: EarlierVersions | undefined, older: boolean): TalkVersionsRow | undefined {
			const first = message.replaces?.first;
			if (first === undefined || !versions) return undefined;
			const partial = versions.partial && older;
			const fold = Object.assign(folds.get(first) ?? {}, { versions, partial }) as Fold;
			folds.set(first, fold);
			if (versions.messages.length === 0 && !partial) return undefined;
			return {
				key: JSON.stringify([versions.messages, partial, partial && fold.failed]),
				draw: () => drawFold(first, fold),
			};
		},
		/** Under an earlier version that stays: the way to the newest one. */
		newer(seq: number): HTMLElement {
			const button = element("button", "talk__newer");
			button.type = "button";
			button.append(glyph(iconArrowDown, 12), element("span", undefined, t("talk.versions.newer")));
			button.addEventListener("click", () => options.goTo(seq));
			return button;
		},
	};
}
