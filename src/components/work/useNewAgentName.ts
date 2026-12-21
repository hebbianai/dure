import { useEffect, useState } from "react";
import { suggestNewAgentName } from "@/lib/work/startNewAgent";

/** A late answer can never rename a different note or an edited name. */
export function useNewAgentName(
	note: string,
	hostId: string | null,
	edited: string | null,
) {
	const [suggestion, setSuggestion] = useState<{
		note: string;
		hostId: string | null;
		name: string;
	}>();
	useEffect(() => {
		if (!note.trim() || edited !== null) return;
		let disposed = false;
		const timer = setTimeout(() => {
			void suggestNewAgentName(note, hostId).then(
				(name) => {
					if (!disposed) setSuggestion({ note, hostId, name });
				},
				() => {},
			);
		}, 250);
		return () => {
			disposed = true;
			clearTimeout(timer);
		};
	}, [note, hostId, edited]);
	return (
		edited ??
		(suggestion?.note === note && suggestion.hostId === hostId
			? suggestion.name
			: "")
	);
}
