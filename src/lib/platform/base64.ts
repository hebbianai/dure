const BASE64_CHUNK_BYTES = 0x8000;

/** Encode browser bytes without exceeding the argument limit of one spread. */
export function bytesToBase64(bytes: Uint8Array): string {
	let binary = "";
	for (let offset = 0; offset < bytes.length; offset += BASE64_CHUNK_BYTES) {
		binary += String.fromCharCode(
			...bytes.subarray(offset, offset + BASE64_CHUNK_BYTES),
		);
	}
	return btoa(binary);
}

/** Decode base64 into bytes; `atob` rejects text that is not base64. */
export function base64ToBytes(base64: string): Uint8Array<ArrayBuffer> {
	const binary = atob(base64);
	const bytes = new Uint8Array(binary.length);
	for (let index = 0; index < binary.length; index++) {
		bytes[index] = binary.charCodeAt(index);
	}
	return bytes;
}
