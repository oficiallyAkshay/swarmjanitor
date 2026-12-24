/**
 * src/api-standin.mjs — a small stand-in for the engine's API (src/api.mjs): it serves the example of every read in
 * docs/api/openapi.json on the same kind of socket, so a dashboard runs and is tested with no engine there.
 * `swarmjanitor api-standin [<socket file>]` runs it. A read with `since` set to the example's cursor answers
 * `{ changed: false }`; a `limit` out of range gets the contract's error example. It reads nothing but the contract.
 */

import { chmodSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";

export const CONTRACT = new URL("../docs/api/openapi.json", import.meta.url);

/** The contract's examples by path: `{ [path]: { ok, error } }`. */
export function examplesOf(spec = JSON.parse(readFileSync(CONTRACT, "utf8"))) {
	const out = {};
	for (const [path, item] of Object.entries(spec.paths)) {
		const r = item.get.responses;
		out[path] = { ok: r[200].content["application/json"].example, error: r[400].content["application/json"].example };
	}
	return out;
}

/** The stand-in on `file`: `listen()` resolves when it serves, `close()` stops it. */
export function createStandin({ file, spec } = {}) {
	const examples = examplesOf(spec);
	const send = (res, status, body) => {
		const text = JSON.stringify(body);
		res.writeHead(status, { "content-type": "application/json", "content-length": Buffer.byteLength(text), ...(status === 405 && { allow: "GET" }) });
		res.end(text);
	};
	const server = createServer((req, res) => {
		const url = new URL(req.url, "http://local");
		const ex = examples[url.pathname];
		if (req.method !== "GET") return send(res, 405, { error: { code: "read-only", message: "reads only: GET" } });
		if (!ex) return send(res, 404, { error: { code: "not-found", message: "no such read" } });
		const limit = url.searchParams.get("limit");
		if (limit !== null && !(Number.isInteger(Number(limit)) && Number(limit) >= 1 && Number(limit) <= 200)) return send(res, 400, ex.error);
		if (url.searchParams.get("since") === ex.ok.cursor) return send(res, 200, { apiVersion: ex.ok.apiVersion, cursor: ex.ok.cursor, changed: false });
		// A list is cut to the page asked for, as the engine cuts it.
		const after = Number(url.searchParams.get("after") ?? 0);
		const n = Number(limit ?? 50);
		if (!Array.isArray(ex.ok.items) || !Number.isInteger(after) || after < 0) return send(res, 200, ex.ok);
		send(res, 200, { ...ex.ok, items: ex.ok.items.slice(after, after + n), next: after + n < ex.ok.items.length ? String(after + n) : null });
	});
	server.on("error", () => {});
	return {
		listen: () =>
			new Promise((resolve) => {
				rmSync(file, { force: true });
				server.listen(file, () => {
					chmodSync(file, 0o600);
					resolve();
				});
			}),
		close: () =>
			new Promise((resolve) => {
				server.closeAllConnections?.();
				server.close(() => resolve());
				rmSync(file, { force: true });
			}),
	};
}
