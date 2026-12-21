import { useEffect, useState } from "react";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { t } from "@/lib/i18n";
import { peopleRead, type UnnamedSender } from "@/lib/team/teamModel";

/** How long a name may be on its way before words stand for it. */
const NAME_WAIT_MS = 2_000;

const UNNAMED: Record<UnnamedSender, string> = {
	you: "team.personal.you",
	agent: "team.agent.unnamed",
	someone: "team.someone",
};

/** The words for a sender nobody names. */
const unnamedSenderName = (unnamed: UnnamedSender): string => t(UNNAMED[unnamed]);

/** Whether a name that is not held will not come: the people were read and
 * don't say it, or a moment passed without them. What holds a name's place
 * shows only until then, so it never stays. The viewer's own is never
 * waited for: who they are is known at once. */
export function useNameSettled(unnamed: UnnamedSender): boolean {
	const source = useOptionalTeamChannels();
	const read = source !== null && peopleRead(source.snapshot);
	const [waited, setWaited] = useState(false);
	useEffect(() => {
		if (read) return;
		const timer = setTimeout(() => setWaited(true), NAME_WAIT_MS);
		return () => clearTimeout(timer);
	}, [read]);
	return unnamed === "you" || read || waited;
}

/** Someone's name in a row. While it is on its way a short bar holds its
 * place: never their id, which nobody can read. One that will not come
 * (`useNameSettled`) reads as who `unnamed` says it is. */
export function TeamName({ name, unnamed = "someone" }: { name: string | undefined; unnamed?: UnnamedSender }) {
	return name ?? <UnnamedName unnamed={unnamed} />;
}

function UnnamedName({ unnamed }: { unnamed: UnnamedSender }) {
	if (useNameSettled(unnamed)) return unnamedSenderName(unnamed);
	return (
		<span data-slot="team-name-unknown">
			<span className="sr-only">{unnamedSenderName(unnamed)}</span>
			<span
				aria-hidden="true"
				className="inline-block h-[0.7em] w-16 max-w-full rounded-full bg-glass-tint-selected align-baseline"
			/>
		</span>
	);
}
