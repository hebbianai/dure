import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import {
	createDraftAttachmentPictureStore,
	type DraftAttachmentPictureSource,
	type DraftAttachmentPictureStore,
} from "@/lib/files/draftAttachmentPictures";
import { isTauri } from "@/lib/ipc/core";
import { type InlineImage, readChatAttachment } from "@/lib/ipc/system";

/** Keeps small thumbnail previews for a composer's draft image attachments.
 * Returns a `pictureOf` callback for `ChatComposerAttachments`: ready
 * thumbnails resolve to bounded `data:` URLs while non-images and
 * undecodable files resolve to `undefined` and stay filename chips. */
export function useDraftAttachmentPictures<
	T extends DraftAttachmentPictureSource,
>(
	attachments: readonly T[],
	options?: {
		readPath?: (path: string) => Promise<InlineImage>;
	},
): (file: T) => string | undefined {
	const readPathRef = useRef(options?.readPath);
	readPathRef.current = options?.readPath;
	const storeRef = useRef<DraftAttachmentPictureStore | null>(null);
	if (!storeRef.current) {
		storeRef.current = createDraftAttachmentPictureStore({
			readPath: (path) => {
				const reader = readPathRef.current;
				if (reader) return reader(path);
				if (typeof isTauri !== "function" || !isTauri()) {
					return Promise.reject(new Error("chat_attachment_unavailable"));
				}
				return readChatAttachment(path);
			},
		});
	}
	const store = storeRef.current;
	const version = useSyncExternalStore(store.subscribe, store.version);
	useEffect(() => {
		store.ensure(attachments);
	}, [store, attachments]);
	useEffect(
		() => () => {
			store.clear();
		},
		[store],
	);
	return useCallback(
		(file: T) => {
			void version;
			return store.pictureOf(file);
		},
		[store, version],
	);
}
