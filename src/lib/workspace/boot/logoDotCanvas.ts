import { dureMarkSvgDataUrl } from "@/lib/ui/dureMark";
import {
	advancePulses,
	createDotFrame,
	DOT_FIELD,
	type DotPulse,
	dotFrame,
	sampleDotField,
} from "./logoDotField";

const APPEARANCE_MS = 6000;

/** The existing boot/website dot animation, shared by the app's empty views. */
export function installLogoDotCanvas(
	canvas: HTMLCanvasElement,
	options: {
		now?: () => number;
		reducedMotion?: boolean;
		paused?: boolean;
		/** A coarser, stronger field keeps the same mark legible in a small view. */
		compact?: boolean;
		/** Empty views play one pulse and retain their last frame. */
		playOnce?: boolean;
	} = {},
) {
	const doc = canvas.ownerDocument;
	const win = doc.defaultView as Window;
	const now = options.now ?? (() => performance.now());
	const media =
		typeof win.matchMedia === "function"
			? win.matchMedia("(prefers-reduced-motion: reduce)")
			: undefined;
	const reduced = () => options.reducedMotion ?? media?.matches ?? false;
	const size = DOT_FIELD.size;
	canvas.width = canvas.height = size;
	let paused = options.paused ?? false;
	let disposed = false;
	let frame = 0;
	let restart = () => {};
	const image = doc.createElement("img");
	image.onload = () => {
		if (disposed) return;
		const offscreen = doc.createElement("canvas");
		offscreen.width = offscreen.height = size;
		const sampler = offscreen.getContext("2d");
		const context = canvas.getContext("2d");
		if (!sampler || !context) return;
		sampler.drawImage(image, 0, 0, size, size);
		const coverage = sampler.getImageData(0, 0, size, size).data;
		const dots = sampleDotField(
			(x, y) => coverage[((y | 0) * size + (x | 0)) * 4 + 3] / 255,
			size,
			DOT_FIELD.pitch * (options.compact ? 2 : 1),
		);
		const pulses: DotPulse[] = [];
		const out = createDotFrame(dots.length);
		let ink = win.getComputedStyle(canvas).color;
		let ticks = 0;
		const startedAt = now();
		let renderedAt = startedAt;
		let finished = false;
		let nextPulseAt = startedAt + 600;
		const paint = (t: number) => {
			context.clearRect(0, 0, size, size);
			context.fillStyle = ink;
			dotFrame(dots, pulses, t, out);
			for (let i = 0; i < dots.length; i += 1) {
				context.globalAlpha = out.alpha[i] * (options.compact ? 2 : 1);
				context.beginPath();
				context.arc(
					dots[i].x,
					dots[i].y,
					out.radius[i] * (options.compact ? 2.5 : 1),
					0,
					Math.PI * 2,
				);
				context.fill();
			}
			context.globalAlpha = 1;
		};
		const tick = (t: number) => {
			if (disposed || paused || doc.hidden || reduced() || finished) return;
			if (options.playOnce && t - startedAt >= APPEARANCE_MS) {
				finished = true;
				return;
			}
			if (ticks++ % 30 === 0) ink = win.getComputedStyle(canvas).color;
			nextPulseAt = advancePulses(pulses, dots, t, nextPulseAt, size);
			if (options.playOnce && pulses.length > 0)
				nextPulseAt = Number.POSITIVE_INFINITY;
			renderedAt = t;
			paint(t / 1000);
			frame = win.requestAnimationFrame(tick);
		};
		restart = () => {
			win.cancelAnimationFrame(frame);
			if (disposed) return;
			ink = win.getComputedStyle(canvas).color;
			if (reduced()) pulses.length = 0;
			if (options.playOnce && now() - startedAt >= APPEARANCE_MS)
				finished = true;
			paint(reduced() ? 0 : (finished ? renderedAt : now()) / 1000);
			if (!finished && !paused && !doc.hidden && !reduced())
				frame = win.requestAnimationFrame(tick);
		};
		restart();
	};
	const refresh = () => restart();
	doc.addEventListener("visibilitychange", refresh);
	media?.addEventListener("change", refresh);
	const appearance = new MutationObserver(refresh);
	appearance.observe(doc.documentElement, {
		attributes: true,
		attributeFilter: ["class", "style"],
	});
	image.src = dureMarkSvgDataUrl(size);
	return {
		setPaused(value: boolean) {
			paused = value;
			restart();
		},
		dispose() {
			disposed = true;
			image.onload = null;
			win.cancelAnimationFrame(frame);
			doc.removeEventListener("visibilitychange", refresh);
			media?.removeEventListener("change", refresh);
			appearance.disconnect();
		},
	};
}
