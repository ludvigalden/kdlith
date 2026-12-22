// Typing a record's values by position: the decoder a generated reader
// reads each field block, list, map, enum member and union variant
// through, with no lookup by name and no copy of the bytes.

import { Cursor, Malformed, textOf } from "./bytes.ts";
import type { Layout } from "./layout.ts";
import { type Asset, RawKDL, type RawSchema, type Ref, Secret, type ValueExpr, WITHHELD } from "./values.ts";
import { position, reference, Tag } from "./wire.ts";

/**
 * Why a record does not fit the type generated for it: where in it
 * (field names, list positions and map keys, outermost first) and what
 * was wrong there.
 */
export class Mismatch {
	readonly path: string[];
	readonly reason: string;

	constructor(reason: string) {
		this.path = [];
		this.reason = reason;
	}

	toString(): string {
		return this.path.length === 0 ? this.reason : `${this.path.join(".")}: ${this.reason}`;
	}
}

/** One variant of a union, as a generated reader describes it for matching a union written generically. */
export interface UnionVariant {
	readonly discriminator: string;
	readonly prefix?: string | undefined;
	/** Reads the loaded value as the variant's type, failing the decoder when it does not fit. */
	readonly accepts?: ((d: Decoder) => void) | undefined;
}

/** The position after the last varint `uv` read. */
let after = 0;

/** The unsigned LEB128 integer at `at`; its end is left in `after`. */
function uv(u8: Uint8Array, at: number, end: number): number {
	if (at >= end) throw new Malformed("the bytes end inside a value");
	let byte = u8[at++]!;
	if (byte < 0x80) {
		after = at;
		return byte;
	}
	let value = byte & 0x7f;
	let scale = 0x80;
	for (;;) {
		if (at >= end) throw new Malformed("the bytes end inside a value");
		byte = u8[at++]!;
		value += (byte & 0x7f) * scale;
		if (byte < 0x80) break;
		scale *= 0x80;
	}
	after = at;
	return value;
}

const TAG_NAMES = [
	"nothing",
	"null",
	"a bool",
	"a number",
	"a string",
	"a list",
	"a map",
	"a reference",
	"an asset",
	"raw KDL",
	"an object",
	"an enum member",
	"a union variant",
];

function tagName(tag: number): string {
	return TAG_NAMES[tag] ?? `value tag ${tag}`;
}

const MAX_I64 = 2n ** 63n - 1n;
const MIN_I64 = -(2n ** 63n);
const MAX_U64 = 2n ** 64n - 1n;

/**
 * A KDL integer spelling in any radix (an optional sign, a 0x, 0o or 0b
 * prefix, digits with underscores between them) as an exact bigint;
 * undefined when it spells none.
 */
export function parseInteger(text: string, signed: boolean): bigint | undefined {
	let body = text;
	let negative = false;
	if (body.startsWith("-")) {
		if (!signed) return undefined;
		negative = true;
		body = body.slice(1);
	} else if (body.startsWith("+")) {
		body = body.slice(1);
	}
	let radix = "";
	let digits = /^[0-9_]+$/;
	if (body.startsWith("0x")) {
		radix = "0x";
		digits = /^[0-9a-fA-F_]+$/;
		body = body.slice(2);
	} else if (body.startsWith("0o")) {
		radix = "0o";
		digits = /^[0-7_]+$/;
		body = body.slice(2);
	} else if (body.startsWith("0b")) {
		radix = "0b";
		digits = /^[01_]+$/;
		body = body.slice(2);
	}
	if (body === "" || body.startsWith("_") || !digits.test(body)) return undefined;
	let value = BigInt(radix + body.replaceAll("_", ""));
	if (negative) value = -value;
	if (signed ? value < MIN_I64 || value > MAX_I64 : value > MAX_U64) return undefined;
	return value;
}

