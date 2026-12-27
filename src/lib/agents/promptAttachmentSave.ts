import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";

/** One draft's saved files, shared by its local/remote persistence routes.
 * Text edits do not change the files. A new destination or different file
 * names, bytes or order requires another save. The draft owner clears this
 * when composition ends; no global cache retains abandoned attachment bytes. */
export function createPromptAttachmentSave() {
	let current:
		| {
				scope: string;
				files: DroppedFilePayload[];
				paths: Promise<string[]>;
		  }
		| undefined;

	return {
		clear() {
			current = undefined;
		},
		save(
			scope: string,
			files: readonly DroppedFilePayload[],
			persist: (files: DroppedFilePayload[]) => Promise<string[]>,
		): Promise<string[]> {
			if (files.length === 0) {
				current = undefined;
				return Promise.resolve([]);
			}
			if (
				current?.scope === scope &&
				current.files.length === files.length &&
				current.files.every(
					(file, index) =>
						file.fileName === files[index].fileName &&
						file.dataB64 === files[index].dataB64,
				)
			)
				return current.paths;

			const snapshot = files.map((file) => ({ ...file }));
			const paths = (() => {
				try {
					return Promise.resolve(persist(snapshot));
				} catch (error) {
					return Promise.reject(error);
				}
			})();
			const saved = {
				scope,
				files: snapshot,
				paths,
			};
			current = saved;
			// Only a successful save is reusable. A retired save's failure must
			// not discard the replacement draft's pending or completed save.
			void saved.paths.catch(() => {
				if (current === saved) current = undefined;
			});
			return saved.paths;
		},
	};
}
