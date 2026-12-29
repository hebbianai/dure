import { createRoot } from "react-dom/client";
import { ChatComposerDictationButton, ChatComposerDictationLine } from "@/components/agents/chat/ChatComposerDictation";
import { CHAT_COMPOSER_BOX, ChatComposerSendButton } from "@/components/agents/chat/ChatComposerShell";
import type { Dictation } from "@/components/agents/chat/useDictation";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import "@/index.css";

// Freeze a slow reading for ui:capture without recording audio or fetching a model.
const scene = new URLSearchParams(location.search).get("scene") ?? "download";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const dictation: Dictation = {
	available: true,
	canToggle: false,
	phase: "reading",
	open: false,
	cancellable: true,
	slow: true,
	status: {
		model: "ready",
		modelBytes: 190_085_487,
		onGraphicsChip: false,
		receivedBytes: 0,
		downloadFailure: null,
		recording: null,
		level: 0,
		ended: null,
		fasterModel: {
			id: "whisper-base-q5_1",
			bytes: 59_707_625,
			installed: scene.startsWith("installed"),
		},
	},
	toggle() {},
	download() {},
	cancel() {},
	chooseFasterModel() {},
};

createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="grid h-screen items-center bg-surface-terminal px-4 text-foreground">
			<div className={CHAT_COMPOSER_BOX}>
				<ChatComposerDictationLine dictation={dictation} />
				<div className="min-h-7 px-1 py-1 text-muted-foreground">{t("agents.chat.composerPlaceholder")}</div>
				<div className="flex justify-end gap-1">
					<ChatComposerDictationButton dictation={dictation} />
					<ChatComposerSendButton disabled={false} />
				</div>
			</div>
		</div>
	</TooltipProvider>,
);
