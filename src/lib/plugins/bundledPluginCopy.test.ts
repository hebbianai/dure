// Bundled plugins render their copy through pluginLocalizedText, never t():
// a plugin cannot add keys to the app catalogs, so each string carries its
// own translations (#1124). This keeps that copy English by default and
// translated into every app language, the way the catalogs are.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import type { PluginLocalizedTextV1 } from "@/contracts/generated/extensionContracts";
import type { Lang } from "@/lib/i18n";

const PLUGINS_ROOT = join(__dirname, "..", "..", "..", "plugins");
const KOREAN = /[가-힣]/;
/** Fields that hold copy a person reads; the rest are IDs, values or names. */
const COPY_FIELDS = new Set(["title", "description", "label"]);
const TRANSLATED_LANGS = Object.keys({
	ko: true,
	zh: true,
	ja: true,
	es: true,
	fr: true,
	pt: true,
} satisfies Record<Exclude<Lang, "en">, true>);

interface Entry<T> {
	path: string;
	value: T;
}

interface PluginCopy {
	/** Values of title, description and label fields. */
	fields: Entry<unknown>[];
	/** Every localized text, wherever it sits (query titles too). */
	texts: Entry<PluginLocalizedTextV1>[];
	/** Every string outside a translation table. */
	strings: Entry<string>[];
}

/** Each manifest and the contribution resources it declares. Agent
 *  integration trees are native Codex and Claude packages, not Dure copy. */
function bundledPluginFiles(): { file: string; json: unknown }[] {
	return readdirSync(PLUGINS_ROOT).flatMap((plugin) => {
		const read = (resource: string) => {
			const file = `plugins/${plugin}/${resource.replace(/^\.\//, "")}`;
			return {
				file,
				json: JSON.parse(readFileSync(join(PLUGINS_ROOT, "..", file), "utf8")),
			};
		};
		const manifest = read("dure-plugin.json");
		const resources = (
			(manifest.json as { contributions?: { resource: string }[] })
				.contributions ?? []
		).map((contribution) => read(contribution.resource));
		return [manifest, ...resources];
	});
}

function isLocalizedText(value: unknown): value is PluginLocalizedTextV1 {
	return (
		typeof value === "object" &&
		value !== null &&
		typeof (value as { default?: unknown }).default === "string" &&
		Object.keys(value).every(
			(key) => key === "default" || key === "translations",
		)
	);
}

function collect(value: unknown, path: string, copy: PluginCopy) {
	if (typeof value === "string") {
		copy.strings.push({ path, value });
	} else if (isLocalizedText(value)) {
		copy.texts.push({ path, value });
		copy.strings.push({ path: `${path}.default`, value: value.default });
	} else if (Array.isArray(value)) {
		for (const [index, item] of value.entries())
			collect(item, `${path}[${index}]`, copy);
	} else if (value && typeof value === "object") {
		for (const [key, child] of Object.entries(value)) {
			if (COPY_FIELDS.has(key))
				copy.fields.push({ path: `${path}.${key}`, value: child });
			collect(child, `${path}.${key}`, copy);
		}
	}
}

const FILES = bundledPluginFiles().map(({ file, json }) => {
	const copy: PluginCopy = { fields: [], texts: [], strings: [] };
	collect(json, file, copy);
	return { file, ...copy };
});

describe("bundled plugin copy", () => {
	it("reads every manifest and contribution resource", () => {
		expect(FILES.map(({ file }) => file)).toEqual(
			expect.arrayContaining([
				"plugins/beads/contributions/settings.json",
				"plugins/core/contributions/workflows.json",
				"plugins/github/contributions/views.json",
				"plugins/slack/dure-plugin.json",
			]),
		);
	});

	it("uses localized text for every title, description and label", () => {
		const plain = FILES.flatMap(({ fields }) =>
			fields
				.filter(({ value }) => !isLocalizedText(value))
				.map(({ path }) => path),
		);
		expect(plain, "Write copy as { default, translations }").toEqual([]);
	});

	it("is English by default; other languages stay in translations", () => {
		const korean = FILES.flatMap(({ strings }) =>
			strings.filter(({ value }) => KOREAN.test(value)).map(({ path }) => path),
		);
		expect(korean).toEqual([]);
	});

	it("translates into every app language or none (a product name)", () => {
		const expected = [...TRANSLATED_LANGS].sort().join(", ");
		const incomplete = FILES.flatMap(({ texts }) =>
			texts.flatMap(({ path, value }) => {
				const languages = Object.keys(value.translations ?? {})
					.sort()
					.join(", ");
				return languages === "" || languages === expected
					? []
					: [`${path}: ${languages}`];
			}),
		);
		expect(incomplete, `Translate into ${TRANSLATED_LANGS.join(", ")}`).toEqual(
			[],
		);
	});
});
