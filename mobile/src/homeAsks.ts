/** What a computer itself asks the person on home, and this phone's answers:
 * a server's key (#1787), and whether a folder may be trusted (#3460). */

import type { ApprovalGate } from "./approvalGate";
import { visiblePath } from "@/lib/ui/visibleText";
import { createHomeAnswering } from "./homeAsk";
import { homeFolderQuestion } from "./homeFolderQuestion";
import { homeKeyAsk } from "./homeKeyAskAnswer";
import { t } from "./i18n";
import type { OwnerGatePort } from "./ownerGate";

type OwnerWords = Required<Pick<OwnerGatePort, "reason" | "unavailable" | "cancelled" | "failed">>;

export interface HomeAsksPort {
	/** The answers changed: home draws again. */
	changed(): void;
	/** The approval sheet, by the person's setting. */
	approvalGate(): ApprovalGate;
	/** The owner's sheet, whatever the setting, in these words. It passes no
	 * phone that can't check its owner. */
	owner(words: OwnerWords): ApprovalGate;
	/** Says what an answer did, in passing. */
	report(text: string): void;
	/** The computer should be read again. */
	readAgain(): void;
}

const words = (ask: string): OwnerWords => ({
	reason: `${ask}.ownerReason`,
	unavailable: `${ask}.noOwnerCheck`,
	cancelled: `${ask}.ownerCancelled`,
	failed: `${ask}.ownerFailed`,
});

export function createHomeAsks(port: HomeAsksPort) {
	const passing = (ask: string) => ({
		changed: port.changed,
		approvalGate: port.approvalGate,
		ownerGate: () => port.owner(words(ask)),
		readAgain: port.readAgain,
	});
	const folder = homeFolderQuestion(({ question }) => {
		// Nobody was asked to trust the folder of a start that can't go on.
		if (question.account_gone) return;
		const { schedule, agent_name: agent } = question;
		const folder = visiblePath(question.folder);
		port.report(
			schedule
				? t("home.folderAsk.schedulePaused", { schedule, folder })
				: question.moves
					? t("home.folderAsk.notMoved", {
							agent,
							provider: question.provider_name ?? question.provider_id,
							folder,
						})
					: t("home.folderAsk.notStarted", { agent, folder }),
		);
	});
	return {
		keys: createHomeAnswering(homeKeyAsk, passing("home.keyAsk")),
		folders: createHomeAnswering(folder, passing("home.folderAsk")),
	};
}