/**
 * The decoder of one reading's values. A generated reader loads each
 * value into it (a field block's {@link Fields.next}, a list's
 * {@link List.next}, a map's {@link Entries.key} and
 * {@link Entries.value}) and types the loaded value with one call:
 * `string()`, `integer()`, `member(…)`, `fields(…)`… Its first failure
 * is kept; every value read after it is a placeholder, and each
 * container the failure happened in places it under its field,
 * position or key as it closes.
 */
export class Decoder {
	readonly layout: Layout;
	/** The bytes the record being read lies in. */
	u8: Uint8Array = new Uint8Array(0);
	/** The decoder's failure, null when it has none. */
	err: Mismatch | null = null;
	/** The loaded value: its tag and its body's [s, e). */
	tag = 0;
	s = 0;
	e = 0;
	/** The source and path the record's document was read from, for raw KDL. */
	document = "";
	private readonly trials: number[] = [];

	constructor(layout: Layout) {
		this.layout = layout;
	}

	/** Load the value at `at`, which its container ends by `end`, site wrappers removed; the position after it. */
	load(at: number, end: number): number {
		const u8 = this.u8;
		if (at >= end) return this.broken(end);
		let tag = u8[at]!;
		let n: number;
		try {
			n = uv(u8, at + 1, end);
		} catch {
			return this.broken(end);
		}
		let s = after;
		let e = s + n;
		if (e > end) return this.broken(end);
		const next = e;
		while (tag === Tag.Site) {
			try {
				let p = s;
				for (let skip = 0; skip < 7; skip++) {
					uv(u8, p, e);
					p = after;
				}
				if (p >= e) return this.broken(next);
				tag = u8[p]!;
				n = uv(u8, p + 1, e);
			} catch {
				return this.broken(next);
			}
			s = after;
			if (s + n > e) return this.broken(next);
			e = s + n;
		}
		this.tag = tag;
		this.s = s;
		this.e = e;
		return next;
	}

	private broken(end: number): number {
		this.fail("the wire form is malformed: the bytes end inside a value");
		this.tag = Tag.Absent;
		this.s = end;
		this.e = end;
		return end;
	}

	/** Whether the decoder has not failed yet, for a later {@link within}. */
	clean(): boolean {
		return this.err === null;
	}

	/** Record a failure, unless one is recorded; a placeholder for the value that failed. */
	fail(reason: string): never {
		if (this.err === null) this.err = new Mismatch(reason);
		return undefined as never;
	}

	/** Place a failure that happened since `clean` was taken under `segment`. */
	within(clean: boolean, segment: string): void {
		if (clean && this.err !== null) this.err.path.unshift(segment);
	}

	/** Fail: the loaded value is not what was expected. */
	expected(what: string): never {
		if (this.err === null) this.fail(`expected ${what}, found ${tagName(this.tag)}`);
		return undefined as never;
	}

	/**
	 * Begin trying the loaded value as one type; {@link accept} ends the
	 * trial. An inline union reads its members so, and a union written
	 * generically its variants.
	 */
	begin(): void {
		this.trials.push(this.tag, this.s, this.e, this.err === null ? 1 : 0);
	}

	/**
	 * End the trial {@link begin} began: whether the value fit. A failure
	 * the trial made is dropped, and the value is loaded again either way.
	 */
	accept(): boolean {
		const t = this.trials;
		const clean = t.pop()!;
		this.e = t.pop()!;
		this.s = t.pop()!;
		this.tag = t.pop()!;
		if (clean === 0) return false;
		if (this.err !== null) {
			this.err = null;
			return false;
		}
		return true;
	}

	/** Whether the loaded value is null. */
	isNull(): boolean {
		return this.tag === Tag.Null;
	}

	/**
	 * The loaded value of a `sensitivity=secret` field, typed by `read`
	 * unless the reading withheld it. A failure `read` makes quotes
	 * neither the value nor a key of it.
	 */
	secret<T>(read: () => T): Secret<T> {
		if (this.tag === Tag.String && this.text() === WITHHELD) return Secret.withheld();
		const clean = this.clean();
		const value = read();
		if (clean && this.err !== null) {
			this.err = new Mismatch("a withheld sensitive value does not fit its type");
			return Secret.withheld();
		}
		return Secret.of(value);
	}

