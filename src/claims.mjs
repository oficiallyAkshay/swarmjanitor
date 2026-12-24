/**
 * src/claims.mjs — the claimed space beside the real change in free disk, each hour.
 * `claim(record)` adds the `freedBytes` of each folder removal that was done; `line()` gives
 * `{ claimedBytes, freeChangeBytes }` for the time since the last line: the space the acts claimed, and how much the free
 * disk really rose (it falls when the Mac writes more than the acts freed, so it can be negative). Then it starts again.
 * A claim much over the real rise is a count that cannot be shown to anyone.
 */
export function claimMeter({ freeBytes }) {
	const read = () => {
		try {
			const n = freeBytes();
			return Number.isFinite(n) ? n : null;
		} catch {
			return null;
		}
	};
	let claimed = 0;
	let from = read();
	return {
		claim(record) {
			if (record?.done && record.act === "remove" && Number.isFinite(record.freedBytes)) claimed += record.freedBytes;
		},
		line() {
			const now = read();
			const out = { claimedBytes: claimed, freeChangeBytes: now !== null && from !== null ? now - from : null };
			claimed = 0;
			if (now !== null) from = now;
			return out;
		},
	};
}
