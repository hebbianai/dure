// The label of the chat's quiet button against what is behind it, computed
// from the tokens of index.css and the bundled schemes (#4788). It reads the
// classes the button ends up with and works out which text and fill win, so it
// holds for any fill or text token. It does not see what a browser adds: a
// rule outside those classes that recolours the button (FailedTurnBox does), a
// backdrop blur, or the real window material, for which white and black stand.
import { readFileSync } from "node:fs";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Button } from "@/components/ui/button";
import { BUNDLED_THEMES } from "@/lib/theme/bundledThemes";
import { oklchToHex } from "@/lib/theme/oklch";
import { resolveTheme, surfaceTintHex } from "@/lib/theme/resolveTheme";
import { DEFAULT_SHELL_OPACITY } from "@/lib/theme/shellOpacity";
import { SURFACE_OPACITY } from "@/lib/theme/surfaceOpacity";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";

type Mode = "light" | "dark";
type Rgb = readonly [number, number, number];
type Paint = { readonly rgb: Rgb; readonly alpha: number };

const css = readFileSync("src/index.css", "utf8");
function declared(selector: string): Record<string, string> {
	const start = css.indexOf(`\n${selector} {`);
	const block = css.slice(start, css.indexOf("\n}\n", start));
	return Object.fromEntries(
		[...block.matchAll(/^\s+--([\w-]+):\s*([^;]+);/gm)].map(([, name, value]) => [name, value]),
	);
}
const TOKENS = {
	light: declared(":root"),
	dark: { ...declared(":root"), ...declared(".dark") },
};

function parsePaint(value: string): Paint {
	const oklch = value.match(/^oklch\(([\d.]+) ([\d.]+) ([\d.]+)(?: \/ ([\d.]+)%)?\)$/);
	const hex = oklch
		? oklchToHex({ l: Number(oklch[1]), c: Number(oklch[2]), h: Number(oklch[3]) })
		: value;
	if (!/^#([\da-f]{2}){3,4}$/i.test(hex)) throw new Error(`Not a plain colour: ${value}`);
	const [r, g, b, a = 255] = (hex.match(/[\da-f]{2}/gi) ?? []).map((v) => Number.parseInt(v, 16));
	return { rgb: [r, g, b], alpha: oklch?.[4] ? Number(oklch[4]) / 100 : a / 255 };
}

const over = (under: Rgb, { rgb, alpha }: Paint) =>
	rgb.map((v, i) => v * alpha + under[i] * (1 - alpha)) as unknown as Rgb;

function contrast(a: Rgb, b: Rgb) {
	const luminance = (rgb: Rgb) => {
		const [r, g, bl] = rgb.map((v) =>
			v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4,
		);
		return 0.2126 * r + 0.7152 * g + 0.0722 * bl;
	};
	const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
	return (hi + 0.05) / (lo + 0.05);
}

const classes =
	renderToStaticMarkup(
		<Button size="xs" variant="outline" wrap className={CHAT_QUIET_ACTION}>
			Send again
		</Button>,
	)
		.match(/class="([^"]*)"/)?.[1]
		.replace(/&amp;/g, "&")
		.split(" ") ?? [];

/** The colour that `text-*` or `bg-*` gives the button. Tailwind writes
 * `dark:` after `hover:`, so the dark class of the two wins. */
function painted(
	kind: "text" | "bg",
	mode: Mode,
	hover: boolean,
	tokens: Record<string, string>,
): Paint {
	const variants = [
		...(mode === "dark" ? [...(hover ? ["dark:hover:"] : []), "dark:"] : []),
		...(hover ? ["hover:"] : []),
		"",
	];
	for (const variant of variants) {
		for (const name of classes) {
			const [, token, percent = "100"] =
				(name.startsWith(`${variant}${kind}-`) &&
					name.slice(variant.length + kind.length + 1).match(/^([a-z-]+)(?:\/(\d+))?$/)) ||
				[];
			if (token === "transparent") return { rgb: [0, 0, 0], alpha: 0 };
			if (!token || !(token in tokens)) continue;
			const { rgb, alpha } = parsePaint(tokens[token]);
			return { rgb, alpha: (alpha * Number(percent)) / 100 };
		}
	}
	throw new Error(`The button has no ${kind} colour in ${mode}.`);
}

const themes = [
	...(["dark", "light"] as const).map((mode) => ({ name: "default", mode, tokens: TOKENS[mode] })),
	...BUNDLED_THEMES.map((definition) => ({
		name: definition.id,
		mode: definition.appearance,
		tokens: {
			...TOKENS[definition.appearance],
			...resolveTheme(definition).ui,
			"terminal-background": definition.terminal.background,
		} as Record<string, string>,
	})),
];

/** Every surface the button sits on, as its opaque colour. */
function surfaces(mode: Mode, tokens: Record<string, string>): Record<string, Rgb> {
	const opaque = (token: string) => parsePaint(tokens[token]).rgb;
	/** A terminal agent's Chat: the terminal's colour over the shell's tint,
	 * both translucent, over what the window lets through. */
	const throughGlass = (behind: Rgb) =>
		over(
			over(behind, {
				rgb: opaque("glass-base"),
				alpha: DEFAULT_SHELL_OPACITY[mode] / 100,
			}),
			{
				rgb: parsePaint(surfaceTintHex(tokens["terminal-background"], SURFACE_OPACITY[mode])).rgb,
				alpha: SURFACE_OPACITY[mode] / 100,
			},
		);
	return {
		Work: opaque("glass-pane"),
		"a notice card": opaque("card"),
		"a Chat in Spaces": opaque("terminal-background"),
		"a terminal agent's Chat in Spaces over white": throughGlass([255, 255, 255]),
		"a terminal agent's Chat in Spaces over black": throughGlass([0, 0, 0]),
	};
}

describe("the chat's quiet button", () => {
	it.each(themes)("has a readable label on every surface: $name $mode", ({ mode, tokens }) => {
		for (const [surface, under] of Object.entries(surfaces(mode, tokens))) {
			for (const hover of [false, true]) {
				const fill = over(under, painted("bg", mode, hover, tokens));
				const label = over(fill, painted("text", mode, hover, tokens));
				expect(
					contrast(label, fill),
					`${surface}, ${hover ? "on hover" : "at rest"}`,
				).toBeGreaterThanOrEqual(4.5);
			}
		}
	});

	it("stays quieter than a normal outline button at rest", () => {
		for (const { mode, tokens } of themes) {
			const pane = parsePaint(tokens["glass-pane"]).rgb;
			const label = over(pane, painted("text", mode, false, tokens));
			expect(contrast(label, pane)).toBeLessThan(
				contrast(parsePaint(tokens.foreground).rgb, pane),
			);
		}
	});
});
