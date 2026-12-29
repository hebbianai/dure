import { mediaTypeForFileName } from "@/lib/files/externalFileDrop";

/** Image MIME types the desktop WebView draws into small composer previews. */
const DRAWN_MEDIA_TYPES = new Set([
	"image/png",
	"image/jpeg",
	"image/gif",
	"image/webp",
]);

/** The small picture's long side, in pixels: twice what the composer file row shows. */
const SMALL_PICTURE_EDGE = 256;

/** How many small pictures one cache keeps: more than the files of a few
 * drafts. Each thumbnail is a few kilobytes. */
const SMALL_PICTURE_CACHE_LIMIT = 24;

/** Full-hash threshold for base64 payloads (~196 KB). Larger payloads hash
 * head, tail, and evenly spaced windows so keying never stalls the UI thread. */
const FULL_HASH_LIMIT = 262_144;
const EDGE_SAMPLE_CHARS = 4_096;
const MIDDLE_WINDOW_COUNT = 64;
const MIDDLE_WINDOW_CHARS = 256;

/** Minimal attachment shape accepted by the composer thumbnail helpers. */
export interface DraftAttachmentPictureSource {
	readonly fileName: string;
	readonly mediaType?: string;
	readonly dataB64?: string;
	readonly path?: string;
	readonly received?: boolean;
}

/** How one draft attachment's thumbnail bytes are obtained, or null when the
 * attachment stays a filename chip. */
type DraftAttachmentPicturePlan =
	| {
			readonly kind: "inline";
			readonly key: string;
			readonly dataB64: string;
			readonly mediaType: string;
	  }
	| {
			readonly kind: "chat_attachment_path";
			readonly key: string;
			readonly path: string;
	  };

function normalizeMediaType(mediaType: string | undefined): string {
	if (!mediaType) return "";
	return mediaType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
}

/** Drawable image MIME type for a draft attachment, checking explicit
 * `mediaType` first and falling back to `fileName` when `mediaType` is absent,
 * empty, or generic `application/octet-stream`. */
export function pictureMediaType(file: {
	readonly fileName: string;
	readonly mediaType?: string;
}): string | undefined {
	const declared = normalizeMediaType(file.mediaType);
	if (declared && declared !== "application/octet-stream") {
		return DRAWN_MEDIA_TYPES.has(declared) ? declared : undefined;
	}
	const inferred = mediaTypeForFileName(file.fileName);
	return DRAWN_MEDIA_TYPES.has(inferred) ? inferred : undefined;
}

/** A small picture of an image file, as a `data:` URL, or undefined where the
 * page cannot draw one: the file then shows by its name, as any file. Never
 * throws. */
export async function smallPicture(
	dataB64: string,
	mediaType: string,
): Promise<string | undefined> {
	const normalized = normalizeMediaType(mediaType);
	if (
		!dataB64 ||
		!DRAWN_MEDIA_TYPES.has(normalized) ||
		typeof document === "undefined"
	) {
		return undefined;
	}
	const image = new Image();
	if (typeof image.decode !== "function") return undefined;
	image.src = `data:${normalized};base64,${dataB64}`;
	try {
		await image.decode();
	} catch {
		return undefined;
	}
	const long = Math.max(image.naturalWidth, image.naturalHeight);
	if (long <= 0) return undefined;
	const scale = Math.min(1, SMALL_PICTURE_EDGE / long);
	const canvas = document.createElement("canvas");
	canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
	canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
	const context = canvas.getContext("2d");
	if (!context) return undefined;
	try {
		context.imageSmoothingQuality = "high";
		context.drawImage(image, 0, 0, canvas.width, canvas.height);
		return canvas.toDataURL("image/png");
	} catch {
		return undefined;
	}
}

