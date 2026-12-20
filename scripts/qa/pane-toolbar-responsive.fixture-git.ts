// The pane toolbar fixture runs no backend: Git answers as on a computer that
// has it, so the toolbar holds the diff and Source control launchers it measures.
export function useGitAvailability() {
	return {
		state: { status: "available" as const },
		recheck: () => {},
		hostName: undefined,
	};
}