	private text(): string {
		return textOf(this.u8, this.s, this.e);
	}

	/** A string value's text; an enum member written where a string type is declared reads as its name. */
	string(): string {
		if (this.err !== null) return "";
		if (this.tag === Tag.String) return textOf(this.u8, this.s, this.e);
		if (this.tag === Tag.Enum) {
			const type = uv(this.u8, this.s, this.e);
			const member = uv(this.u8, after, this.e);
			const name = this.layout.members(type)?.[member];
			if (name !== undefined) return name;
		}
		return this.expected("a string");
	}

	bool(): boolean {
		if (this.err === null && this.tag === Tag.Bool && this.e - this.s === 1) return this.u8[this.s] !== 0;
		return this.expected("a bool");
	}

	/** An Integer value as a number; one a number cannot hold exactly fails. */
	integer(): number {
		if (this.err !== null) return 0;
		if (this.tag !== Tag.Number) return this.expected("an Integer");
		const fast = this.digits(true);
		if (fast !== undefined) return fast;
		const text = this.text();
		const value = parseInteger(text, true);
		if (value === undefined) return this.fail(`${text} is not an Integer`);
		if (value > BigInt(Number.MAX_SAFE_INTEGER) || value < BigInt(Number.MIN_SAFE_INTEGER)) {
			return this.fail(`${text} is beyond what a number holds exactly (generate with --ts-integers bigint)`);
		}
		return Number(value);
	}

	/** An Integer value as a bigint. */
	bigInteger(): bigint {
		if (this.err !== null) return 0n;
		if (this.tag !== Tag.Number) return this.expected("an Integer");
		const text = this.text();
		const value = parseInteger(text, true);
		return value ?? this.fail(`${text} is not an Integer`);
	}

