import { useEffect, useState } from "react";
import { fileMediaSource } from "@/lib/files/presentedMedia";
import { t } from "@/lib/i18n";
import type { FileContent } from "@/lib/ipc/files";
import { base64ToBytes } from "@/lib/platform/base64";

/** A blob URL of `base64` while it is shown, revoked when it changes or the
 * body unmounts. */
function useBlobUrl(base64: string | undefined, type: string): string | undefined {
	const [blob, setBlob] = useState<{ base64: string; url: string }>();
	useEffect(() => {
		if (base64 === undefined) return;
		const url = URL.createObjectURL(new Blob([base64ToBytes(base64)], { type }));
		setBlob({ base64, url });
		return () => URL.revokeObjectURL(url);
	}, [base64, type]);
	return blob && blob.base64 === base64 ? blob.url : undefined;
}

/** A PDF in an `<object>`. A presented file loads from its stream; inline bytes
 * load from a blob URL, because the desktop Content Security Policy lets an
 * object load blob: URLs and the stream but never data: URIs. */
export function PdfFileBody({ file }: { file: Pick<FileContent, "stream" | "mime" | "content"> }) {
	const streamed = file.stream ? fileMediaSource(file) : undefined;
	const inline = useBlobUrl(streamed ? undefined : file.content, "application/pdf");
	const source = streamed ?? inline;
	if (!source) return null;
	return (
		<object data={source} type="application/pdf" className="h-full w-full">
			<p className="p-4 text-sm text-muted-foreground">
				{t("panels.fileViewer.pdfNotDisplayable")}
			</p>
		</object>
	);
}
