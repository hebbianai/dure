import { describe, expect, it } from "vitest";
import { SSH_CONNECTION_MARK, sshConnection } from "@/lib/ssh/sshConnectionMark";

describe("sshConnection", () => {
	it("folds the stream's states into connected, connecting and closed", () => {
		expect(sshConnection("connected")).toBe("connected");
		expect(sshConnection("connecting")).toBe("connecting");
		expect(sshConnection("reconnecting")).toBe("connecting");
		expect(sshConnection("error")).toBe("closed");
		expect(sshConnection("closed")).toBe("closed");
	});

	it("pulses only while connecting", () => {
		expect(SSH_CONNECTION_MARK.connecting.pulse).toBe(true);
		expect(SSH_CONNECTION_MARK.connected.pulse).toBe(false);
		expect(SSH_CONNECTION_MARK.closed.pulse).toBe(false);
	});
});
