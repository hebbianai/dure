import { expect, it } from "vitest";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";

function deferred() {
	let resolve!: () => void;
	let reject!: (error: unknown) => void;
	const promise = new Promise<void>((done, fail) => {
		resolve = done;
		reject = fail;
	});
	return { promise, resolve, reject };
}

const flush = async () => {
	for (let index = 0; index < 5; index += 1) await Promise.resolve();
};

it("runs at most the limit per key, in arrival order, and frees a place on failure", async () => {
	const limit = createKeyedConcurrencyLimit(2);
	const started: string[] = [];
	const tasks = new Map<string, ReturnType<typeof deferred>>();
	const run = (key: string, name: string) =>
		limit(key, () => {
			started.push(name);
			const task = deferred();
			tasks.set(name, task);
			return task.promise;
		});

	const results = [
		run("a", "a1"),
		run("a", "a2"),
		run("a", "a3"),
		run("a", "a4"),
		run("b", "b1"),
	].map((promise) => promise.catch((error: unknown) => error));
	await flush();
	// Another key has its own places.
	expect(started).toEqual(["a1", "a2", "b1"]);

	tasks.get("a2")?.reject(new Error("refused"));
	await flush();
	expect(started).toEqual(["a1", "a2", "b1", "a3"]);
	tasks.get("a1")?.resolve();
	await flush();
	expect(started).toEqual(["a1", "a2", "b1", "a3", "a4"]);

	for (const name of ["a3", "a4", "b1"]) tasks.get(name)?.resolve();
	expect(await Promise.all(results)).toEqual([
		undefined,
		new Error("refused"),
		undefined,
		undefined,
		undefined,
	]);
});

it("treats a task that throws before it returns as a failure", async () => {
	const limit = createKeyedConcurrencyLimit(1);
	await expect(
		limit("a", () => {
			throw new Error("thrown");
		}),
	).rejects.toThrow("thrown");
	await expect(limit("a", async () => "next")).resolves.toBe("next");
});
