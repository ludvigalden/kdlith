// A compiled schema's kdlith-wire/1 index tables, as the core hands
// them out (48_core_abi.md, "The schema layout").

import { Cursor, Malformed } from "./bytes.ts";

/** How a built-in or scalar-like value is written. */
export const Scalar = {
	Text: 0,
	Bool: 1,
	U64: 2,
	Integer: 3,
	Decimal: 4,
	Any: 5,
	Reference: 6,
	Asset: 7,
	Raw: 8,
} as const;

/** How one value is written: by the declared type it names, or generically. */
export type Shape =
	| { kind: "unknown" }
	| { kind: "scalar"; scalar: number }
	| { kind: "named"; type: number }
	| { kind: "list" | "optional" | "nullable"; elem: Shape }
	| { kind: "map"; key: Shape; elem: Shape };

/** One field of an object type or a node-local item type; its index is its position. */
export interface Field {
	name: string;
	shape: Shape;
}

/** One variant of a union type; its index is its position. */
export interface Variant {
	discriminator: string;
	prefix: string | undefined;
	shape: Shape;
}

/** One type of the catalog, by its kdlith-wire/1 index. */
export type TypeEntry =
	| { name: string; kind: "scalar"; scalar: number }
	| { name: string; kind: "enum"; members: string[] }
	| { name: string; kind: "object"; fields: Field[] }
	| { name: string; kind: "union"; variants: Variant[] }
	| { name: string; kind: "map"; key: Shape; value: Shape }
	| { name: string; kind: "codec"; value: Shape }
	| { name: string; kind: "template" };

/** One node binding, by its kdlith-wire/1 index. */
export interface NodeEntry {
	name: string;
	type: number;
	typeName: string;
	/** The node-local item type's fields, for an item node bound without type=. */
	local: Field[] | undefined;
}

/**
 * A compiled schema's kdlith-wire/1 index tables: every type and node by
 * its index, enough to restore the names a field block, an enum member
 * or a union variant stands for.
 */
export class Layout {
	readonly digest: bigint;
	readonly types: readonly TypeEntry[];
	readonly nodes: readonly NodeEntry[];

	constructor(digest: bigint, types: TypeEntry[], nodes: NodeEntry[]) {
		this.digest = digest;
		this.types = types;
		this.nodes = nodes;
	}

	/** The name of the type at `type`, "" when there is none. */
	typeName(type: number): string {
		return this.types[type]?.name ?? "";
	}

	/** The name of the node at `node`, "" when there is none. */
	nodeName(node: number): string {
		return this.nodes[node]?.name ?? "";
	}

	/** The members of the enum at `type`, when it is one. */
	members(type: number): readonly string[] | undefined {
		const entry = this.types[type];
		return entry?.kind === "enum" ? entry.members : undefined;
	}

	/** The fields a record's field block is written in: its type's, else its node's local type's. */
	blockFields(node: number, type: number): readonly Field[] {
		if (type !== 0) {
			const entry = this.types[type];
			if (entry?.kind === "object") return entry.fields;
		}
		return this.nodes[node]?.local ?? [];
	}

	/** Read the layout bytes kdlith_schema_layout hands out. */
	static parse(bytes: Uint8Array): Layout {
		if (bytes.length < 14 || bytes[0] !== 0x4b || bytes[1] !== 0x44 || bytes[2] !== 0x4c || bytes[3] !== 0x4c) {
			throw new Malformed("not a kdlith schema layout");
		}
		const version = bytes[4]! | (bytes[5]! << 8);
		if (version !== 1) throw new Malformed(`schema layout version ${version} is not 1`);
		const c = new Cursor(bytes, 6);
		const digest = c.fixed64();
		const types: TypeEntry[] = [];
		const typeCount = c.count();
		for (let at = 0; at < typeCount; at++) types.push(typeEntry(c, c.str()));
		const nodes: NodeEntry[] = [];
		const nodeCount = c.count();
		for (let at = 0; at < nodeCount; at++) {
			const name = c.str();
			const type = c.uvarint();
			const typeName = c.str();
			const local = c.byte() !== 0 ? fields(c) : undefined;
			nodes.push({ name, type, typeName, local });
		}
		if (!c.done()) throw new Malformed("bytes follow the schema layout");
		return new Layout(digest, types, nodes);
	}
}

function typeEntry(c: Cursor, name: string): TypeEntry {
	const kind = c.byte();
	switch (kind) {
		case 0:
			return { name, kind: "scalar", scalar: c.byte() };
		case 1: {
			const members = [];
			const n = c.count();
			for (let at = 0; at < n; at++) members.push(c.str());
			return { name, kind: "enum", members };
		}
		case 2:
			return { name, kind: "object", fields: fields(c) };
		case 3: {
			const variants: Variant[] = [];
			const n = c.count();
			for (let at = 0; at < n; at++) {
				const discriminator = c.str();
				const prefix = c.optStr();
				variants.push({ discriminator, prefix, shape: shape(c) });
			}
			return { name, kind: "union", variants };
		}
		case 4: {
			const key = shape(c);
			return { name, kind: "map", key, value: shape(c) };
		}
		case 5:
			return { name, kind: "codec", value: shape(c) };
		case 6:
			return { name, kind: "template" };
		default:
			throw new Malformed(`unknown type kind ${kind}`);
	}
}

function fields(c: Cursor): Field[] {
	const out: Field[] = [];
	const n = c.count();
	for (let at = 0; at < n; at++) {
		const name = c.str();
		out.push({ name, shape: shape(c) });
	}
	return out;
}

function shape(c: Cursor): Shape {
	const kind = c.byte();
	switch (kind) {
		case 0:
			return { kind: "unknown" };
		case 1:
			return { kind: "scalar", scalar: c.byte() };
		case 2:
			return { kind: "named", type: c.uvarint() };
		case 3:
			return { kind: "list", elem: shape(c) };
		case 4: {
			const key = shape(c);
			return { kind: "map", key, elem: shape(c) };
		}
		case 5:
			return { kind: "optional", elem: shape(c) };
		case 6:
			return { kind: "nullable", elem: shape(c) };
		default:
			throw new Malformed(`unknown shape ${kind}`);
	}
}
