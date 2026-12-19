import { FileWarning } from "lucide-react";
import { useEffect, useState } from "react";
import { LoadingStatus, PanelStatus } from "@/components/common/PanelStatus";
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

/** How long a frame has to load before the sentence takes the loading
 * state's place anyway: WebKitGTK fires no load event for a PDF frame. Well
 * past the 2.3 s a first PDF took to load in a busy WKWebView, so a slow load
 * that is still coming never shows the sentence. */
const PDF_FRAME_SETTLE_MS = 6_000;

/** The source once its frame has loaded or had {@link PDF_FRAME_SETTLE_MS}
 * to, whichever comes first. */
function useSettledFrame(source: string | undefined) {
	const [settled, setSettled] = useState<string>();
	useEffect(() => {
		if (!source) return;
		const timer = setTimeout(() => setSettled(source), PDF_FRAME_SETTLE_MS);
		return () => clearTimeout(timer);
	}, [source]);
	return { settled: source !== undefined && settled === source, onLoad: () => setSettled(source) };
}

/** A PDF in a frame over the sentence that says it cannot be displayed. A
 * presented file loads from its stream, inline bytes from a blob URL: the
 * desktop Content Security Policy lets a frame load both but never a data:
 * URI, and in WKWebView an `<object>` with a blob: URL draws nothing under
 * that policy (#2654).
 *
 * The system viewer paints over the sentence when it shows the file. A frame
 * that draws nothing stays transparent, so the sentence shows through instead
 * of an empty area. Until the frame has settled the loading state sits there
 * instead, so the sentence doesn't flash before a page. A frame whose
 * color-scheme differs from its document's paints an opaque canvas; the
 * viewers' documents are light, so the frame is too. */
export function PdfFileBody({
	file,
}: {
	file: Pick<FileContent, "name" | "stream" | "mime" | "content" | "truncated">;
}) {
	const streamed = file.stream ? fileMediaSource(file) : undefined;
	// A cut-off or empty PDF has nothing a viewer can draw.
	const viewable = streamed !== undefined || (!file.truncated && file.content !== "");
	const inline = useBlobUrl(streamed || !viewable ? undefined : file.content, "application/pdf");
	const source = streamed ?? inline;
	const frame = useSettledFrame(source);
	return (
		<div className="relative min-h-0 flex-1">
			<div className="absolute inset-0" aria-hidden={source ? true : undefined}>
				{!viewable || frame.settled ? (
					<PanelStatus>
						<FileWarning className="size-6" />
						<p>{t("panels.fileViewer.pdfNotDisplayable")}</p>
					</PanelStatus>
				) : (
					<LoadingStatus />
				)}
			</div>
			{source ? (
				<iframe
					key={source}
					title={file.name}
					src={source}
					onLoad={frame.onLoad}
					className="relative block size-full border-0 [color-scheme:light]"
				/>
			) : null}
		</div>
	);
}
