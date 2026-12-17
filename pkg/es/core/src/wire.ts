// kdlith-wire/1: batches, items and the parts of an item a typed
// reading reads (47_wire_contract.md).

import { Cursor, Malformed } from "./bytes.ts";
import { type Identity, type Location, type NodeId, type Position, type Qualifier, Ref, type Span } from "./values.ts";

/** The kdlith-wire/1 item kinds. */
export const ItemKind = {
	Document: 1,
	Record: 2,
	Declaration: 3,
	Contribution: 4,
	Import: 5,
	PendingBinding: 6,
	Expansion: 7,
	Diagnostic: 8,
	ScopeComplete: 9,
	Resolution: 10,
	Sources: 11,
	Link: 12,
} as const;

/** The kdlith-wire/1 value tags. */
export const Tag = {
	Absent: 0,
	Null: 1,
	Bool: 2,
	Number: 3,
	String: 4,
	List: 5,
	Map: 6,
	Reference: 7,
	Asset: 8,
	Raw: 9,
	Object: 10,
	Enum: 11,
	Variant: 12,
	Site: 13,
} as const;

/** The batch header's flags. */
export const BatchFlag = { Sites: 1, Origins: 1 << 1, Texts: 1 << 3 } as const;

/** A batch header's size. */
export const HEADER = 24;

/** One kdlith-wire/1 batch, as positions in the bytes that hold it. */
export interface Batch {
	flags: number;
	digest: bigint;
	count: number;
	/** The body's [start, end) in the bytes. */
	start: number;
	end: number;
}

/** The batch at `at` in `u8`, which ends at `end`; throws {@link Malformed}. */
export function batchAt(u8: Uint8Array, at: number, end: number): Batch {
	if (end - at < HEADER) throw new Malformed("the bytes end inside a batch header");
	if (u8[at] !== 0x4b || u8[at + 1] !== 0x44 || u8[at + 2] !== 0x4c || u8[at + 3] !== 0x57) {
		throw new Malformed("a batch does not begin with KDLW");
	}
	const version = u8[at + 4]! | (u8[at + 5]! << 8);
	if (version !== 1) throw new Malformed(`batch version ${version} is not kdlith-wire/1`);
	const count = (u8[at + 8]! | (u8[at + 9]! << 8) | (u8[at + 10]! << 16) | (u8[at + 11]! << 24)) >>> 0;
	const length = (u8[at + 12]! | (u8[at + 13]! << 8) | (u8[at + 14]! << 16) | (u8[at + 15]! << 24)) >>> 0;
	if (length > end - at - HEADER) throw new Malformed("the bytes end inside a batch");
	const digest = new Cursor(u8, at + 16, at + 24).fixed64();
	return {
		flags: u8[at + 6]! | (u8[at + 7]! << 8),
		digest,
		count,
		start: at + HEADER,
		end: at + HEADER + length,
	};
}

/** Each item of every batch in `bytes`: its kind and its payload's [start, end). */
export function eachItem(
	bytes: Uint8Array,
	each: (kind: number, start: number, end: number, batch: Batch) => void,
): void {
	let at = 0;
	while (at < bytes.length) {
		const batch = batchAt(bytes, at, bytes.length);
		const c = new Cursor(bytes, batch.start, batch.end);
		for (let item = 0; item < batch.count; item++) {
			const kind = c.uvarint();
			const [start, end] = c.span();
			each(kind, start, end, batch);
		}
		if (!c.done()) throw new Malformed("a batch holds more bytes than its items");
		at = batch.end;
	}
}

export function nodeId(c: Cursor): NodeId {
	return { source: c.uvarint(), index: c.uvarint() };
}

export function position(c: Cursor): Position {
	return { offset: c.uvarint(), line: c.uvarint(), column: c.uvarint() };
}

export function location(c: Cursor): Location {
	return { source: c.uvarint(), start: position(c), end: position(c) };
}

export function identity(c: Cursor): Identity {
	return { domain: c.str(), name: c.strings() };
}

/** A reference body. */
export function reference(c: Cursor): Ref {
	const domain = c.str();
	const name = c.strings();
	const written = c.str();
	const n = c.count();
	const qualifiers: Qualifier[] = [];
	for (let at = 0; at < n; at++) qualifiers.push({ name: c.str(), value: c.str() });
	const context = c.optStr();
	return new Ref(domain, name, written, qualifiers, context, location(c));
}

/** What a record or declaration item holds before its field block. */
export interface Head {
	node: number;
	type: number;
	id: NodeId;
	origin: number;
	validation: number;
	span: Span;
	site: Location | undefined;
	parent: NodeId | undefined;
	identity: Identity | undefined;
}

/** A record's or declaration's head; the cursor is left at its field block. */
export function head(c: Cursor, kind: number): Head {
	const node = c.uvarint();
	const type = c.uvarint();
	const id = nodeId(c);
	const origin = c.uvarint();
	const validation = c.byte();
	const start = c.uvarint();
	const span = { start, end: start + c.uvarint() };
	let site: Location | undefined;
	const form = c.byte();
	if (form === 1) {
		site = location(c);
	} else if (form === 2) {
		const line = c.uvarint();
		const column = c.uvarint();
		const endLine = line + c.uvarint();
		const endColumn = c.uvarint();
		site = {
			source: id.source,
			start: { offset: span.start, line, column },
			end: { offset: span.end, line: endLine, column: endColumn },
		};
	} else if (form !== 0) {
		throw new Malformed(`unknown site form ${form}`);
	}
	const parent = c.flag() ? nodeId(c) : undefined;
	const identity_ = kind === ItemKind.Declaration ? identity(c) : undefined;
	return { node, type, id, origin, validation, span, site, parent, identity: identity_ };
}

/** Step over the location a site wrapper begins with. */
export function skipSite(c: Cursor): void {
	for (let at = 0; at < 7; at++) c.uvarint();
}
