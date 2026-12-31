import { KeyRound } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { FormField } from "@/components/common/FormField";
import { KeptAsker, keptFailed } from "@/components/team/KeptValues";
import { SecretLifetime, SecretTime } from "@/components/team/SecretLifetime";
import { SecretForm } from "@/components/team/SecretForm";
import { TeamInlineNotice, TeamNoticeText } from "@/components/team/TeamNotice";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { IconButton } from "@/components/ui/icon-button";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import { useServerName } from "@/lib/team/keptOfProject";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { secretLabelProblem } from "@/lib/team/askCard";
import type { GivenSecret, KeptChoices, SecretOffer, TeamNotice, TeamOutcome } from "@/lib/team/teamModel";
import { CLOCK } from "@/lib/ui/clockMoment";
import { formatMoment } from "@/lib/ui/moment";
import { settle } from "@/lib/team/teamNotices";

type Preview = TeamOutcome<SecretOffer>;
type Opening = Promise<{ preview: Preview; kept?: KeptChoices }>;

/** A check belongs to one opening. Closing or switching conversation discards it. */
export function WorkGiveSecret({ prepare, kept, refresh }: {
	prepare: () => Promise<Preview>;
	/** What is kept for the agent's project; absent where nothing can be. */
	kept?: () => Promise<KeptChoices>;
	refresh: () => void;
}) {
	const [check, setCheck] = useState<Opening>();
	const open = async () => {
		const [preview, choices] = await Promise.all([settle(prepare), kept?.().catch(() => undefined)]);
		return { preview, kept: choices };
	};
	return (
		<>
			<IconButton title={t("team.secret.sendFirst")} onClick={() => setCheck(open())}>
				<KeyRound aria-hidden="true" />
			</IconButton>
			{check && <GiveSecretDialog check={check} recheck={() => setCheck(open())} readKept={kept} close={() => setCheck(undefined)} refresh={refresh} />}
		</>
	);
}

function giveUntil(deadline?: number) {
	const then = t("team.secret.giveUntilThen");
	if (deadline === undefined) return then;
	const time = formatMoment("dateClock", { month: "short", day: "numeric", ...CLOCK }, deadline);
	return <>
		<span className="@max-[18rem]:hidden">{t("team.secret.giveUntil", { time })}</span>
		<span className="@min-[18rem]:hidden">{then}</span>
	</>;
}

function GiveSecretDialog({ check, recheck, readKept, close, refresh }: {
	check: Opening;
	recheck: () => void;
	readKept?: () => Promise<KeptChoices>;
	close: () => void;
	refresh: () => void;
}) {
	const [preview, setPreview] = useState<Preview>();
	const [kept, setKept] = useState<KeptChoices>();
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const label = useRef<HTMLInputElement>(null);
	const [problem, setProblem] = useState<ReturnType<typeof secretLabelProblem>>("empty");
	useEffect(() => {
		let current = true;
		void check.then((answer) => {
			if (!current) return;
			setBusy(false);
			setPreview(answer.preview);
			setKept(answer.preview.taken && answer.preview.server ? answer.preview.server.kept : answer.kept);
		});
		return () => { current = false; };
	}, [check]);
	const card = preview && !preview.taken && preview.notice.card;
	const pending = preview && !preview.taken && preview.notice.reason === "secret.unknown" && preview.notice.untilMs;
	// The label the agent sees starts as the kept value's, for the person to change.
	const chosen = useCallback((name: string | undefined) => {
		if (!name || !label.current) return;
		label.current.value = name;
		setProblem(undefined);
	}, []);
	const give = async (secret: GivenSecret, deadline?: number) => {
		const value = typeof secret === "string" ? secret : "value" in secret ? secret.value : undefined;
		const name = label.current?.value.trim() ?? "";
		if (!preview?.taken || busy || secretLabelProblem(name)) return;
		if (name === value) {
			if (label.current) label.current.value = "";
			setProblem("empty");
			setNotice({ reason: "secret.label_matches" });
			return;
		}
		setBusy(true);
		const outcome = await settle(() => preview.give(name, secret, deadline));
		refresh();
		setBusy(false);
		if (keptFailed(outcome) && !(preview.server && outcome.notice?.reason === "hosting.kept_moved")) {
			void readKept?.().then(setKept, () => {});
			return outcome;
		}
		// Given and not kept: the dialog stays to say so.
		if (outcome.taken && outcome.notice) setPreview({ taken: false, notice: outcome.notice });
		else if (outcome.taken) close();
		else if (outcome.notice.reason === "unavailable") setPreview({ taken: false, notice: { reason: "secret.unknown" } });
		else setPreview(outcome);
	};
	const serverName = useServerName();
	const server = preview?.taken && preview.server ? { name: serverName(preview.server), login: preview.server.user } : undefined;
	const agent = preview?.taken ? preview.agent : "";
	const recipient = server ? t("team.secret.agentOnServer", { agent, server: server.name }) : agent;
	const fields = (ready: boolean, deadline?: number) => (
		<>
			{preview?.taken && !server && <KeptAsker agent={agent} choices={kept} />}
			<FormField label={t("team.secret.visibleLabel")} error={problem === "long" ? t("team.secret.labelLong") : undefined}>
				<Input
					ref={label}
					disabled={busy}
					autoComplete="off"
					onChange={(event) => {
						setNotice(undefined);
						setProblem(secretLabelProblem(event.target.value));
					}}
				/>
			</FormField>
			<SecretForm label={t("team.secret.value")} off={busy} ready={!problem && ready}
				giveText={ready && deadline === undefined ? undefined : giveUntil(deadline)}
				kept={kept} server={server} keepAs={() => label.current?.value ?? ""} onChosen={chosen}
				give={(secret) => give(secret, deadline)} cancel={close} cancelText={t("common.cancel")} />
			{notice && <TeamInlineNotice notice={notice} />}
		</>
	);
	return (
		<Dialog open onOpenChange={(open) => { if (!open && !busy) close(); }}>
			<DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-sm" showCloseButton={!busy} dismiss={busy ? "none" : "all"}>
				<DialogHeader>
					<DialogTitle>{t("team.secret.sendFirst")}</DialogTitle>
					{!(preview?.taken && preview.clock) && <DialogDescription className="break-words">
						{card ? t("team.secret.checkMessage") : preview?.taken ? t("team.secret.onceFor", { agent: recipient }) : preview ? (
							<TeamNoticeText notice={preview.notice} />
						) : t("common.loading")}
					</DialogDescription>}
				</DialogHeader>
				{pending && <>
					<p className="m-0 text-muted-foreground"><SecretTime words="team.secret.serverPending" atMs={pending} /></p>
					<Button type="button" disabled={busy} onClick={() => {
						setBusy(true);
						recheck();
						refresh();
					}}>{t("common.recheck")}</Button>
				</>}
				{card && (
					<Button type="button" onClick={() => {
						close();
						useChannelsView.getState().goToMessage(card.conversation, card.seq);
					}}>{t("work.side.files.goToMessage")}</Button>
				)}
				{preview?.taken && (preview.clock ? (
					<fieldset disabled={busy} className="flex min-w-0 flex-col gap-3">
						<SecretLifetime clock={preview.clock} scope="offer" agent={recipient}>{fields}</SecretLifetime>
					</fieldset>
				) : fields(true))}
			</DialogContent>
		</Dialog>
	);
}
