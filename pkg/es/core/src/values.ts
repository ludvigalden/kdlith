// The values a typed reading holds beyond JavaScript's own, and their
// JSON: the form the Rust crate's serde serialization writes.

/** A place in a document: its byte offset, line and column. */
export interface Position {
	offset: number;
	line: number;
	column: number;
}

/** A span of a document, by its source and both positions. */
export interface Location {
	source: number;
	start: Position;
	end: Position;
}

/** A byte span: its start and end offsets. */
export interface Span {
	start: number;
	end: number;
}

/** A node of a document: its source and its index in it. */
export interface NodeId {
	source: number;
	index: number;
}

/** What a declaration registers: its domain and its name's segments. */
export interface Identity {
	domain: string;
	name: string[];
}

/** A finite number, kept as spelled. */
export type Decimal = string;

/** One qualifier of a reference, by name. */
export interface Qualifier {
	name: string;
	value: string;
}

/**
 * A reference to a declaration: the domain it looks up in, the name it
 * names, as the document wrote it, and where. A reading resolves it
 * against its declarations ({@link Reading.resolve}). Its JSON is its
 * spelling.
 */
export class Ref {
	readonly domain: string;
	readonly name: readonly string[];
	readonly written: string;
	readonly qualifiers: readonly Qualifier[];
	readonly context: string | undefined;
	readonly site: Location;

	constructor(
		domain: string,
		name: readonly string[],
		written: string,
		qualifiers: readonly Qualifier[],
		context: string | undefined,
		site: Location,
	) {
		this.domain = domain;
		this.name = name;
		this.written = written;
		this.qualifiers = qualifiers;
		this.context = context;
		this.site = site;
	}

	toJSON(): string {
		return this.written;
	}

	toString(): string {
		return this.written;
	}
}

/** A resolved asset: its location in its source, and its content digest when its type records one. */
export interface Asset {
	location: string;
	source: string;
	digest?: string | undefined;
}

/** A span of a document by both of its positions. */
export interface SourceSpan {
	start: Position;
	end: Position;
}

/** The used schema a validating reading read a raw subtree with. */
export interface RawSchema {
	namespace: string;
	schema: string;
	version: string;
	profile?: string | undefined;
	digest: string;
}

/**
 * The verbatim KDL of a raw-bound node's children block, between its
 * braces, with where it sits in the host document. Its JSON leaves out
 * the source and the document, as the Rust form does.
 */
export class RawKDL {
	readonly text: string;
	readonly span: SourceSpan;
	readonly schema: RawSchema | undefined;
	/** The host document's source. */
	readonly source: number;
	/** The host document's path, as the reading showed it. */
	readonly document: string;

	constructor(text: string, span: SourceSpan, schema: RawSchema | undefined, source: number, document: string) {
		this.text = text;
		this.span = span;
		this.schema = schema;
		this.source = source;
		this.document = document;
	}

	toJSON(): { text: string; span: SourceSpan; schema?: RawSchema } {
		return this.schema === undefined
			? { text: this.text, span: this.span }
			: { text: this.text, span: this.span, schema: this.schema };
	}
}

/** What a reading gives in place of a secret it withholds, and what a {@link Secret} writes itself as. */
export const WITHHELD = "[redacted]";

/** The method Node's console.log and util.inspect print a value by. */
const inspected: unique symbol = Symbol.for("nodejs.util.inspect.custom");

/**
 * A `sensitivity=secret` field: its value where the reading was asked
 * for secrets (`ReadOptions.secrets`), else withheld. It prints and
 * writes as JSON as "[redacted]" either way, so a record written to a
 * log shows no secret; a document's value spelled just so reads as
 * withheld.
 */
export class Secret<T> {
	readonly #held: { value: T } | undefined;

	private constructor(held: { value: T } | undefined) {
		this.#held = held;
	}

	/** A secret holding `value`. */
	static of<T>(value: T): Secret<T> {
		return new Secret({ value });
	}

	/** A secret the reading withheld. */
	static withheld<T>(): Secret<T> {
		return new Secret<T>(undefined);
	}

	/** Whether the reading withheld the value. */
	get withheld(): boolean {
		return this.#held === undefined;
	}

	/** The value; undefined where it was withheld. */
	get value(): T | undefined {
		return this.#held?.value;
	}

	toJSON(): string {
		return WITHHELD;
	}

	toString(): string {
		return WITHHELD;
	}

	[inspected](): string {
		return WITHHELD;
	}
}

/**
 * The bytes of an item read no further: a contribution's hold its secrets
 * where the reading was asked for them. It prints and stringifies as its
 * length alone, so an item written to a log shows none.
 */
export class Payload {
	readonly #held: Uint8Array;

	constructor(held: Uint8Array) {
		this.#held = held;
	}

	/** The item as the wire carries it. */
	bytes(): Uint8Array {
		return this.#held;
	}

	toJSON(): string {
		return `[${this.#held.length} bytes]`;
	}

	toString(): string {
		return this.toJSON();
	}

