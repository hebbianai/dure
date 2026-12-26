// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkNeedsSignIn } from "@/components/work/useWorkNeedsSignIn";
import { clearLoginIdentityCache, noteLoginSignedIn, rereadLoginIdentity } from "@/lib/agents/loginIdentity";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const read = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc", async (original) => ({ ...(await original<typeof import("@/lib/ipc")>()), accountLoginIdentity: read }));

let clock = Date.now();
const ended = (id: string, binding: Partial<NonNullable<Agent["runtimeBinding"]>> = {}) => {
	const agent = managedAgentFixture({
		id,
		provider: "codex",
		runtimeBinding: managedBindingFixture({ sessionId: id, workspaceId: "ws", ...binding } as never),
	});
	const failure = { code: "provider_exited_at_sign_in", occurredUnixMs: String(clock) };
	useStore.setState((state) => ({
		hmuxSessionMetadata: { ...state.hmuxSessionMetadata, [hmuxSessionMetadataKey("ws", id)]: { failure } as never },
	}));
	return agent;
};
const needs = (agent: Agent) => renderHook(() => useWorkNeedsSignIn(agent)).result;
const SIGN_IN_ONLY = { signIn: true, signedOut: true };
const EITHER = { signIn: true, signedOut: false };
const RESUME_ONLY = { signIn: false, signedOut: false };

beforeEach(() => {
	clock += 60_000;
	vi.setSystemTime(clock);
	useStore.setState({ hmuxSessionMetadata: {}, accounts: [] });
	read.mockReset().mockResolvedValue({ status: "unauthenticated" });
	rereadLoginIdentity("codex", undefined);
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

it("keeps the sign-in for a stored login, which may have expired, with the Resume beside it", async () => {
	read.mockResolvedValue({ status: "authenticated" });
	const result = needs(ended("a"));
	await waitFor(() => expect(result.current).toEqual(EITHER));
});

it("notices a sign-in made outside Dure when the person comes back to the window", async () => {
	const result = needs(ended("a"));
	await waitFor(() => expect(result.current).toEqual(SIGN_IN_ONLY));
	expect(read).toHaveBeenCalledOnce();
	read.mockResolvedValue({ status: "authenticated" });
	act(() => void window.dispatchEvent(new Event("focus")));
	await waitFor(() => expect(result.current).toEqual(EITHER));
});

it("is settled for every agent of a login once a sign-in to it worked, until one ends there again", async () => {
	const [one, other] = [needs(ended("a")), needs(ended("b"))];
	await waitFor(() => expect(one.current).toEqual(SIGN_IN_ONLY));
	vi.setSystemTime(clock + 1_000);
	act(() => clearLoginIdentityCache("claude", undefined));
	expect(one.current).toEqual(SIGN_IN_ONLY);
	act(() => clearLoginIdentityCache("codex", undefined));
	expect(one.current).toEqual(RESUME_ONLY);
	expect(other.current).toEqual(RESUME_ONLY);
	clock += 2_000;
	const later = needs(ended("c"));
	expect(later.current.signIn).toBe(true);
});

it("reads no login of a server: both ways on, until a sign-in to it there worked", () => {
	const remote = { source: "ssh", hostId: "host-1", credentialId: "team" } as never;
	const [one, other] = [needs(ended("a", remote)), needs(ended("b", remote))];
	expect(one.current).toEqual(EITHER);
	vi.setSystemTime(clock + 1_000);
	act(() => noteLoginSignedIn({ provider: "codex", server: { id: "host-2", referenceId: "team" } }));
	expect(one.current).toEqual(EITHER);
	act(() => noteLoginSignedIn({ provider: "codex", server: { id: "host-1", referenceId: "team" } }));
	expect(one.current).toEqual(RESUME_ONLY);
	expect(other.current).toEqual(RESUME_ONLY);
	expect(read).not.toHaveBeenCalled();
});

it("doesn't take the default login's sign-in for one of an account that is gone", () => {
	const result = needs({ ...ended("a"), credentialId: "gone" });
	vi.setSystemTime(clock + 1_000);
	act(() => clearLoginIdentityCache("codex", undefined));
	expect(result.current).toEqual(EITHER);
	expect(read).not.toHaveBeenCalled();
});

it("has nothing to say to an agent that ended elsewhere", () => {
	const agent = ended("a");
	useStore.setState({ hmuxSessionMetadata: {} });
	expect(needs(agent).current).toEqual(RESUME_ONLY);
	expect(read).not.toHaveBeenCalled();
});
