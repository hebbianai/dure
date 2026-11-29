/** Where a pane's process runs: this machine, or the SSH host it names. */
export type TerminalExecutionLocation =
	| { kind: "local" }
	| { kind: "ssh"; target: string };
