// Window keydown wiring for the app's catalog shortcuts (Settings ›
// Shortcuts). A binding names its catalog id, the command it runs and — always
// explicitly — which focused surfaces keep the chord for themselves, the
// Terminal first preference among them. The chord is read from the store at
// keypress time, so a reassignment applies at once, and matchesChord keeps
// every binding quiet while Settings captures a new chord.

import { useEffect, useEffectEvent, useMemo } from "react";
import type { ShortcutId } from "@/lib/settings/settingsShortcuts";
import {
	chordToLabels,
	matchesChord,
	shortcutChord,
} from "@/lib/settings/shortcutBindings";
import { isTerminalInput } from "@/lib/terminal/interaction/terminalInputMarker";
import { terminalTakesKeydown } from "@/lib/terminal/interaction/terminalKeyBindings";
import { useStore } from "@/store";

function targetWithin(event: KeyboardEvent, selector: string): boolean {
	return (
		event.target instanceof Element && event.target.closest(selector) !== null
	);
}

/** Focused surfaces that can keep a chord for themselves. */
const YIELD_RULES = {
	/** Settings › Shortcuts › Terminal first: a focused terminal keeps a chord
	 * it would send to its session. One it would drop, such as ⌘W on macOS,
	 * stays with Dure. */
	"terminal-first": (event) => {
		const { uiPrefs, shortcutOverrides } = useStore.getState();
		return (
			Boolean(uiPrefs?.shortcutTerminalFirst) &&
			isTerminalInput(event.target) &&
			terminalTakesKeydown(event, shortcutOverrides)
		);
	},
	/** A code editor and its own bindings, the file editor's save among them. */
	"code-editor": (event) => targetWithin(event, ".cm-editor"),
	/** Text inputs, textareas (a terminal's included) and editable content,
	 * each with its own undo. */
	"text-entry": ({ target }) =>
		target instanceof HTMLInputElement ||
		target instanceof HTMLTextAreaElement ||
		(target instanceof HTMLElement && target.isContentEditable),
	/** An open dialog. Several submit on ⌘↵ without checking ⇧. */
	dialog: (event) =>
		targetWithin(event, "[role='dialog'],[role='alertdialog']"),
} satisfies Record<string, (event: KeyboardEvent) => boolean>;

type ShortcutYield = keyof typeof YIELD_RULES;

/** Who sees the key first. "capture" runs before the focused element's own
 * handlers, so a terminal cannot type the chord; "bubble" runs after them. */
type ShortcutPhase = "capture" | "bubble";

export interface CatalogShortcut {
	readonly id: ShortcutId;
	/** The focused surfaces that keep this chord. Every binding states it,
	 * empty for none: there is no shared default. */
	readonly yieldTo: readonly ShortcutYield[];
	/** Runs the command. A command with nothing to act on returns false, which
	 * leaves the key to whoever is next; any other result takes it. */
	readonly run: () => unknown;
	/** A held key's auto-repeat is still taken but runs nothing. */
	readonly ignoreRepeat?: boolean;
	/** Also keep the taken key from the focused element. */
	readonly stopPropagation?: boolean;
}

/** Hands a keydown to the first binding whose chord it is and whose focused
 * surface does not keep it. Returns whether a binding claimed the key. */
export function dispatchCatalogShortcut(
	event: KeyboardEvent,
	bindings: readonly CatalogShortcut[],
): boolean {
	const overrides = useStore.getState().shortcutOverrides;
	for (const binding of bindings) {
		if (!matchesChord(shortcutChord(binding.id, overrides), event)) continue;
		if (binding.yieldTo.some((owner) => YIELD_RULES[owner](event))) continue;
		const ran =
			event.repeat && binding.ignoreRepeat ? undefined : binding.run();
		if (ran !== false) {
			event.preventDefault();
			if (binding.stopPropagation) event.stopPropagation();
		}
		return true;
	}
	return false;
}

function listenForKeydown(
	phase: ShortcutPhase,
	onKeyDown: (event: KeyboardEvent) => void,
): () => void {
	const capture = phase === "capture";
	window.addEventListener("keydown", onKeyDown, capture);
	return () => window.removeEventListener("keydown", onKeyDown, capture);
}

/** Listens for the bindings on this window. Returns the remover. */
export function installCatalogShortcuts(
	phase: ShortcutPhase,
	bindings: readonly CatalogShortcut[],
): () => void {
	return listenForKeydown(phase, (event) => {
		dispatchCatalogShortcut(event, bindings);
	});
}

/** installCatalogShortcuts for a component's lifetime. The bindings may close
 * over render values: a keypress always runs the latest ones. */
export function useCatalogShortcuts(
	phase: ShortcutPhase,
	bindings: readonly CatalogShortcut[],
): void {
	const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
		dispatchCatalogShortcut(event, bindings);
	});
	useEffect(
		() => listenForKeydown(phase, (event) => onKeyDown(event)),
		[phase],
	);
}

/** The keycaps of the chord bound to a catalog shortcut, none when the user
 * cleared it. */
export function useShortcutKeys(id: ShortcutId): string[] {
	const overrides = useStore((state) => state.shortcutOverrides);
	return useMemo(() => {
		const chord = shortcutChord(id, overrides);
		return chord ? chordToLabels(chord) : [];
	}, [id, overrides]);
}
