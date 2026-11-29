import http from "node:http";
import { Readable } from "node:stream";

// The CLI reaches the local Dure app through node:http, not the built-in
// fetch. Node 24's fetch (undici) sets the IP type of service on each new
// connection. If the app has already closed that connection, macOS refuses
// the option with EINVAL. undici then throws from a socket event, which
// crashes the CLI instead of rejecting the request (#906). node:http reports
// every connection failure through the request it belongs to.

const NULL_BODY_STATUSES = new Set([204, 205, 304]);

function responseHeaders(rawHeaders) {
  const headers = new Headers();
  for (let index = 0; index < rawHeaders.length; index += 2) {
    headers.append(rawHeaders[index], rawHeaders[index + 1]);
  }
  return headers;
}

/**
 * `fetch` for plain-HTTP requests to a loopback server. It takes the same
 * `method`, `headers`, `body` and `signal`, resolves to a standard `Response`
 * with a streamed body, and rejects like `fetch`: with `signal.reason` once
 * aborted, otherwise with `TypeError("fetch failed")` whose `cause` is the
 * socket error.
 */
export function loopbackFetch(url, { method = "GET", headers, body, signal } = {}) {
  return new Promise((resolve, reject) => {
    const fail = (error) => {
      reject(signal?.aborted ? signal.reason : new TypeError("fetch failed", { cause: error }));
    };
    const request = http.request(url, {
      method,
      headers: Object.fromEntries(new Headers(headers)),
      signal,
      // A connection per request: the CLI makes few, and a pooled one the app
      // has already closed would fail on reuse.
      agent: false,
    }, (response) => {
      try {
        const empty = method === "HEAD" || NULL_BODY_STATUSES.has(response.statusCode);
        if (empty) response.resume();
        resolve(new Response(empty ? null : Readable.toWeb(response), {
          status: response.statusCode,
          statusText: response.statusMessage,
          headers: responseHeaders(response.rawHeaders),
        }));
      } catch (error) {
        response.destroy();
        fail(error);
      }
    });
    request.on("error", fail);
    request.end(body);
  });
}
