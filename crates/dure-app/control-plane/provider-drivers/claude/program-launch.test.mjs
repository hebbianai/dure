import assert from "node:assert/strict";
import { once } from "node:events";
import test from "node:test";

import { spawn, spawnSync } from "./program-launch.mjs";

test("starts a program by its absolute path", async () => {
	const child = spawn(process.execPath, ["-e", "process.stdout.write('ran')"], {
		stdio: ["ignore", "pipe", "ignore"],
	});
	let output = "";
	child.stdout.setEncoding("utf8").on("data", (chunk) => {
		output += chunk;
	});
	const [code] = await once(child, "close");
	assert.equal(code, 0);
	assert.equal(output, "ran");
});

test("starts a program by its absolute path and waits for it", () => {
	const result = spawnSync(process.execPath, ["-e", "process.stdout.write('ran')"], { encoding: "utf8" });
	assert.equal(result.status, 0);
	assert.equal(result.stdout, "ran");
});

test("refuses a bare name, a relative path and a shell, starting nothing", () => {
	for (const start of [spawn, spawnSync]) {
		for (const file of ["tar", "./tar", "bin/tar", "", undefined]) {
			assert.throws(() => start(file, []), TypeError);
		}
		assert.throws(() => start(process.execPath, ["-e", ""], { shell: true }), TypeError);
	}
});
