// The pictures the menu bar item hands the native side (#3098): each
// conversation's avatar, the Channels row's, and the icon. A native menu row
// takes one picture, so the avatar is the app's own (provider glyph on a round
// tile) with the amber dot of Work's unread mark on its corner while the
// conversation waits. The tile is opaque, so it reads on a light menu, a dark
// one and the highlighted row. A provider's mark takes its colours from the
// one place the app's do (providerGlyphs.css, #3135). What a picture is
// follows from its key alone; what can be decided without a canvas is here as
// plain functions.
import { agentLogoUrl } from "@/lib/agents/agentLogos";
import { providerGlyphShape } from "@/lib/agents/providerGlyphs";
import "@/lib/agents/providerGlyphs.css";
import { type MenuBarPixels, menuBarRgba } from "@/lib/ipc/menuBar";
import { DURE_MARK } from "@/lib/menuBar/dureMark";
import type { DesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { PROVIDERS } from "@/types";

/** What a tray icon carries for a count: nothing, the amber dot, or the
 * number. */
type TrayBadge = "none" | "dot" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "9+";

/** A picture the menu shows. `glyph` is what the tile shows
 * (`providerGlyph`); `dark` the menu look it is drawn for; `size` its side
 * in pixels. */
export type MenuBarPicture =
	| { kind: "avatar"; glyph: string; waits: boolean; dark: boolean; size: number }
	/** Holds a row's picture place, so rows without one line up with those
	 * with one. */
	| { kind: "blank"; size: number }
	/** The Dure mark alone, for the menu bar to tint (macOS). */
	| { kind: "mark"; size: number }
	/** The app icon with the count's badge (Windows and Linux). */
	| { kind: "tray"; badge: TrayBadge; size: number };

/** The tile's `#`, for the Channels row. */
export const CHANNELS_GLYPH = "hash";

/** Below this, a tray icon has no room for a legible number. */
const TRAY_NUMBER_MIN_PX = 24;

/** The badge for `count` on a tray icon drawn at `size` pixels: the number up
 * to 9, then 9+, where it can be read, the dot alone where it can't (the
 * tooltip carries the number), nothing at zero. */
export function trayBadge(count: number, size: number): TrayBadge {
	if (count <= 0) return "none";
	if (size < TRAY_NUMBER_MIN_PX) return "dot";
	return count > 9 ? "9+" : (String(count) as TrayBadge);
}

/** What the avatar tile shows for a provider: its inline shape, its image
 * logo, or the crescent the app draws for one with neither. No provider at
 * all: the terminal's mark, as for a plain shell. */
export function providerGlyph(provider: string | undefined): string {
	if (provider === undefined) return "terminal";
	if (providerGlyphShape(provider)) return `shape:${provider}`;
	const logo = (PROVIDERS as Record<string, { logo?: string } | undefined>)[provider]?.logo;
	return logo ? `logo:${logo}` : "crescent";
}

/** The key a picture is cached and sent under: it names everything that
 * changes its pixels. */
export function pictureKey(picture: MenuBarPicture): string {
	switch (picture.kind) {
		case "avatar":
			return `avatar:${picture.glyph}:${picture.waits ? "waits" : "rests"}:${picture.dark ? "dark" : "light"}:${picture.size}`;
		case "blank":
			return `blank:${picture.size}`;
		case "mark":
			return `mark:${picture.size}`;
		case "tray":
			return `tray:${picture.badge}:${picture.size}`;
	}
}

/** The side in pixels of a row's picture and of the icon: 18 pt at 2x on
 * macOS, whatever the screen; elsewhere 16 px at the screen's scale. */
export function menuBarPictureSizes(
	platform: DesktopPlatform,
	pixelRatio: number,
): { row: number; icon: number } {
	if (platform === "macos") return { row: 36, icon: 36 };
	// Never empty, which the native side refuses, nor past what a 4x screen
	// draws.
	const side = Math.min(64, Math.max(16, Math.round(16 * (Number.isFinite(pixelRatio) ? pixelRatio : 1))));
	return { row: side, icon: side };
}

// ---------- a provider's colours ----------

/** The colour of each path of `glyph`'s mark, in order, for the menu's look
 * (`dark`); none for a glyph the stylesheet doesn't colour. */
export type GlyphPaint = (glyph: string, dark: boolean) => readonly string[];

const SVG_NS = "http://www.w3.org/2000/svg";

/** The markup ProviderGlyph (ProviderLogo.tsx) renders for `glyph`, by which
 * the app's stylesheet of provider colours finds it: a provider's inline
 * shape, a path for each of its paths, or the crescent of one with neither a
 * shape nor a logo. Without the sizes it is drawn at, which colour nothing.
 * None where ProviderGlyph draws an image, which keeps its own colours. */
export function providerGlyphProbe(owner: Document, glyph: string): SVGSVGElement | undefined {
	const element = (tag: string, attributes: Record<string, string>) => {
		const made = owner.createElementNS(SVG_NS, tag);
		for (const [name, value] of Object.entries(attributes)) made.setAttribute(name, value);
		return made;
	};
	const provider = glyph.startsWith("shape:") ? glyph.slice("shape:".length) : undefined;
	const shape = provider === undefined ? undefined : providerGlyphShape(provider);
	if (provider !== undefined && shape) {
		const svg = element("svg", {
			"data-provider": provider,
			viewBox: shape.viewBox,
			fill: "currentColor",
			"fill-rule": "evenodd",
			class: "provider-glyph",
			"aria-hidden": "true",
		});
		for (const d of shape.paths) svg.append(element("path", { d }));
		return svg as SVGSVGElement;
	}
	if (glyph !== "crescent") return undefined;
	const svg = element("svg", { viewBox: "0 0 12 12", fill: "none", class: "provider-glyph", "aria-hidden": "true" });
	svg.append(
		element("path", { d: CRESCENT, stroke: "currentColor", "stroke-width": "1.1", "stroke-linejoin": "round" }),
	);
	return svg as SVGSVGElement;
}

/** The colours the app's stylesheet gives `glyph`'s paths, read off a hidden
 * probe of ProviderGlyph's markup in this document: a rule added there later
 * reaches the menu as it reaches the app. The probe resolves for the menu's
 * look, not the page's: `light-dark()` follows its colour scheme, and a mark
 * the stylesheet gives no colour of its own takes the foreground, which is
 * the look's glyph colour on the tile. */
export const stylesheetGlyphPaint: GlyphPaint = (glyph, dark) => {
	const probe = providerGlyphProbe(document, glyph);
	if (!probe) return [];
	const holder = document.createElement("div");
	holder.setAttribute("aria-hidden", "true");
	for (const [name, value] of [
		["position", "fixed"],
		["left", "-9999px"],
		["top", "0"],
		["visibility", "hidden"],
		["pointer-events", "none"],
		["color-scheme", dark ? "dark" : "light"],
		["--foreground", (dark ? LOOK.dark : LOOK.light).glyph],
	]) {
		holder.style.setProperty(name, value);
	}
	holder.append(probe);
	document.body.append(holder);
	try {
		const own = getComputedStyle(probe).color;
		return [...probe.querySelectorAll("path")].map((path) => getComputedStyle(path).color || own);
	} finally {
		holder.remove();
	}
};

// ---------- drawing ----------

/** The avatar's colours per menu look, as the design draws them: `glyph` is
 * the terminal's and the `#`'s, and the foreground of a provider's mark the
 * stylesheet gives no colour of its own. The amber is `--status-warn`. The
 * dark tile is as dark as the app's own avatar tile over a dark menu: every
 * provider's dark-surface colour keeps 3:1 on it (the faintest, Claude's and
 * Pi's blue, 3.2:1), which a lighter tile loses. */
const LOOK = {
	light: { tile: "#ffffff", edge: "rgba(0,0,0,0.14)", glyph: "#38383a", amber: "#b45309" },
	dark: { tile: "#414144", edge: undefined, glyph: "#f4f4f6", amber: "#f59e0b" },
} as const;

/** The tray badge, in both looks of the taskbar. */
const TRAY_AMBER = "#b45309";

type Context = CanvasRenderingContext2D;

function canvasOf(size: number): [HTMLCanvasElement, Context] {
	const canvas = document.createElement("canvas");
	canvas.width = size;
	canvas.height = size;
	const context = canvas.getContext("2d", { willReadFrequently: true });
	if (!context) throw new Error("no 2D canvas");
	return [canvas, context];
}

function pixelsOf(canvas: HTMLCanvasElement, context: Context): MenuBarPixels {
	const { width, height } = canvas;
	return { width, height, rgba: menuBarRgba(context.getImageData(0, 0, width, height).data) };
}

function circle(context: Context, x: number, y: number, radius: number) {
	context.beginPath();
	context.arc(x, y, radius, 0, Math.PI * 2);
	context.closePath();
}

/** A rounded rectangle without `roundRect`, which older WebKit lacks. */
function roundedRect(context: Context, x: number, y: number, width: number, height: number, radius: number) {
	const r = Math.min(radius, width / 2, height / 2);
	context.beginPath();
	context.moveTo(x + r, y);
	context.arcTo(x + width, y, x + width, y + height, r);
	context.arcTo(x + width, y + height, x, y + height, r);
	context.arcTo(x, y + height, x, y, r);
	context.arcTo(x, y, x + width, y, r);
	context.closePath();
}

/** Clears a ring round a mark, so it stands apart from what is under it. */
function notch(context: Context, x: number, y: number, radius: number) {
	context.save();
	context.globalCompositeOperation = "destination-out";
	circle(context, x, y, radius);
	context.fill();
	context.restore();
}

/** Maps a square SVG viewBox onto the box at (x, y) of side `side`. */
function fitViewBox(context: Context, viewBox: string, x: number, y: number, side: number) {
	const [minX = 0, minY = 0, width = 1, height = 1] = viewBox.split(/[\s,]+/).map(Number);
	const scale = side / Math.max(width, height);
	context.translate(x + (side - width * scale) / 2, y + (side - height * scale) / 2);
	context.scale(scale, scale);
	context.translate(-minX, -minY);
}

const CRESCENT = "M9.8 7.3A4.3 4.3 0 1 1 4.7 2.2a3.4 3.4 0 0 0 5.1 5.1Z";
const TERMINAL_PROMPT = "m7 11 2-2-2-2M11 13h4";
/** lucide's hash. */
const HASH = "M4 9h16M4 15h16M10 3 8 21M16 3l-2 18";

async function loadImage(url: string): Promise<HTMLImageElement> {
	const image = new Image();
	image.decoding = "async";
	image.src = url;
	await image.decode();
	return image;
}

/** Draws `glyph` into the box at (x, y), on a layer of its own so that what
 * it cuts out of itself leaves the tile under it whole: a provider's mark in
 * the colours `paint` gives each of its paths, the rest in `color`. */
async function glyphLayer(
	glyph: string,
	color: string,
	paint: (glyph: string) => readonly string[],
	size: number,
	box: { x: number; y: number; side: number },
): Promise<HTMLCanvasElement> {
	const [canvas, context] = canvasOf(size);
	context.fillStyle = color;
	context.strokeStyle = color;
	context.lineCap = "round";
	context.lineJoin = "round";
	const shape = glyph.startsWith("shape:") ? providerGlyphShape(glyph.slice("shape:".length)) : undefined;
	if (shape) {
		fitViewBox(context, shape.viewBox, box.x, box.y, box.side);
		const colours = paint(glyph);
		shape.paths.forEach((path, index) => {
			context.fillStyle = colours[index] ?? color;
			context.fill(new Path2D(path), "evenodd");
		});
		return canvas;
	}
	if (glyph.startsWith("logo:")) {
		const url = agentLogoUrl(glyph.slice("logo:".length));
		const image = url ? await loadImage(url).catch(() => undefined) : undefined;
		if (image) {
			// As the app shows an app-icon logo: in its own colours, rounded 3 px
			// at 14.
			roundedRect(context, box.x, box.y, box.side, box.side, (box.side * 3) / 14);
			context.clip();
			context.drawImage(image, box.x, box.y, box.side, box.side);
			return canvas;
		}
		// A logo that can't be read draws as a provider without one.
		return glyphLayer("crescent", color, paint, size, box);
	}
	if (glyph === "terminal") {
		fitViewBox(context, "2 2 20 20", box.x, box.y, box.side);
		roundedRect(context, 3, 3, 18, 18, 2);
		context.fill();
		context.globalCompositeOperation = "destination-out";
		context.lineWidth = 2;
		context.stroke(new Path2D(TERMINAL_PROMPT));
		return canvas;
	}
	if (glyph === CHANNELS_GLYPH) {
		fitViewBox(context, "0 0 24 24", box.x, box.y, box.side);
		context.lineWidth = 2.2;
		context.stroke(new Path2D(HASH));
		return canvas;
	}
	fitViewBox(context, "0 0 12 12", box.x, box.y, box.side);
	context.strokeStyle = paint("crescent")[0] ?? color;
	context.lineWidth = 1.1;
	context.stroke(new Path2D(CRESCENT));
	return canvas;
}

/** The avatar as the design draws it at 18 pt: an 18-unit tile, its glyph at
 * 11, and a 7-unit dot that stands 1.5 past the tile's top right. The
 * picture holds the dot too, so the tile sits at its bottom left. */
async function drawAvatar(
	picture: Extract<MenuBarPicture, { kind: "avatar" }>,
	paint: GlyphPaint,
): Promise<MenuBarPixels> {
	const { size } = picture;
	const look = picture.dark ? LOOK.dark : LOOK.light;
	const unit = size / 19.5;
	const [canvas, context] = canvasOf(size);
	const center = { x: 9 * unit, y: 10.5 * unit };
	circle(context, center.x, center.y, 9 * unit);
	context.fillStyle = look.tile;
	context.fill();
	if (look.edge) {
		circle(context, center.x, center.y, 8.75 * unit);
		context.strokeStyle = look.edge;
		context.lineWidth = 0.5 * unit;
		context.stroke();
	}
	const side = 11 * unit;
	context.drawImage(
		await glyphLayer(picture.glyph, look.glyph, (glyph) => paint(glyph, picture.dark), size, {
			x: center.x - side / 2,
			y: center.y - side / 2,
			side,
		}),
		0,
		0,
	);
	if (picture.waits) {
		const dot = { x: 16 * unit, y: 3.5 * unit, radius: 3.5 * unit };
		notch(context, dot.x, dot.y, dot.radius + 1.5 * unit);
		circle(context, dot.x, dot.y, dot.radius);
		context.fillStyle = look.amber;
		context.fill();
	}
	return pixelsOf(canvas, context);
}

function drawMark(context: Context, x: number, y: number, side: number) {
	context.save();
	fitViewBox(context, `0 0 ${DURE_MARK.viewBox} ${DURE_MARK.viewBox}`, x, y, side);
	for (const path of DURE_MARK.paths) context.fill(new Path2D(path));
	context.restore();
}

/** The app icon, a white rounded tile with the black mark, at (x, y). */
function drawAppTile(context: Context, x: number, y: number, side: number) {
	const fill = context.createLinearGradient(0, y, 0, y + side);
	fill.addColorStop(0, "#ffffff");
	fill.addColorStop(1, "#ececec");
	roundedRect(context, x, y, side, side, side * 0.225);
	context.fillStyle = fill;
	context.fill();
	const hairline = Math.max(1, side / 32);
	roundedRect(context, x + hairline / 2, y + hairline / 2, side - hairline, side - hairline, side * 0.225);
	context.strokeStyle = "rgba(0,0,0,0.18)";
	context.lineWidth = hairline;
	context.stroke();
	context.fillStyle = "#1c1c1c";
	// The mark fills about two thirds of the tile, as in the app icon.
	const mark = side * 0.92;
	drawMark(context, x + (side - mark) / 2, y + (side - mark) / 2, mark);
}

/** The tray icon: the app icon, and over its bottom right corner the amber
 * badge with the number, or the dot alone, as the design draws it. */
function drawTray(picture: Extract<MenuBarPicture, { kind: "tray" }>): MenuBarPixels {
	const { size, badge } = picture;
	const [canvas, context] = canvasOf(size);
	if (badge === "none") {
		const inset = size / 16;
		drawAppTile(context, inset, inset, size - 2 * inset);
		return pixelsOf(canvas, context);
	}
	if (badge === "dot") {
		drawAppTile(context, 0, 0, size * 0.84);
		const radius = size * 0.22;
		const at = size - radius;
		notch(context, at, at, radius + size * 0.08);
		circle(context, at, at, radius);
		context.fillStyle = TRAY_AMBER;
		context.fill();
		return pixelsOf(canvas, context);
	}
	drawAppTile(context, 0, 0, size * 0.78);
	const height = size * 0.56;
	context.font = `700 ${Math.round(size * 0.44)}px system-ui, -apple-system, "Segoe UI", Ubuntu, sans-serif`;
	const text = context.measureText(badge);
	const width = Math.min(size, Math.max(height, text.width + size * 0.12));
	roundedRect(context, size - width, size - height, width, height, height / 2);
	context.fillStyle = TRAY_AMBER;
	context.fill();
	context.fillStyle = "#ffffff";
	context.textAlign = "center";
	context.textBaseline = "alphabetic";
	const ascent = text.actualBoundingBoxAscent || size * 0.32;
	const descent = text.actualBoundingBoxDescent || 0;
	context.fillText(badge, size - width / 2, size - height / 2 + (ascent - descent) / 2);
	return pixelsOf(canvas, context);
}

/** Draws a picture, a provider's mark in the colours `paint` gives it: by
 * default the app's stylesheet's. Only the avatar of an image logo waits on
 * anything. */
export async function drawMenuBarPicture(
	picture: MenuBarPicture,
	paint: GlyphPaint = stylesheetGlyphPaint,
): Promise<MenuBarPixels> {
	switch (picture.kind) {
		case "avatar":
			return drawAvatar(picture, paint);
		case "blank": {
			const [canvas, context] = canvasOf(picture.size);
			return pixelsOf(canvas, context);
		}
		case "mark": {
			const [canvas, context] = canvasOf(picture.size);
			context.fillStyle = "#000000";
			// 16 pt of the 18: the mark stands as tall as the menu bar's text.
			const side = (picture.size * 16) / 18;
			drawMark(context, (picture.size - side) / 2, (picture.size - side) / 2, side);
			return pixelsOf(canvas, context);
		}
		case "tray":
			return drawTray(picture);
	}
}