/** Bounded LRU store of ready small pictures, keyed by opaque string id. */
interface SmallPictureCache {
	/** Counts its changes, for a view that follows it. */
	version(): number;
	of(id: string): string | undefined;
	keep(id: string, picture: string): void;
	drop(id: string): void;
	clear(options?: { notify?: boolean }): void;
	subscribe(changed: () => void): () => void;
}

export function createSmallPictureCache(
	limit = SMALL_PICTURE_CACHE_LIMIT,
): SmallPictureCache {
	const maxEntries = Math.max(1, limit);
	const kept = new Map<string, string>();
	const listeners = new Set<() => void>();
	let version = 0;
	const tell = () => {
		version += 1;
		for (const changed of listeners) changed();
	};
	return {
		version: () => version,
		of: (id) => kept.get(id),
		keep(id, picture) {
			kept.delete(id);
			kept.set(id, picture);
			// The oldest go first: a `Map` keeps the order its keys came in.
			for (const oldest of kept.keys()) {
				if (kept.size <= maxEntries) break;
				kept.delete(oldest);
			}
			tell();
		},
		drop(id) {
			if (kept.delete(id)) tell();
		},
		clear({ notify = true } = {}) {
			if (kept.size === 0) return;
			kept.clear();
			if (notify) tell();
		},
		subscribe(changed) {
			listeners.add(changed);
			return () => listeners.delete(changed);
		},
	};
}

function hashRange(
	text: string,
	start: number,
	end: number,
	seedA: number,
	seedB: number,
): [number, number] {
	let a = seedA;
	let b = seedB;
	for (let index = start; index < end; index += 1) {
		const code = text.charCodeAt(index);
		a = Math.imul(a ^ code, 0x01000193) >>> 0;
		b = Math.imul(b ^ (code + index), 0x85ebca6b) >>> 0;
	}
	return [a, b];
}

/** Compact content fingerprint for `dataB64` so the LRU cache never retains
 * multi-megabyte base64 strings as keys. */
function fingerprintBase64(dataB64: string): string {
	const length = dataB64.length;
	let a = 0x811c9dc5 ^ length;
	let b = 0x9e3779b9 ^ length;
	if (length <= FULL_HASH_LIMIT) {
		[a, b] = hashRange(dataB64, 0, length, a, b);
	} else {
		[a, b] = hashRange(dataB64, 0, EDGE_SAMPLE_CHARS, a, b);
		const middleStart = EDGE_SAMPLE_CHARS;
		const middleSpan = length - EDGE_SAMPLE_CHARS * 2 - MIDDLE_WINDOW_CHARS;
		for (let window = 0; window < MIDDLE_WINDOW_COUNT; window += 1) {
			const start =
				middleStart +
				Math.floor(
					(middleSpan * window) / Math.max(1, MIDDLE_WINDOW_COUNT - 1),
				);
			[a, b] = hashRange(dataB64, start, start + MIDDLE_WINDOW_CHARS, a, b);
		}
		[a, b] = hashRange(dataB64, length - EDGE_SAMPLE_CHARS, length, a, b);
	}
	return `${length}:${a.toString(16)}:${b.toString(16)}`;
}

const inlineKeyMemo = new WeakMap<
	object,
	{ readonly mediaType: string; readonly length: number; readonly key: string }
>();

function inlinePictureKey(
	file: object,
	mediaType: string,
	dataB64: string,
): string {
	const memoized = inlineKeyMemo.get(file);
	if (
		memoized &&
		memoized.mediaType === mediaType &&
		memoized.length === dataB64.length
	) {
		return memoized.key;
	}
	const key = `inline:${mediaType}:${fingerprintBase64(dataB64)}`;
	inlineKeyMemo.set(file, { mediaType, length: dataB64.length, key });
	return key;
}

/** Matches `canPreviewAttachment` in `messageImages.ts`: refuses Windows UNC
 * shares and device paths while allowing POSIX paths and verbatim drive paths. */
function isSafeLocalAttachmentPath(path: string): boolean {
	if (!path) return false;
	if (/^[\\/]{2}/.test(path) && !/^\\\\\?\\[A-Za-z]:\\/.test(path)) {
		return false;
	}
	return true;
}

