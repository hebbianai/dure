import { useEffect, useState } from "react";
import { isOnAnotherShare, serverOfPath } from "@/lib/files/fileLocation";
import type { LocalFolderSuggestion } from "@/lib/spaces/localFolderSuggestions";
import { searchLocalProjects } from "@/lib/spaces/localProjectSearch";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** Windows signs in to the server such a path names when it only looks at it. */
function onAServer(path: string): boolean {
	return detectDesktopPlatform() === "windows" && isOnAnotherShare(path);
}

export function useLocalProjectSearch(open: boolean, query: string) {
	const search = query.trim();
	const [entered, setEntered] = useState("");
	const waitsForEnter = onAServer(search) && entered !== search;
	const [state, setState] = useState<{
		query: string;
		results: LocalFolderSuggestion[];
		error: boolean;
	} | null>(null);
	useEffect(() => {
		if (!open || !search || waitsForEnter) return;
		let disposed = false;
		setState(null);
		const timer = setTimeout(() => {
			void searchLocalProjects(search).then(
				(results) => {
					if (!disposed) setState({ query: search, results, error: false });
				},
				() => {
					if (!disposed) setState({ query: search, results: [], error: true });
				},
			);
		}, 200);
		return () => {
			disposed = true;
			clearTimeout(timer);
		};
	}, [open, search, waitsForEnter]);
	const current = open && search && !waitsForEnter && state?.query === search ? state : null;
	return {
		results: current?.results ?? [],
		loading: Boolean(open && search && !waitsForEnter && !current),
		error: current?.error ?? false,
		waitsForEnter,
		/** The server it connects to on Enter, where the path names one. */
		server: waitsForEnter ? serverOfPath(search) : undefined,
		enter: () => setEntered(search),
	};
}
