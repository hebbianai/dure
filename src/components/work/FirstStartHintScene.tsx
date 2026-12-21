import { Check, MessageSquare, MousePointer2, SquarePen } from "lucide-react";
import {
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { t } from "@/lib/i18n";
import type { FirstStartHint } from "@/lib/onboarding/firstStartHistory";
import "./first-start-hints.css";

const noAction = () => {};

/** Inert HTML using the shared composer. No draft, launch or pairing is live. */
export function FirstStartHintScene({
	step,
	paused,
}: {
	step: FirstStartHint;
	paused: boolean;
}) {
	return (
		<div
			className="first-start-scene"
			data-paused={paused}
			aria-hidden="true"
			inert
		>
			{step === "phone" ? (
				<>
					<div className="first-start-phone">
						<div className="mb-3 font-medium">{t("work.title")}</div>
						<p className="first-start-words border-t border-border pt-2">
							{t("onboarding.firstSteps.scene.question")}
						</p>
					</div>
					<span className="first-start-connected">
						<Check className="size-3" />
						{t("common.connected")}
					</span>
				</>
			) : (
				<div className="first-start-composer">
					<div className="mb-2 flex items-center gap-1.5 px-3 text-xs font-medium">
						{step === "new" ? (
							<SquarePen className="size-3.5" />
						) : (
							<MessageSquare className="size-3.5" />
						)}
						{t(step === "new" ? "work.new.title" : "work.title")}
					</div>
					{step === "reply" && (
						<p className="mb-2 px-3 text-xs">
							{t("onboarding.firstSteps.scene.question")}
						</p>
					)}
					<ChatComposerShell
						onSubmit={noAction}
						input={{
							value: t(
								step === "new"
									? "onboarding.firstSteps.scene.note"
									: "onboarding.firstSteps.scene.reply",
							),
							onValueChange: noAction,
							readOnly: true,
							tabIndex: -1,
						}}
						action={<ChatComposerSendButton disabled={false} />}
					/>
					<MousePointer2 className="first-start-pointer" />
				</div>
			)}
		</div>
	);
}