/** Resolves how a draft attachment's thumbnail should be produced, or null when
 * it is not a previewable image. */
export function draftAttachmentPicturePlan(
	file: DraftAttachmentPictureSource,
): DraftAttachmentPicturePlan | null {
	const mediaType = pictureMediaType(file);
	if (!mediaType) return null;
	if (typeof file.dataB64 === "string" && file.dataB64.length > 0) {
		return {
			kind: "inline",
			key: inlinePictureKey(file, mediaType, file.dataB64),
			dataB64: file.dataB64,
			mediaType,
		};
	}
	if (
		!file.received &&
		typeof file.path === "string" &&
		isSafeLocalAttachmentPath(file.path)
	) {
		return {
			kind: "chat_attachment_path",
			key: `path:${file.path}`,
			path: file.path,
		};
	}
	return null;
}

interface DraftAttachmentPictureStoreOptions {
	limit?: number;
	decode?: (dataB64: string, mediaType: string) => Promise<string | undefined>;
	readPath?: (
		path: string,
	) => Promise<{ mime: string; dataB64: string } | undefined>;
}

/** Stateful thumbnail resolver for one composer instance: deduplicates
 * concurrent decodes, remembers undecodable keys so re-renders never loop, and
 * bounds retained thumbnails to `limit`. */
export interface DraftAttachmentPictureStore {
	version(): number;
	subscribe(changed: () => void): () => void;
	pictureOf(file: DraftAttachmentPictureSource): string | undefined;
	ensure(files: readonly DraftAttachmentPictureSource[]): void;
	clear(): void;
}

export function createDraftAttachmentPictureStore({
	limit = SMALL_PICTURE_CACHE_LIMIT,
	decode = smallPicture,
	readPath,
}: DraftAttachmentPictureStoreOptions = {}): DraftAttachmentPictureStore {
	const maxEntries = Math.max(1, limit);
	const cache = createSmallPictureCache(maxEntries);
	const inFlight = new Map<string, Promise<void>>();
	const failed = new Set<string>();
	let generation = 0;

	const rememberFailed = (key: string) => {
		failed.delete(key);
		failed.add(key);
		for (const oldest of failed) {
			if (failed.size <= maxEntries) break;
			failed.delete(oldest);
		}
	};

	return {
		version: cache.version,
		subscribe: cache.subscribe,
		pictureOf(file) {
			const plan = draftAttachmentPicturePlan(file);
			return plan ? cache.of(plan.key) : undefined;
		},
		ensure(files) {
			for (const file of files) {
				const plan = draftAttachmentPicturePlan(file);
				if (!plan) continue;
				if (
					cache.of(plan.key) !== undefined ||
					inFlight.has(plan.key) ||
					failed.has(plan.key)
				) {
					continue;
				}
				if (plan.kind === "chat_attachment_path" && !readPath) continue;
				const currentGeneration = generation;
				const task = (async () => {
					if (plan.kind === "inline") {
						return decode(plan.dataB64, plan.mediaType);
					}
					if (!readPath) return undefined;
					const image = await readPath(plan.path);
					if (!image) return undefined;
					const resolvedType = pictureMediaType({
						fileName: file.fileName,
						mediaType: image.mime,
					});
					if (!resolvedType || !image.dataB64) return undefined;
					return decode(image.dataB64, resolvedType);
				})()
					.catch(() => undefined)
					.then((picture) => {
						if (generation !== currentGeneration) return;
						inFlight.delete(plan.key);
						if (picture) {
							cache.keep(plan.key, picture);
						} else {
							rememberFailed(plan.key);
						}
					});
				inFlight.set(plan.key, task);
			}
		},
		clear() {
			generation += 1;
			inFlight.clear();
			failed.clear();
			cache.clear({ notify: false });
		},
	};
}
