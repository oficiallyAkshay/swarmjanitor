/**
 * test/_lib/openapi.mjs — the contract tests of the engine API (docs/api/openapi.json), written to run against any
 * engine that answers on a socket: this Node engine, the stand-in, a Rust engine later, all with the same file.
 * `runContract({ socket })` reads every path of the contract, checks each answer against the contract's own schema, and
 * returns the faults as strings (an empty list is a pass). A field that is added passes (the schemas do not close an
 * object); a field that is removed or renamed fails (each schema lists its required fields).
 */

import { readFileSync } from "node:fs";
import { request } from "node:http";

export const spec = () => JSON.parse(readFileSync(new URL("../../docs/api/openapi.json", import.meta.url), "utf8"));

const kindOf = (v) => (v === null ? "null" : Array.isArray(v) ? "array" : Number.isInteger(v) ? "integer" : typeof v);

/** The faults of `value` against `schema` (a subset of JSON Schema: $ref, oneOf, enum, type, required, properties, items, minimum, maximum). */
export function check(schema, value, doc, at = "$") {
	if (schema.$ref) return check(schema.$ref.split("/").reduce((o, k) => (k === "#" ? o : o[k]), doc), value, doc, at);
	if (schema.oneOf) {
		const results = schema.oneOf.map((s) => check(s, value, doc, at));
		const passing = results.filter((r) => r.length === 0).length;
		return passing === 1 ? [] : [`${at}: matches ${passing} of ${schema.oneOf.length} shapes (${results.map((r) => r[0]).join(" | ")})`];
	}
	if (schema.enum) return schema.enum.includes(value) ? [] : [`${at}: ${JSON.stringify(value)} is not one of ${JSON.stringify(schema.enum)}`];
	const faults = [];
	if (schema.type) {
		const kind = kindOf(value);
		const types = [].concat(schema.type);
		if (!types.includes(kind) && !(kind === "integer" && types.includes("number"))) return [`${at}: is ${kind}, not ${types.join(" or ")}`];
	}
	if (typeof value === "number") {
		if (schema.minimum !== undefined && value < schema.minimum) faults.push(`${at}: under ${schema.minimum}`);
		if (schema.maximum !== undefined && value > schema.maximum) faults.push(`${at}: over ${schema.maximum}`);
	}
	if (kindOf(value) === "object") {
		for (const k of schema.required ?? []) if (!(k in value)) faults.push(`${at}.${k}: missing`);
		for (const [k, s] of Object.entries(schema.properties ?? {})) if (k in value) faults.push(...check(s, value[k], doc, `${at}.${k}`));
	}
	if (Array.isArray(value) && schema.items) value.forEach((v, i) => faults.push(...check(schema.items, v, doc, `${at}[${i}]`)));
	return faults;
}

/** One request on the socket: `{ status, body }`. */
export const get = (socket, path, method = "GET") =>
	new Promise((resolve, reject) => {
		const req = request({ socketPath: socket, path, method, agent: false }, (res) => {
			let text = "";
			res.on("data", (c) => (text += c));
			res.on("end", () => {
				try {
					resolve({ status: res.statusCode, body: JSON.parse(text) });
				} catch (e) {
					reject(new Error(`${path}: not JSON: ${text.slice(0, 80)}`));
				}
			});
		});
		req.on("error", reject);
		req.end();
	});

/** Every fault of the engine on `socket` against the contract `doc`. */
export async function runContract({ socket, doc = spec() }) {
	const faults = [];
	const fail = (path, list) => faults.push(...list.map((f) => `${path} ${f}`));
	for (const [path, item] of Object.entries(doc.paths)) {
		if (item.post) {
			// An action is never run here (it would start a pass on a real engine): its examples must keep its schema, and a read of it is refused.
			for (const [status, r] of Object.entries(item.post.responses)) fail(`${path} POST ${status} (its example)`, check(r.content["application/json"].schema, r.content["application/json"].example, doc));
			const read = await get(socket, path);
			if (read.status !== 405) fail(`${path} GET`, [`answered ${read.status}, not 405 (an action is POST only)`]);
			continue;
		}
		const ok = item.get.responses[200].content["application/json"];
		fail(`${path} (its example)`, check(ok.schema, ok.example, doc));
		const first = await get(socket, path);
		if (first.status !== 200) {
			fail(path, [`answered ${first.status}, not 200`]);
			continue;
		}
		fail(path, check(ok.schema, first.body, doc));
		// The same cursor back: nothing changed, and the answer says only that.
		const again = await get(socket, `${path}?since=${encodeURIComponent(first.body.cursor)}`);
		fail(`${path}?since`, check(ok.schema, again.body, doc));
		if (again.body.changed !== false && again.body.cursor === first.body.cursor && path !== "/v1/state") fail(`${path}?since`, ["answered in full to its own cursor"]);
		if (item.get.parameters.some((p) => p.name === "limit")) {
			const bad = await get(socket, `${path}?limit=0`);
			fail(`${path}?limit=0`, bad.status === 400 ? check(item.get.responses[400].content["application/json"].schema, bad.body, doc) : [`answered ${bad.status}, not 400`]);
			const one = await get(socket, `${path}?limit=1`);
			fail(`${path}?limit=1`, check(ok.schema, one.body, doc));
			if (one.body.items?.length > 1) fail(`${path}?limit=1`, ["a page longer than its limit"]);
		}
		const post = await get(socket, path, "POST");
		if (post.status !== 405) fail(`${path} POST`, [`answered ${post.status}, not 405 (reads only)`]);
	}
	return faults;
}
