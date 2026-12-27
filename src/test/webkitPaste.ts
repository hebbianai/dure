/** A file as a paste event carries it. */
export interface PastedFile {
	readonly name: string;
	readonly type: string;
	readonly size: number;
	arrayBuffer(): Promise<ArrayBuffer>;
}

export function pastedFile(name: string, type: string, bytes: readonly number[]): PastedFile {
	return { name, type, size: bytes.length, arrayBuffer: async () => new Uint8Array(bytes).buffer };
}

/** A paste event's `clipboardData` as the system WebKit delivers it (read
 * on macOS 27, #2871): copied files are listed only as `Files`, before any
 * words; a cell or a web page brings its words with a picture of them. */
export function webkitClipboard({
	files = [],
	data = {},
}: {
	files?: readonly PastedFile[];
	data?: Readonly<Record<string, string>>;
}) {
	const words = Object.keys(data);
	return {
		types: [...(files.length > 0 ? ["Files"] : []), ...words],
		files,
		items: [
			...words.map((type) => ({ kind: "string", type })),
			...files.map((file) => ({ kind: "file", type: file.type, getAsFile: () => file })),
		],
		getData: (format: string) => data[format] ?? "",
	};
}

const PICTURE_BYTES = [0x41, 0x42, 0x43]; // "QUJD" in base64

/** A picture pasted alone, such as a screenshot: WebKit names it image.png. */
export function pastedPicture(arrayBuffer = async () => new Uint8Array(PICTURE_BYTES).buffer) {
	return {
		clipboardData: webkitClipboard({
			files: [{ name: "image.png", type: "image/png", size: PICTURE_BYTES.length, arrayBuffer }],
		}),
	};
}

/** The same paste, whose bytes are read once `finish` is called, or can't
 * be read once `fail` is. */
export function pastedPictureLater() {
	let settle!: (bytes: ArrayBuffer | null) => void;
	const bytes = new Promise<ArrayBuffer | null>((resolve) => {
		settle = resolve;
	}).then((read) => {
		if (!read) throw new DOMException("The I/O read operation failed.", "NotReadableError");
		return read;
	});
	return {
		paste: pastedPicture(() => bytes),
		finish: () => settle(new Uint8Array(PICTURE_BYTES).buffer),
		fail: () => settle(null),
	};
}
