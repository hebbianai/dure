// A file that came with a message (#2651), opened from its chip: in the app's
// file window when that shows its kind, or in the system player when
// explicitly requested for a video. Any other kind is saved to Downloads and shown in its folder,
// never opened: a file an agent sent could otherwise run with one click. It is
// shown only: an edit would change this computer's copy, never the sender's.
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { presentLocalFile } from "@/lib/files/localFilePresentation";
import { openReceivedVideo, saveReceivedFile } from "@/lib/ipc/system";
import { bytesToBase64 } from "@/lib/platform/base64";

/** Puts `bytes`, named `name`, in front of the person. */
export async function showReceivedFile(name: string, bytes: Uint8Array, target?: "default"): Promise<void> {
	const file = { fileName: name, dataB64: bytesToBase64(bytes) };
	if (target === "default") return openReceivedVideo(file);
	const saved = await saveReceivedFile(file);
	if (saved.kind === "binary") await revealItemInDir(saved.path);
	else await presentLocalFile(saved.path, undefined, { readOnly: true });
}
