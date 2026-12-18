/** What OpenSSH dials: one account on one server's port. */
export interface SshAddress {
	readonly host: string;
	readonly port: number;
	readonly user: string;
}

/** Whether both dial one account of one server, so one Dure backend. */
export function sameSshAddress(left: SshAddress, right: SshAddress): boolean {
	return (
		left.host === right.host &&
		left.port === right.port &&
		left.user === right.user
	);
}
