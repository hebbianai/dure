// The pictures the menu bar item hands the native side (#3098): each
// conversation's avatar, the Channels row's, and the icon. A native menu row
// takes one picture, so the avatar is the app's own (provider glyph on a round
// tile) with the amber dot of Work's unread mark on its corner while the
// conversation waits. The tile is opaque, so it reads on a light menu, a dark
// one and the highlighted row. What a picture is follows from its key alone;
// what can be decided without a canvas is here as plain functions.
import { agentLogoUrl } from "@/lib/agents/agentLogos";
import { providerGlyphShape } from "@/lib/agents/providerGlyphs";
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

// ---------- drawing ----------

/** The avatar's colours per menu look, as the design draws them; the amber
 * is `--status-warn`. */
const LOOK = {
	light: { tile: "#ffffff", edge: "rgba(0,0,0,0.14)", glyph: "#38383a", amber: "#b45309" },
	dark: { tile: "#515155", edge: undefined, glyph: "#f4f4f6", amber: "#f59e0b" },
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

/** Grey, as the app shows image logos (`grayscale`), with the luminance
 * weights CSS uses. */
function greyed(context: Context, size: number) {
	const image = context.getImageData(0, 0, size, size);
	const data = image.data;
	for (let at = 0; at < data.length; at += 4) {
		const grey = Math.round(0.2126 * data[at] + 0.7152 * data[at + 1] + 0.0722 * data[at + 2]);
		data[at] = grey;
		data[at + 1] = grey;
		data[at + 2] = grey;
	}
	context.putImageData(image, 0, 0);
}

/** Draws `glyph` in `color` into the box at (x, y), on a layer of its own so
 * that what it cuts out of itself leaves the tile under it whole. */
async function glyphLayer(
	glyph: string,
	color: string,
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
		for (const path of shape.paths) context.fill(new Path2D(path), "evenodd");
		return canvas;
	}
	if (glyph.startsWith("logo:")) {
		const url = agentLogoUrl(glyph.slice("logo:".length));
		const image = url ? await loadImage(url).catch(() => undefined) : undefined;
		if (image) {
			// As the app rounds an app-icon logo: 3 px at 14.
			roundedRect(context, box.x, box.y, box.side, box.side, (box.side * 3) / 14);
			context.clip();
			context.drawImage(image, box.x, box.y, box.side, box.side);
			greyed(context, size);
			return canvas;
		}
		// A logo that can't be read draws as a provider without one.
		return glyphLayer("crescent", color, size, box);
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
	context.lineWidth = 1.1;
	context.stroke(new Path2D(CRESCENT));
	return canvas;
}

/** The avatar as the design draws it at 18 pt: an 18-unit tile, its glyph at
 * 11, and a 7-unit dot that stands 1.5 past the tile's top right. The
 * picture holds the dot too, so the tile sits at its bottom left. */
async function drawAvatar(picture: Extract<MenuBarPicture, { kind: "avatar" }>): Promise<MenuBarPixels> {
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
		await glyphLayer(picture.glyph, look.glyph, size, { x: center.x - side / 2, y: center.y - side / 2, side }),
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

/** Draws a picture. Only the avatar of an image logo waits on anything. */
export async function drawMenuBarPicture(picture: MenuBarPicture): Promise<MenuBarPixels> {
	switch (picture.kind) {
		case "avatar":
			return drawAvatar(picture);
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
