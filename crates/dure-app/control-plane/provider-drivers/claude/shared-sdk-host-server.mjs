import { createHash, timingSafeEqual } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";

import { errorDetail, errorReason } from "./error-reason.mjs";
import { isEndpoint, privateDirectory, privateFile, setPrivateMode } from "./program-launch.mjs";
import { HostFrameDecoder, encodeHostFrame } from "./sdk-host-protocol.mjs";
import { createSharedClaudeSdkHost, hostContractError } from "./shared-sdk-host.mjs";

const MAX_CAPABILITY_BYTES = 256;
/** Connections that may wait to prove themselves; the oldest gives way. */
const MAX_UNPROVEN_CONNECTIONS = 16;
const MAX_QUEUED_REQUESTS = 128;

function serverError(reason) {
	const error = new Error(`dure_claude_sdk_host_server_${reason}`);
	error.code = "DURE_CLAUDE_SDK_HOST_SERVER";
	return error;
}

function readCapability(target) {
	if (!privateFile(fs.lstatSync(target), { min: 16, max: MAX_CAPABILITY_BYTES })) {
		throw serverError("capability_file_unsafe");
	}
	const capability = fs.readFileSync(target, "utf8");
	if (!/^[A-Za-z0-9._:-]{16,256}$/u.test(capability)) {
		throw serverError("capability_invalid");
	}
	fs.unlinkSync(target);
	return capability;
}

const digest = (value) => createHash("sha256").update(value).digest();

function sameCapability(offered, capability) {
	return typeof offered === "string" && timingSafeEqual(digest(offered), digest(capability));
}

function serverConfiguration(configuration) {
	if (!configuration || typeof configuration !== "object" || Array.isArray(configuration)) {
		throw serverError("configuration_invalid");
	}
	if (!isEndpoint(configuration.endpoint)) throw serverError("endpoint_invalid");
	let { endpoint } = configuration;
	let parent;
	if (process.platform === "win32") {
		parent = configuration.stateDirectory;
		if (typeof parent !== "string" || !path.isAbsolute(parent)) {
			throw serverError("endpoint_parent_unsafe");
		}
		parent = path.resolve(parent);
	} else {
		endpoint = path.resolve(endpoint);
		if (Buffer.byteLength(endpoint, "utf8") >= 100) throw serverError("endpoint_path_too_long");
		parent = path.dirname(endpoint);
	}
	if (!privateDirectory(fs.lstatSync(parent))) throw serverError("endpoint_parent_unsafe");
	if (process.platform !== "win32") {
		try {
			fs.lstatSync(endpoint);
			throw serverError("endpoint_exists");
		} catch (error) {
			if (error?.code !== "ENOENT") throw error;
		}
	}
	if (
		typeof configuration.capabilityFile !== "string" ||
		!path.isAbsolute(configuration.capabilityFile)
	) {
		throw serverError("capability_file_invalid");
	}
	const capabilityFile = path.resolve(configuration.capabilityFile);
	if (path.dirname(capabilityFile) !== parent) {
		throw serverError("capability_boundary_mismatch");
	}
	const host = createSharedClaudeSdkHost(configuration);
	return {
		capability: readCapability(capabilityFile),
		endpoint,
		host,
	};
}

function positiveSequence(value, expected) {
	if (!Number.isSafeInteger(value) || value !== expected) {
		throw serverError("request_sequence_invalid");
	}
	return value;
}

function requestPayload(frame) {
	if (!frame.payload || typeof frame.payload !== "object" || Array.isArray(frame.payload)) {
		throw serverError("request_payload_invalid");
	}
	return frame.payload;
}

