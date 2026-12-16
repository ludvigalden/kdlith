// Statuses and the error a call into the core fails with.

import type { Diagnostic } from "./diagnostics.ts";

/** The statuses of kdlith.h, and this package's own below zero. */
export const Status = {
	OK: 0,
	ABI: 1,
	Argument: 2,
	Schema: 3,
	Digest: 4,
	Read: 5,
	Host: 6,
	State: 7,
	Callback: 8,
	Cancelled: 9,
	Internal: 10,
	Unsupported: 11,
	/** The core could not be found, compiled or instantiated. */
	Load: -1,
	/** A batch or a layout the core gave could not be read. */
	Decode: -2,
} as const;

export type Status = (typeof Status)[keyof typeof Status];

const names = new Map<number, string>(Object.entries(Status).map(([name, value]) => [value, name.toLowerCase()]));

/** A status's name: `digest`, `host`, `load`… */
export function statusName(status: number): string {
	return names.get(status) ?? `status ${status}`;
}

/**
 * Why a call into the core failed: its status, its message and, for a
 * schema that did not compile, its diagnostics.
 */
export class KdlithError extends Error {
	override name = "KdlithError";
	readonly status: number;
	readonly diagnostics: readonly Diagnostic[];

	constructor(status: number, message: string, diagnostics: readonly Diagnostic[] = [], options?: ErrorOptions) {
		super(`kdlith: ${message}`, options);
		this.status = status;
		this.diagnostics = diagnostics;
	}
}

/** The status of `error` when it is a {@link KdlithError}, else OK. */
export function statusOf(error: unknown): number {
	return error instanceof KdlithError ? error.status : Status.OK;
}

/** The error of a schema whose digest is not the one a generated reader was generated against. */
export function digestMismatch(schema: bigint, generated: bigint): KdlithError {
	return new KdlithError(
		Status.Digest,
		`the schema's digest is ${hex(schema)}, the reader was generated against ${hex(generated)}`,
	);
}

/** A digest as the 16 hex digits `vet schema` prints. */
export function hex(digest: bigint): string {
	return digest.toString(16).padStart(16, "0");
}