	/** A U64 value as a number; one a number cannot hold exactly fails. */
	u64(): number {
		if (this.err !== null) return 0;
		if (this.tag !== Tag.Number) return this.expected("a U64");
		const fast = this.digits(false);
		if (fast !== undefined) return fast;
		const text = this.text();
		const value = parseInteger(text, false);
		if (value === undefined) return this.fail(`${text} is not a U64`);
		if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
			return this.fail(`${text} is beyond what a number holds exactly (generate with --ts-integers bigint)`);
		}
		return Number(value);
	}

	/** A U64 value as a bigint. */
	bigU64(): bigint {
		if (this.err !== null) return 0n;
		if (this.tag !== Tag.Number) return this.expected("a U64");
		const text = this.text();
		const value = parseInteger(text, false);
		return value ?? this.fail(`${text} is not a U64`);
	}

	/** A plain decimal spelling of at most 15 digits, else undefined. */
	private digits(signed: boolean): number | undefined {
		const u8 = this.u8;
		let at = this.s;
		const end = this.e;
		let negative = false;
		if (signed && u8[at] === 0x2d) {
			negative = true;
			at++;
		}
		if (end - at < 1 || end - at > 15) return undefined;
		let value = 0;
		for (; at < end; at++) {
			const digit = u8[at]! - 0x30;
			if (digit < 0 || digit > 9) return undefined;
			value = value * 10 + digit;
		}
		return negative ? -value : value;
	}

	/** A finite number, as spelled. */
	decimal(): string {
		if (this.err !== null) return "";
		if (this.tag !== Tag.Number) return this.expected("a Decimal");
		const text = this.text();
		if (text === "#inf" || text === "#-inf" || text === "#nan") return this.fail(`${text} is not a finite Decimal`);
		return text;
	}

	/**
	 * An enum value's member among `members` (the enum's, in declaration
	 * order): by its index, or by its text when it was written as a string.
	 */
	member<M extends string>(members: readonly M[]): M {
		if (this.err !== null) return members[0]!;
		if (this.tag === Tag.Enum) {
			uv(this.u8, this.s, this.e);
			const at = uv(this.u8, after, this.e);
			const member = members[at];
			return member ?? this.fail(`member ${at} is out of range`);
		}
		if (this.tag === Tag.String) {
			const text = this.text();
			for (const member of members) if (member === text) return member;
			return this.fail(`${JSON.stringify(text)} is not a member`);
		}
		return this.expected("a string");
	}

	/**
	 * A union value's variant, by its index among `variants` (the union's,
	 * in declaration order), the variant's own value loaded; -1 when it
	 * fits none. A union written generically is matched as binding
	 * matches it: a map of one entry by its key, a string's or
	 * reference's text by a variant's prefix, else the first variant
	 * without a prefix that accepts it.
	 */
	variant(variants: readonly UnionVariant[]): number {
		if (this.err !== null) return -1;
		let text: string | undefined;
		switch (this.tag) {
			case Tag.Variant: {
				const end = this.e;
				uv(this.u8, this.s, end);
				const at = uv(this.u8, after, end);
				const form = after;
				this.load(form + 1, end);
				if (this.err !== null) return -1;
				if (at >= variants.length) {
					this.fail(`variant ${at} is out of range`);
					return -1;
				}
				return at;
			}
			case Tag.Map: {
				const end = this.e;
				if (uv(this.u8, this.s, end) === 1) {
					const next = this.load(after, end);
					if ((this.tag as number) === Tag.String && this.err === null) {
						const name = this.text();
						this.load(next, end);
						if (this.err !== null) return -1;
						for (let at = 0; at < variants.length; at++) {
							if (variants[at]!.discriminator === name) return at;
						}
						this.fail(`${name} is not a variant`);
						return -1;
					}
				}
				this.expected("one union variant");
				return -1;
			}
			case Tag.String:
				text = this.text();
				break;
			case Tag.Reference:
				text = reference(new Cursor(this.u8, this.s, this.e)).written;
				break;
			case Tag.Number:
			case Tag.Bool:
				break;
			default:
				this.expected("one union variant");
				return -1;
		}
		if (text !== undefined) {
			for (let at = 0; at < variants.length; at++) {
				const prefix = variants[at]!.prefix;
				if (prefix !== undefined && text.startsWith(prefix)) return at;
			}
		}
		for (let at = 0; at < variants.length; at++) {
			const variant = variants[at]!;
			if (variant.prefix !== undefined || variant.accepts === undefined) continue;
			this.begin();
			variant.accepts(this);
			if (this.accept()) return at;
		}
		this.expected("one union variant");
		return -1;
	}

	/** An object value's fields, read by position; one written as a map is read by its keys. */
	fields(names: readonly string[]): Fields {
		if (this.err === null) {
			if (this.tag === Tag.Object) {
				uv(this.u8, this.s, this.e);
				return this.block(after, this.e, names);
			}
			if (this.tag === Tag.Map) return this.named(names);
			this.expected("an object");
		}
		return new Fields(this, names, 0, 0, 0, true);
	}

	/** A field block at [at, end), read under its type's field names. */
	block(at: number, end: number, names: readonly string[]): Fields {
		let n: number;
		try {
			n = uv(this.u8, at, end);
		} catch {
			this.fail("the wire form is malformed: the bytes end inside a value");
			return new Fields(this, names, 0, 0, 0, true);
		}
		return new Fields(this, names, after, end, n, false);
	}

	private named(names: readonly string[]): Fields {
		const end = this.e;
		const n = uv(this.u8, this.s, end);
		let at = after;
		const held: number[] = new Array<number>(names.length * 3).fill(-1);
		for (let entry = 0; entry < n && this.err === null; entry++) {
			at = this.load(at, end);
			if (this.err !== null) break;
			if (this.tag !== Tag.String) {
				this.fail(`expected a string, found ${tagName(this.tag)}`);
				break;
			}
			const name = this.text();
			at = this.load(at, end);
			if (this.err !== null) break;
			let found = false;
			for (let field = 0; field < names.length; field++) {
				if (names[field] === name && held[field * 3] === -1) {
					held[field * 3] = this.tag;
					held[field * 3 + 1] = this.s;
					held[field * 3 + 2] = this.e;
					found = true;
					break;
				}
			}
			if (!found) this.fail(`${name} is not a field of the type`);
		}
		const fields = new Fields(this, names, 0, 0, names.length, false);
		fields.held = held;
		return fields;
	}

	/** A list value's elements. */
	list(): List {
		if (this.err === null && this.tag === Tag.List) {
			const n = uv(this.u8, this.s, this.e);
			return new List(this, after, this.e, n);
		}
		this.expected("a list");
		return new List(this, 0, 0, 0);
	}

	/** A map value's entries, in order. */
	entries(): Entries {
		if (this.err === null && this.tag === Tag.Map) {
			const n = uv(this.u8, this.s, this.e);
			return new Entries(this, after, this.e, n);
		}
		this.expected("a map");
		return new Entries(this, 0, 0, 0);
	}

	/** A reference value looking up in `domain`. */
	ref(domain: string): Ref {
		if (this.err !== null) return undefined as never;
		if (this.tag !== Tag.Reference) return this.expected("a reference");
		const ref = reference(new Cursor(this.u8, this.s, this.e));
		if (ref.domain !== domain) return this.fail(`a reference into ${ref.domain}, not ${domain}`);
		return ref;
	}

	/** Any single scalar, kept as bound. */
	valueExpr(): ValueExpr {
		if (this.err !== null) return { kind: "null" };
		switch (this.tag) {
			case Tag.Null:
				return { kind: "null" };
			case Tag.Bool:
				return { kind: "bool", value: this.bool() };
			case Tag.Number:
				return { kind: "number", value: this.text() };
			case Tag.String:
				return { kind: "string", value: this.text() };
		}
		return this.expected("a single scalar");
	}

	/** A raw KDL value: the verbatim text of a raw-bound node's children block. */
	rawKDL(): RawKDL {
		if (this.err !== null) return undefined as never;
		if (this.tag !== Tag.Raw) return this.expected("raw KDL");
		const c = new Cursor(this.u8, this.s, this.e);
		const text = c.str();
		const source = c.uvarint();
		const span = { start: position(c), end: position(c) };
		const namespace = c.optStr();
		const profile = c.optStr();
		let schema: RawSchema | undefined;
		if (c.flag()) {
			const name = c.str();
			const version = c.str();
			const digest = c.str();
			schema =
				profile === undefined
					? { namespace: namespace ?? "", schema: name, version, digest }
					: { namespace: namespace ?? "", schema: name, version, profile, digest };
		}
		const document = c.str();
		return new RawKDL(text, span, schema, source, document);
	}

	/** A resolved asset value. */
	asset(): Asset {
		if (this.err !== null) return undefined as never;
		if (this.tag !== Tag.Asset) return this.expected("an asset");
		const c = new Cursor(this.u8, this.s, this.e);
		const location = c.str();
		const source = c.str();
		const digest = c.optStr();
		const state = c.byte();
		if (state === 1) return this.fail(`the asset ${location} is not resolved`);
		return { location, source, digest };
	}

	/** The loaded value's label as a map key: its text, or a reference's spelling. */
	keyLabel(tag: number, s: number, e: number): string {
		if (tag === Tag.String) return textOf(this.u8, s, e);
		if (tag === Tag.Reference) return reference(new Cursor(this.u8, s, e)).written;
		return "";
	}
}