export async function startSharedClaudeSdkHostServer(configuration) {
	const { endpoint, capability, host } = serverConfiguration(configuration);
	const sockets = new Set();
	// Every program on the computer can find a Windows pipe and connect.
	const unproven = new Set();
	let closed = false;
	let closeResolve;
	const closedPromise = new Promise((resolve) => {
		closeResolve = resolve;
	});

	const server = net.createServer((socket) => {
		sockets.add(socket);
		unproven.add(socket);
		if (unproven.size > MAX_UNPROVEN_CONNECTIONS) {
			// Its close comes later, and the next connection must drop another one.
			const [oldest] = unproven;
			unproven.delete(oldest);
			oldest.destroy();
		}
		const decoder = new HostFrameDecoder();
		let connection;
		// Keep the deadline fixed, but let the loop read an attach that was
		// already waiting when a busy host reached the timer.
		const deadline = setTimeout(() => {
			setImmediate(() => {
				if (!connection) socket.destroy();
			});
		}, configuration.attachTimeoutMs ?? 10_000);
		let expectedRequestSequence = 1;
		let queuedRequestCount = 0;
		let serverSequence = 0;
		let requestQueue = Promise.resolve();
		let unsubscribe;

		const send = (value) => {
			if (!socket.destroyed) {
				socket.write(
					encodeHostFrame({
						...value,
						hostGeneration: host.hostGeneration,
						serverSequence: ++serverSequence,
					}),
				);
			}
		};
		const respond = (requestSequence, result) => {
			send({ kind: "response", ok: true, requestSequence, result: result ?? null });
		};
		const reject = (requestSequence, error) => {
			const detail = errorDetail(error);
			send({
				kind: "response",
				ok: false,
				requestSequence,
				error: { reason: errorReason(error), ...(detail === null ? {} : { detail }) },
			});
		};

		const dispatch = async (frame) => {
			if (!frame || typeof frame !== "object" || Array.isArray(frame)) {
				throw serverError("request_invalid");
			}
			const requestSequence = positiveSequence(
				frame.requestSequence,
				expectedRequestSequence++,
			);
			// Only an authenticated controller may learn why the host refused it.
			if (!connection && (frame.kind !== "attach" || !sameCapability(frame.capability, capability))) {
				socket.destroy();
				return;
			}
			try {
				if (!connection) {
					if (frame.hostGeneration !== host.hostGeneration) throw serverError("attach_denied");
					connection = host.attach({
						hostGeneration: frame.hostGeneration,
						clientGeneration: frame.clientGeneration,
						cursors: frame.cursors,
						// Older controllers reject unknown frame kinds.
						onCompaction: frame.compactionEvents === true
							? (identity, compactingSinceMs) => send({ kind: "compaction", identity, compactingSinceMs })
							: undefined,
					});
					clearTimeout(deadline);
					unproven.delete(socket);
					unsubscribe = connection.onEvent((identity, event) => {
						send({ kind: "event", identity, event });
					});
					respond(requestSequence, connection.snapshot());
					return;
				}
				if (frame.kind !== "request" || frame.hostGeneration !== host.hostGeneration) {
					throw serverError("request_invalid");
				}
				const payload = requestPayload(frame);
				switch (frame.action) {
					case "bind":
						// Answered once it is done, without holding up the requests behind it:
						// it may wait for Claude's program to be downloaded, and the
						// connection's other chats go on meanwhile.
						connection
							.bind(payload.binding, payload.replacement)
							.then((receipt) => respond(requestSequence, receipt))
							.catch((error) => reject(requestSequence, error))
							.catch(() => socket.destroy());
						break;
					case "start_turn":
						respond(
							requestSequence,
							connection.startTurn(payload.identity, payload.turn),
						);
						break;
					case "steer_turn":
						respond(
							requestSequence,
							connection.steerTurn(payload.identity, payload.turn),
						);
						break;
					case "interrupt_turn":
						respond(
							requestSequence,
							await connection.interruptTurn(payload.identity, payload.request),
						);
						break;
					case "take_turn_settings":
						// Answered once the session has, without holding up the requests
						// behind it.
						connection
							.takeTurnSettings(payload.identity, payload.settings)
							.then((taken) => respond(requestSequence, taken))
							.catch((error) => reject(requestSequence, error))
							.catch(() => socket.destroy());
						break;
					case "answer_interaction":
						respond(
							requestSequence,
							await connection.answerInteraction(payload.identity, payload.answer),
						);
						break;
					case "pending_interactions":
						respond(
							requestSequence,
							connection.pendingInteractions(payload.identity),
						);
						break;
					case "pending_snapshot":
						respond(requestSequence, connection.pendingSnapshot(payload.identity));
						break;
					case "history_page":
						respond(
							requestSequence,
							connection.historyPage(payload.identity, payload.offset),
						);
						break;
					case "ack_history":
						respond(requestSequence, connection.ackHistory(payload.identity));
						break;
					case "ack":
						connection.ack(payload.identity, payload.sequence);
						respond(requestSequence);
						break;
					case "replay":
						respond(
							requestSequence,
							connection.replay(payload.identity, payload.afterSequence),
						);
						break;
					case "snapshot":
						respond(requestSequence, connection.snapshot());
						break;
					case "close_query":
						respond(requestSequence, await connection.closeQuery(payload.identity));
						break;
					case "close_query_if_idle":
						respond(requestSequence, await connection.closeQueryIfIdle(payload.identity));
						break;
					case "retire_query":
						respond(
							requestSequence,
							await connection.retireQuery(payload.identity, payload.retirement),
						);
						break;
					case "retire_query_if_idle":
						respond(
							requestSequence,
							await connection.retireQueryIfIdle(payload.identity, payload.retirement),
						);
						break;
					case "recover_query_retirement":
						respond(
							requestSequence,
							connection.recoverQueryRetirement(payload.identity, payload.retirement),
						);
						break;
					case "query_retirement_status":
						respond(requestSequence, connection.queryRetirementStatus(payload.identity));
						break;
					case "commit_query_replacement":
						respond(
							requestSequence,
							connection.commitQueryReplacement(payload.authority, payload.target),
						);
						break;
					case "retarget_query_retirement":
						respond(
							requestSequence,
							connection.retargetQueryRetirement(payload.authority, payload.target),
						);
						break;
					case "release_query_retirement":
						respond(requestSequence, connection.releaseQueryRetirement(payload.authority));
						break;
					case "confirm_query_retirement_release":
						respond(
							requestSequence,
							connection.confirmQueryRetirementRelease(payload.authority),
						);
						break;
					case "begin_drain":
						respond(requestSequence, { affected: connection.beginDrain() });
						break;
					case "shutdown":
						if (host.state !== "drained") throw hostContractError("shutdown_not_drained");
						respond(requestSequence, { state: host.state });
						setImmediate(() => {
							socket.end();
							server.close();
						});
						break;
					default:
						throw serverError("action_unsupported");
				}
			} catch (error) {
				reject(requestSequence, error);
				if (!connection) setImmediate(() => socket.end());
			}
		};

		socket.on("data", (chunk) => {
			let frames;
			try {
				frames = decoder.push(chunk);
			} catch {
				socket.destroy();
				return;
			}
			for (const frame of frames) {
				if (queuedRequestCount >= MAX_QUEUED_REQUESTS) {
					socket.destroy();
					return;
				}
				queuedRequestCount += 1;
				requestQueue = requestQueue
					.then(() => {
						if (!socket.destroyed) return dispatch(frame);
					})
					.catch(() => socket.destroy())
					.finally(() => {
						queuedRequestCount -= 1;
					});
			}
		});
		socket.on("end", () => {
			try {
				decoder.finish();
			} catch {
				socket.destroy();
			}
		});
		// A controller that goes away with frames it hasn't read, as a backend
		// that crashes or is killed while a turn streams, resets the connection
		// instead of closing it, and a write to it then fails as well. Either is
		// a detach like any other: Node emits 'close' after 'error', and 'close'
		// lets the controller go, once. Without this listener the error ended
		// the Host and every Query it ran (#2467).
		socket.on("error", (error) => {
			if (!connection) return;
			process.stderr.write(
				`${new Date().toISOString()} dure-claude-sdk-host: controller connection ${error?.code ?? "failed"} ${error?.syscall ?? ""}\n`,
			);
		});
		socket.on("close", () => {
			clearTimeout(deadline);
			unproven.delete(socket);
			unsubscribe?.();
			connection?.detach();
			sockets.delete(socket);
		});
	});

	server.on("close", () => {
		closed = true;
		try {
			if (process.platform !== "win32") fs.unlinkSync(endpoint);
		} catch (error) {
			if (error?.code !== "ENOENT") throw error;
		}
		closeResolve();
	});
	server.listen(endpoint);
	await new Promise((resolve, reject) => {
		server.once("listening", () => {
			server.off("error", reject);
			resolve();
		});
		server.once("error", reject);
	});
	// Once it listens, Node reports a failed accept as the server's 'error'.
	// Recent libuv rarely does on Unix, but one must cost that connection
	// only, not every Query the Host runs.
	server.on("error", (error) => {
		process.stderr.write(
			`${new Date().toISOString()} dure-claude-sdk-host: accept ${error?.code ?? "failed"}\n`,
		);
	});
	setPrivateMode(endpoint, 0o600);

	return Object.freeze({
		closed: closedPromise,
		endpoint,
		host,
		async close() {
			if (closed) return;
			if (host.state !== "drained" && host.state !== "failed") {
				await host.fail("host_server_closed");
			}
			for (const socket of sockets) socket.destroy();
			await new Promise((resolve) => server.close(resolve));
			await closedPromise;
		},
	});
}
