/**
 * Synthetic pictures for the phone's design-QA harness: a gradient in one of
 * a few hues with a few light bars, like a screenshot of a screen with text.
 */

const HUES = [212, 28, 148, 280, 350, 90];

/** The `index`th synthetic picture, `width` × `height`. */
export function paintPicture(index: number, width: number, height: number): HTMLCanvasElement {
	const canvas = document.createElement("canvas");
	canvas.width = width;
	canvas.height = height;
	const context = canvas.getContext("2d")!;
	const hue = HUES[index % HUES.length];
	const fill = context.createLinearGradient(0, 0, width, height);
	fill.addColorStop(0, `hsl(${hue} 45% 62%)`);
	fill.addColorStop(1, `hsl(${hue + 40} 40% 28%)`);
	context.fillStyle = fill;
	context.fillRect(0, 0, width, height);
	context.fillStyle = "rgb(255 255 255 / 0.85)";
	context.fillRect(width * 0.12, height * 0.18, width * 0.5, height * 0.08);
	context.fillRect(width * 0.12, height * 0.34, width * 0.7, height * 0.05);
	context.fillRect(width * 0.12, height * 0.44, width * 0.6, height * 0.05);
	return canvas;
}

/** The `index`th synthetic picture as a PNG's base64. */
export function picturePng(index: number, width: number, height: number): string {
	return paintPicture(index, width, height).toDataURL("image/png").slice("data:image/png;base64,".length);
}