/** A field block: {@link next} loads the declared fields in declaration order; {@link end} closes it. */
export class Fields {
	readonly d: Decoder;
	readonly names: readonly string[];
	private pos: number;
	private readonly end_: number;
	private readonly n: number;
	private at = 0;
	private done: boolean;
	private clean: boolean;
	/** A block written as a map: each declared field's value (tag, start, end) by its key; -1 for none. */
	held: number[] | undefined;

	constructor(d: Decoder, names: readonly string[], pos: number, end: number, n: number, done: boolean) {
		this.d = d;
		this.names = names;
		this.pos = pos;
		this.end_ = end;
		this.n = n;
		this.done = done;
		this.clean = d.err === null;
		this.held = undefined;
	}

	/** Load the next declared field's value: false when it is absent, or the decoder has failed. */
	next(): boolean {
		const d = this.d;
		if (d.err !== null) return false;
		const at = this.at++;
		const held = this.held;
		if (held !== undefined) {
			if (at >= this.names.length || held[at * 3] === -1) return false;
			d.tag = held[at * 3]!;
			d.s = held[at * 3 + 1]!;
			d.e = held[at * 3 + 2]!;
			return true;
		}
		if (at >= this.n || this.done) return false;
		this.pos = d.load(this.pos, this.end_);
		return d.err === null && d.tag !== Tag.Absent;
	}

