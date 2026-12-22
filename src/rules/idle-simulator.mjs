/**
 * src/rules/idle-simulator.mjs — a booted device simulator no session used for `idleMinutes`. A booted device is the
 * root of a process tree whose command names the device's folder (`.../Devices/<device id>/`); a session uses it
 * through a process outside that tree that names the device id (a build, an install, a screenshot). The engine's
 * start counts as a use, so a device goes only after the minutes pass under one engine.
 */

import { childMap, subtree } from "../proc.mjs";
import { createQuiet, roots } from "../shapes.mjs";

const DEVICE = /\/Devices\/([0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12})\//i;
const quiet = createQuiet();

/** The device id a booted simulator's process names in its folder, or null. */
export const deviceOf = (command) => (typeof command === "string" ? (DEVICE.exec(command)?.[1]?.toUpperCase() ?? null) : null);

export default {
	name: "idle-simulator",
	about: "a booted device simulator no session used for its idle minutes",
	subject: "process",
	owner: "none",
	rebuildable: false,
	act: "end",
	on: true,
	marks: { idleMinutes: 30 },
	find({ processes, now = Date.now(), quietDevices: q = quiet }) {
		const kids = childMap(processes);
		const booted = roots(processes.filter((p) => deviceOf(p.command)));
		q.sweep(booted.map((p) => deviceOf(p.command)));
		return booted.map((p) => {
			const device = deviceOf(p.command);
			const own = new Set(subtree(p, kids).map((t) => t.pid));
			const used = processes.some((o) => !own.has(o.pid) && typeof o.command === "string" && o.command.toUpperCase().includes(device));
			return { ...p, device, quietMs: q.quiet(device, now, used, (_, u) => u) };
		});
	},
	idle({ quietMs }, { idleMinutes }) {
		return quietMs >= idleMinutes * 60_000 ? null : `a session used it within ${idleMinutes} minutes`;
	},
};
