/**
 * The boot splash: the logo dot field over the window from the first moment
 * the document exists until the window's content has painted.
 *
 * This runs from index.html ahead of the app bundle, because the wait it
 * covers *is* the app bundle — a cold start spends most of its blank time
 * before React has anything to mount. So there is no React here, no store, no
 * stylesheet: the layer is built with inline styles, the theme is read from the
 * persisted store JSON with the same rule the app applies later, and the ink
 * is `var(--foreground, CanvasText)` — the system text colour until index.css
 * arrives, the foreground token from then on.
 *
 * It sits BEHIND the app (z-index -1, before #root): whatever the shell has
 * painted covers it, so it is only ever seen where nothing exists yet, and it
 * shows faintly through the glass sidebar until it leaves. It only appears if
 * boot is actually slow (BOOT_SPLASH.showDelayMs), never blocks input, and
 * leaves on the window content's first paint — the workspace's in a workspace
 * window, the root's in any other — announced through
 * WINDOW_CONTENT_PAINTED_EVENT (windowBootState). Until then it repaints every
 * frame, even fully covered, so a window must not leave that unannounced.
 * Under reduced motion the field is drawn once, still, and the exit is a cut.
 */
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import { resolveDarkAppearance } from "@/lib/theme/themeAppearance";
import { BOOT_THEME_STORAGE_KEY } from "./bootThemeHint";
import { installLogoDotCanvas } from "./logoDotCanvas";
import {
	BOOT_SPLASH,
	type BootSplashPhase,
	bootSplashPhase,
} from "@/lib/workspace/boot/logoDotField";
import { WINDOW_CONTENT_PAINTED_EVENT } from "@/lib/workspace/boot/windowBootState";

export const BOOT_SPLASH_ID = "dure-boot-splash";

export interface BootSplashOptions {
	readonly now?: () => number;
	readonly storage?: Pick<Storage, "getItem"> | null;
	readonly reducedMotion?: boolean;
	readonly systemDark?: boolean;
}

export interface BootSplashHandle {
	/** The window's content has painted; leave the way the phase policy says. */
	dismiss(): void;
	/** Tear everything down at once (tests, hot reload). */
	dispose(): void;
	phase(): BootSplashPhase;
}

/** The saved theme preference, read from the tiny boot hint first (<= 6 bytes)
 * and falling back to legacy `agent-ide` JSON before first migration. */
export function savedThemePreference(
	storage: Pick<Storage, "getItem"> | null,
): unknown {
	try {
		const hint = storage?.getItem(BOOT_THEME_STORAGE_KEY);
		if (hint === "light" || hint === "dark" || hint === "system") return hint;
		const raw = storage?.getItem(DURABLE_APP_STORE_NAME);
		if (!raw) return undefined;
		const value = JSON.parse(raw) as {
			state?: { uiPrefs?: { theme?: unknown } };
		};
		return value?.state?.uiPrefs?.theme;
	} catch {
		return undefined;
	}
}

const prefersReducedMotion = (win: Window) =>
	typeof win.matchMedia === "function" &&
	win.matchMedia("(prefers-reduced-motion: reduce)").matches;

const prefersDarkScheme = (win: Window) =>
	typeof win.matchMedia === "function" &&
	win.matchMedia("(prefers-color-scheme: dark)").matches;

export function installBootSplash(
	doc: Document,
	options: BootSplashOptions = {},
): BootSplashHandle {
	const win = doc.defaultView as Window;
	const now = options.now ?? (() => performance.now());
	const reducedMotion = options.reducedMotion ?? prefersReducedMotion(win);
	const storage =
		options.storage === undefined ? safeLocalStorage(win) : options.storage;

	// Appearance first, before any pixel: the same class useRootDarkClass will
	// set once the store hydrates, so the shell does not flash the other mode.
	const dark = resolveDarkAppearance(
		savedThemePreference(storage),
		options.systemDark ?? prefersDarkScheme(win),
	);
	doc.documentElement.classList.toggle("dark", dark);
	// CanvasText follows color-scheme; index.css owns it once loaded, so this
	// inline value is cleared when the splash leaves.
	doc.documentElement.style.colorScheme = dark ? "dark" : "light";

	const startedAt = now();
	let paintedAt: number | null = null;
	let layer: HTMLElement | null = null;
	let stopField = () => {};
	let showTimer: number | undefined;
	let fadeTimer: number | undefined;
	let disposed = false;

	const phase = () =>
		bootSplashPhase({
			startedAtMs: startedAt,
			paintedAtMs: paintedAt,
			nowMs: now(),
			reducedMotion,
		});

	const teardown = () => {
		if (disposed) return;
		disposed = true;
		win.clearTimeout(showTimer);
		win.clearTimeout(fadeTimer);
		stopField();
		layer?.remove();
		layer = null;
		doc.documentElement.style.removeProperty("color-scheme");
		doc.removeEventListener(WINDOW_CONTENT_PAINTED_EVENT, onPainted);
	};

	const show = () => {
		if (disposed || layer || phase() !== "visible") return;
		layer = doc.createElement("div");
		layer.id = BOOT_SPLASH_ID;
		layer.setAttribute("aria-hidden", "true");
		layer.dataset.bootSplashPhase = "visible";
		// z-index -1 paints below every in-flow child of body, i.e. below #root:
		// pane cards are opaque and simply cover it; the glass shell tints it.
		layer.style.cssText =
			"position:fixed;inset:0;z-index:-1;display:flex;align-items:center;justify-content:center;" +
			"pointer-events:none;user-select:none;opacity:1;" +
			(reducedMotion
				? ""
				: `transition:opacity ${BOOT_SPLASH.fadeMs}ms ease-out;`);
		const canvas = doc.createElement("canvas");
		canvas.style.cssText =
			"width:clamp(180px,26vw,336px);height:auto;aspect-ratio:1/1;opacity:0.6;" +
			"color:var(--foreground, CanvasText);";
		layer.append(canvas);
		doc.body.prepend(layer);
		stopField = installLogoDotCanvas(canvas, { now, reducedMotion }).dispose;
	};

	const dismiss = () => {
		if (disposed) return;
		if (paintedAt === null) paintedAt = now();
		win.clearTimeout(showTimer);
		const next = phase();
		if (next === "done" || !layer) {
			teardown();
			return;
		}
		layer.dataset.bootSplashPhase = "fading";
		layer.style.opacity = "0";
		fadeTimer = win.setTimeout(teardown, BOOT_SPLASH.fadeMs + 16);
	};

	function onPainted() {
		dismiss();
	}

	doc.addEventListener(WINDOW_CONTENT_PAINTED_EVENT, onPainted, { once: true });
	showTimer = win.setTimeout(show, BOOT_SPLASH.showDelayMs + 1);

	return { dismiss, dispose: teardown, phase };
}

function safeLocalStorage(win: Window): Storage | null {
	try {
		return win.localStorage;
	} catch {
		return null;
	}
}