	[inspected](): string {
		return this.toJSON();
	}
}

/** Any single scalar, kept as bound: a number keeps its spelling. */
export type ValueExpr =
	| { kind: "null" }
	| { kind: "bool"; value: boolean }
	| { kind: "number"; value: string }
	| { kind: "string"; value: string };

/**
 * Compare two strings as Rust compares them: by their UTF-8 bytes,
 * which is code point order. JavaScript's `<` compares UTF-16 code
 * units, which differs only where a surrogate meets U+E000 to U+FFFF.
 */
export function compareText(a: string, b: string): number {
	if (a === b) return 0;
	const n = Math.min(a.length, b.length);
	for (let at = 0; at < n; at++) {
		const x = a.charCodeAt(at);
		const y = b.charCodeAt(at);
		if (x === y) continue;
		if (x >= 0xd800 && y >= 0xd800) return fixup(x) - fixup(y);
		return x - y;
	}
	return a.length - b.length;
}

/** A UTF-16 code unit at or above U+D800 placed in code point order. */
function fixup(unit: number): number {
	if (unit <= 0xdfff) return unit + 0x2000;
	return unit - 0x800;
}

function compareLists(a: readonly string[], b: readonly string[]): number {
	const n = Math.min(a.length, b.length);
	for (let at = 0; at < n; at++) {
		const c = compareText(a[at]!, b[at]!);
		if (c !== 0) return c;
	}
	return a.length - b.length;
}

function comparePosition(a: Position, b: Position): number {
	return a.offset - b.offset || a.line - b.line || a.column - b.column;
}

/**
 * Order references as the Rust reader does: by domain, the name's
 * segments, the spelling, the qualifiers, the context, and the site.
 */
export function compareRef(a: Ref, b: Ref): number {
	let c = compareText(a.domain, b.domain) || compareLists(a.name, b.name) || compareText(a.written, b.written);
	if (c !== 0) return c;
	const n = Math.min(a.qualifiers.length, b.qualifiers.length);
	for (let at = 0; at < n; at++) {
		const x = a.qualifiers[at]!;
		const y = b.qualifiers[at]!;
		c = compareText(x.name, y.name) || compareText(x.value, y.value);
		if (c !== 0) return c;
	}
	c = a.qualifiers.length - b.qualifiers.length;
	if (c !== 0) return c;
	if (a.context === undefined) {
		if (b.context !== undefined) return -1;
	} else {
		if (b.context === undefined) return 1;
		c = compareText(a.context, b.context);
		if (c !== 0) return c;
	}
	return (
		a.site.source - b.site.source ||
		comparePosition(a.site.start, b.site.start) ||
		comparePosition(a.site.end, b.site.end)
	);
}

/**
 * The map with its entries in compare's order of their keys: the order
 * a Rust BTreeMap holds them in, which the JSON form keeps.
 */
export function sortedMap<K, V>(map: Map<K, V>, compare: (a: K, b: K) => number): Map<K, V> {
	if (map.size < 2) return map;
	return new Map([...map].sort((a, b) => compare(a[0], b[0])));
}

/**
 * `value` as JSON, in the form the Rust crate's serde serialization
 * writes: a Map as an object in its order, a bigint as its digits, an
 * absent (undefined) property left out, a reference as its spelling.
 * JSON.stringify would refuse a bigint and write a Map as `{}`.
 */
export function stringify(value: unknown): string {
	switch (typeof value) {
		case "string":
			return JSON.stringify(value);
		case "number":
			if (!Number.isFinite(value)) return "null";
			return JSON.stringify(value);
		case "bigint":
			return value.toString();
		case "boolean":
			return value ? "true" : "false";
		case "undefined":
			return "null";
		case "object":
			break;
		default:
			throw new TypeError(`kdlith: cannot write a ${typeof value} as JSON`);
	}
	if (value === null) return "null";
	if (Array.isArray(value)) {
		let out = "[";
		for (let at = 0; at < value.length; at++) {
			if (at > 0) out += ",";
			out += stringify(value[at]);
		}
		return `${out}]`;
	}
	if (value instanceof Map) {
		let out = "{";
		let first = true;
		for (const [key, item] of value) {
			if (item === undefined) continue;
			if (!first) out += ",";
			first = false;
			const name = typeof key === "string" ? JSON.stringify(key) : stringify(key);
			if (!name.startsWith('"')) throw new TypeError("kdlith: a map's key does not write as a string");
			out += `${name}:${stringify(item)}`;
		}
		return `${out}}`;
	}
	const json = (value as { toJSON?: unknown }).toJSON;
	if (typeof json === "function") return stringify(json.call(value));
	let out = "{";
	let first = true;
	for (const key in value) {
		if (!Object.hasOwn(value, key)) continue;
		const item = (value as Record<string, unknown>)[key];
		if (item === undefined) continue;
		if (!first) out += ",";
		first = false;
		out += `${JSON.stringify(key)}:${stringify(item)}`;
	}
	return `${out}}`;
}