	/** Fail: the field just read is required. A placeholder for its value. */
	absent(): never {
		return this.d.fail("required field is absent");
	}

	/** Close the block: a failure inside it is placed under its field, and a field the type does not declare fails. */
	end(): void {
		const d = this.d;
		if (d.err !== null) {
			if (this.clean && this.at > 0 && this.at - 1 < this.names.length) d.within(true, this.names[this.at - 1]!);
			this.clean = false;
			return;
		}
		if (this.held !== undefined || this.done) return;
		this.done = true;
		for (let at = this.at; at < this.n; at++) {
			this.pos = d.load(this.pos, this.end_);
			if (d.err !== null) return;
			if (d.tag !== Tag.Absent) {
				d.fail(`${at < this.names.length ? this.names[at] : `#${at}`} is not a field of the type`);
				return;
			}
		}
		try {
			const c = new Cursor(d.u8, this.pos, this.end_);
			if (c.uvarint() > 0) d.fail(`${c.str()} is not a field of the type`);
		} catch (error) {
			d.fail(`the wire form is malformed: ${(error as Error).message}`);
		}
	}
}

/** A list's elements, loaded in order. */
export class List {
	readonly d: Decoder;
	/** How many elements the list holds. */
	readonly n: number;
	private pos: number;
	private readonly end_: number;
	private at = 0;
	private clean: boolean;

	constructor(d: Decoder, pos: number, end: number, n: number) {
		this.d = d;
		this.pos = pos;
		this.end_ = end;
		this.n = n;
		this.clean = d.err === null;
	}

	/** Load the next element. */
	next(): void {
		const d = this.d;
		if (d.err !== null || this.at >= this.n) {
			d.tag = Tag.Absent;
			return;
		}
		this.at++;
		this.pos = d.load(this.pos, this.end_);
	}

	/** Close the list: a failure inside it is placed under the position it happened at. */
	end(): void {
		if (this.clean && this.d.err !== null && this.at > 0) this.d.within(true, String(this.at - 1));
		this.clean = false;
	}
}

/** A map's entries, loaded in order: each entry's key, then its value. */
export class Entries {
	readonly d: Decoder;
	/** How many entries the map holds. */
	readonly n: number;
	private pos: number;
	private readonly end_: number;
	private at = 0;
	private clean: boolean;
	private keyTag = 0;
	private keyS = 0;
	private keyE = 0;

	constructor(d: Decoder, pos: number, end: number, n: number) {
		this.d = d;
		this.pos = pos;
		this.end_ = end;
		this.n = n;
		this.clean = d.err === null;
	}

	/** Load the next entry's key. */
	key(): void {
		const d = this.d;
		if (d.err !== null || this.at >= this.n) {
			d.tag = Tag.Absent;
			return;
		}
		this.at++;
		this.pos = d.load(this.pos, this.end_);
		this.keyTag = d.tag;
		this.keyS = d.s;
		this.keyE = d.e;
	}

	/** Load the entry's value, after its key. */
	value(): void {
		const d = this.d;
		if (d.err !== null) {
			d.tag = Tag.Absent;
			return;
		}
		this.pos = d.load(this.pos, this.end_);
	}

	/** Close the map: a failure inside it is placed under the key it happened at. */
	end(): void {
		const d = this.d;
		if (this.clean && d.err !== null && this.at > 0) d.within(true, d.keyLabel(this.keyTag, this.keyS, this.keyE));
		this.clean = false;
	}
}
