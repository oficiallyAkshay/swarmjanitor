// A reader of the engine API in a process of its own: `node api-reader.mjs <socket> <rounds>` asks the five reads of the
// contract `rounds` times, as fast as they answer, so a test measures what the engine spends on it and not the reader.
import { get } from "./openapi.mjs";

const [socket, rounds] = process.argv.slice(2);
for (let i = 0; i < Number(rounds); i++) for (const p of ["/v1/state", "/v1/space", "/v1/items", "/v1/history", "/v1/totals"]) await get(socket, p);
