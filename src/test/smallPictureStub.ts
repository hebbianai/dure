import { vi } from "vitest";

/** Stubs jsdom's missing `Image.decode` and `<canvas>` 2D context so composer
 * tests can verify `smallPicture()` thumbnail rendering without leaking mocks
 * to neighboring tests. Call `restore()` in a `finally` block or `afterEach`. */
export function stubSmallPictureDrawing(
	resolveSize: (src: string) => [number, number] | Error = () => [640, 480],
) {
	const previousImage = globalThis.Image;
	const decoded: string[] = [];
	const drawImage = vi.fn();

	class StubImage {
		src = "";
		naturalWidth = 0;
		naturalHeight = 0;
		async decode() {
			const outcome = resolveSize(this.src);
			if (outcome instanceof Error) throw outcome;
			decoded.push(this.src);
			[this.naturalWidth, this.naturalHeight] = outcome;
		}
	}

	globalThis.Image = StubImage as unknown as typeof Image;
	const getContextSpy = vi
		.spyOn(HTMLCanvasElement.prototype, "getContext")
		.mockReturnValue({ drawImage } as never);
	const toDataURLSpy = vi
		.spyOn(HTMLCanvasElement.prototype, "toDataURL")
		.mockImplementation(function (this: HTMLCanvasElement) {
			return `data:image/png;base64,thumb-${decoded[decoded.length - 1] ?? ""}-${this.width}x${this.height}`;
		});

	return {
		decoded,
		drawImage,
		restore() {
			globalThis.Image = previousImage;
			getContextSpy.mockRestore();
			toDataURLSpy.mockRestore();
		},
	};
}
