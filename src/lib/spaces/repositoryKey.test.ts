import { describe, expect, it } from "vitest";
import { repositoryKeyFromOrigin } from "@/lib/spaces/repositoryKey";

describe("repositoryKeyFromOrigin", () => {
	it.each([
		"git@git.example.com:owner/name.git",
		"git.example.com:owner/name",
		"ssh://git@git.example.com/owner/name",
		"ssh://git@git.example.com:2222/owner/name.git",
		"https://git.example.com/owner/name.git/",
		"https://GIT.Example.com/owner/name?ref=main#readme",
		"  https://git.example.com/owner/name\n",
	])("reads one repository from %j", (origin) => {
		expect(repositoryKeyFromOrigin(origin)).toBe("git.example.com/owner/name");
	});

	it("keeps no user name, password or token", () => {
		for (const origin of [
			"https://user:s3cret@git.example.com/owner/name.git",
			"https://s3cret@git.example.com/owner/name.git",
			"https://user:s3cr@et@git.example.com/owner/name.git",
			"s3cret@git.example.com:owner/name.git",
		]) {
			expect(repositoryKeyFromOrigin(origin)).toBe(
				"git.example.com/owner/name",
			);
		}
	});

	it("compares the path without case on github.com only", () => {
		expect(repositoryKeyFromOrigin("git@github.com:Owner/Name.git")).toBe(
			"github.com/owner/name",
		);
		expect(repositoryKeyFromOrigin("git@git.example.com:Owner/Name.git")).toBe(
			"git.example.com/Owner/Name",
		);
	});

	it("keeps forks, mirrors and same-named repositories apart", () => {
		const keys = [
			"git@github.com:owner/name.git",
			"git@github.com:fork/name.git",
			"git@mirror.example.com:owner/name.git",
		].map(repositoryKeyFromOrigin);
		expect(new Set(keys).size).toBe(3);
	});

	it.each([
		"",
		"   ",
		"/srv/git/name.git",
		"./name",
		"../name.git",
		"~/git/name",
		"file:///srv/git/name.git",
		"C:\\git\\name",
		"C:/git/name",
		"\\\\server\\share\\name",
		"https://git.example.com",
		"https://git.example.com/",
		"git.example.com:",
		"https:///owner/name",
		"git@git.example.com:owner/name\ngit@git.example.com:other/name",
		"git@git.example.com:owner/na\0me",
		"git@git.example.com:owner/na\rme",
		"git@git.example.com:owner/na me",
		"ext::sh -c connect",
		"helper::address",
		// The host ends at the first slash or colon, inside the password.
		"https://user:pa/ss@git.example.com/owner/name.git",
		"https://user:123/ss@git.example.com/owner/name.git",
		"oauth2:s3cret@git.example.com/owner/name.git",
		"user:s3cret@git.example.com:owner/name.git",
	])("gives no key for %j", (origin) => {
		expect(repositoryKeyFromOrigin(origin)).toBeUndefined();
	});
});
