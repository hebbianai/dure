/** A dotted lowerCamel semantic ID ("terminal.retiredPane.close"). A segment
 *  may keep the underscores of the wire value it was composed from
 *  (`environments.status.${status}` → "environments.status.cleanup_failed").
 *  Label-style keys ("AI", "Codex · rate limit") have a space or a middle
 *  dot, and the phone's older keys are Korean source text, so neither is one.
 *  The desktop and phone catalog gates classify catalog keys with this same
 *  test. */
export const SEMANTIC_ID = /^[a-z][a-zA-Z0-9]*(\.[a-z][a-zA-Z0-9_]*)+$/;

type Catalog = Readonly<Record<string, string>>;

/** The text a key reads as in a language, before its placeholders are
 *  filled. A semantic ID reads in the language's catalog, else in English, so
 *  an ID still waiting for its translation (pending-translations.json) shows
 *  the English text; with no entry at all it reads as itself, so the gap
 *  shows in development. Any other key is its own text unless the language's
 *  catalog translates it. `catalog` is missing while a language loads. */
export function catalogMessage(
	key: string,
	catalog: Catalog | undefined,
	english: Catalog,
): string {
	return (
		catalog?.[key] ?? (SEMANTIC_ID.test(key) ? english[key] : undefined) ?? key
	);
}
