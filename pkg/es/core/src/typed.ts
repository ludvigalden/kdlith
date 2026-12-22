// Typed readings: the batches of a reading typed by a generated reader's
// handlers, record by record, by position.

import { Cursor, Malformed, textOf } from "./bytes.ts";
import type { Entry, ReadOptions, ReadResult, Schema } from "./core.ts";
import { Decoder, type Fields, type Mismatch } from "./decode.ts";
import { type Diagnostic, diagnosticAt } from "./diagnostics.ts";
import { hex, KdlithError, Status } from "./errors.ts";
import type { Host } from "./host.ts";
import type { Field, Layout } from "./layout.ts";
import { type Link, linkAt, Reading } from "./links.ts";
import { type Identity, type Location, type NodeId, Payload, type Span } from "./values.ts";
import { BatchFlag, batchAt, head, ItemKind, location, reference, skipSite, Tag } from "./wire.ts";

/** The role of an item node: what its items read as. */
export type Role = "record" | "declaration";

/** What a generated reader's items read as: each type's name with its value. */
export interface ItemValue {
	typeName: string;
	value: unknown;
}

/**
 * A generated reader's handler of the items of one type, of one role:
 * for one node (`node`), or for every node of the type.
 */
export interface Handler<I extends ItemValue> {
	role: Role;
	node?: string | undefined;
	type: I["typeName"];
	/** Read the item's field block by position. */
	read(fields: Fields): I["value"];
}

/** A generated reader's handlers, and the name its mismatches give: "schema NAME". */
export interface Processor<I extends ItemValue> {
	name: string;
	handlers: readonly Handler<I>[];
}

/**
 * A record a generated reader could not read as its type
 * (KDLITH-GEN003): the processor disagrees with the definition the
 * record was read under.
 */
export class MismatchError extends Error {
	override name = "MismatchError";
	static readonly code = "KDLITH-GEN003";
	readonly processor: string;
	readonly role: Role;
	readonly type: string;
	/** Where in the record and why; undefined when the processor has no handler for the record. */
	readonly mismatch: Mismatch | undefined;

	constructor(processor: string, role: Role, type: string, mismatch: Mismatch | undefined) {
		super(
			`processor ${processor} disagrees with its definition: ${role} items of type ${type}: ${mismatch === undefined ? "no handler" : mismatch.toString()}`,
		);
		this.processor = processor;
		this.role = role;
		this.type = type;
		this.mismatch = mismatch;
	}
}

/** Where one value of a record was written: its path from the record (a field's name, then list positions and map keys, joined by dots) and its location. */
export interface Site extends Location {
	path: string;
}

/** What every record and declaration carries beside its value. */
export interface RecordHead {
	role: Role;
	node: NodeId;
	nodeName: string;
	/** A declaration's: the domain it registers in and its name's segments. */
	identity: Identity | undefined;
	/** The byte span of the node. */
	span: Span;
	/** Where the node was written, when the reading carries it. */
	site: Location | undefined;
	/** The nearest enclosing node whose role yields an item; undefined at the document's root level. */
	parent: NodeId | undefined;
	/** The path of the document the record was read from. */
	document: string;
	/** Where its field values were written, and each element of a list or map field, under `ReadOptions.sites`. */
	sites: Site[];
}

/**
 * One record or declaration: its value as the processor's type for it,
 * or, when it does not fit, the mismatch. Narrow it on `error`, then on
 * `typeName`.
 */
export type TypedRecord<I extends ItemValue> = RecordHead &
	((I & { error: undefined }) | { typeName: string; value: undefined; error: MismatchError });

/** One item of a typed reading, in stream order. */
export type Item<I extends ItemValue> =
	| { kind: "document"; source: number; path: string; text?: string | undefined }
	| { kind: "record"; record: TypedRecord<I> }
	| { kind: "diagnostic"; diagnostic: Diagnostic }
	| { kind: "link"; link: Link }
	/** Another item, kept as its kdlith-wire/1 kind and payload. */
	| { kind: "other"; code: number; payload: Payload };

/**
 * The site of the value at `path` (field names, list positions and map
 * keys from the record down), or of its nearest enclosing value that has
 * one.
 */
export function siteOf(record: RecordHead, ...path: string[]): Site | undefined {
	for (let n = path.length; n > 0; n--) {
		const want = path.slice(0, n).join(".");
		for (const site of record.sites) if (site.path === want) return site;
	}
	return undefined;
}

/** A callback of each item; returning `false` stops the reading. */
// biome-ignore lint/suspicious/noConfusingVoidType: a callback that returns nothing reads on
export type Each<I extends ItemValue> = (item: Item<I>) => boolean | undefined | void;

interface NodeHandler<I extends ItemValue> {
	type: number;
	handler: Handler<I> | undefined;
	fields: readonly Field[];
	names: readonly string[];
}

/** The handler of a role's items of `typeName` bound by `node`: the node's own, else the type's. */
function handlerOf<I extends ItemValue>(
	processor: Processor<I>,
	role: Role,
	node: string,
	typeName: string,
): Handler<I> | undefined {
	let any: Handler<I> | undefined;
	for (const handler of processor.handlers) {
		if (handler.role !== role || handler.type !== typeName) continue;
		if (handler.node === node) return handler;
		if (handler.node === undefined && any === undefined) any = handler;
	}
	return any;
}

function malformed(error: unknown): KdlithError {
	return new KdlithError(Status.Decode, `an item is malformed: ${(error as Error).message}`, [], { cause: error });
}

/** The typing of one reading's batches. */
class Stream<I extends ItemValue> {
	private readonly schema: Schema;
	private readonly processor: Processor<I>;
	private readonly each: Each<I>;
	private readonly decoder: Decoder;
	private readonly documents = new Map<number, string>();
	/** Whether the batch being read carries documents' texts. */
	private texts = false;
	private readonly handlers: (NodeHandler<I> | undefined)[] = [];

	constructor(schema: Schema, processor: Processor<I>, each: Each<I>) {
		this.schema = schema;
		this.processor = processor;
		this.each = each;
		this.decoder = new Decoder(schema.layout);
	}

	/** Type the batches in bytes `[start, end)`; false once `each` stopped the reading. */
	batches(bytes: Uint8Array, start: number, end: number): boolean {
		let at = start;
		while (at < end) {
			let batch: ReturnType<typeof batchAt>;
			try {
				batch = batchAt(bytes, at, end);
			} catch (error) {
				throw new KdlithError(Status.Decode, (error as Error).message, [], { cause: error });
			}
			if (batch.digest !== this.schema.digest) {
				throw new KdlithError(
					Status.Digest,
					`a batch is for schema digest ${hex(batch.digest)}, the reader's schema is ${hex(this.schema.digest)}`,
				);
			}
			const sites = (batch.flags & BatchFlag.Sites) !== 0;
			this.texts = (batch.flags & BatchFlag.Texts) !== 0;
			const c = new Cursor(bytes, batch.start, batch.end);
			for (let n = 0; n < batch.count; n++) {
				let item: Item<I>;
				try {
					const kind = c.uvarint();
					const [itemStart, itemEnd] = c.span();
					item = this.item(kind, bytes, itemStart, itemEnd, sites);
				} catch (error) {
					if (error instanceof KdlithError) throw error;
					throw malformed(error);
				}
				if (this.each(item) === false) return false;
			}
			at = batch.end;
		}
		return true;
	}

	private item(kind: number, bytes: Uint8Array, start: number, end: number, sites: boolean): Item<I> {
		switch (kind) {
			case ItemKind.Record:
			case ItemKind.Declaration:
				return { kind: "record", record: this.record(kind, bytes, start, end, sites) };
			case ItemKind.Document: {
				const c = new Cursor(bytes, start, end);
				const source = c.uvarint();
				const path = c.str();
				this.documents.set(source, path);
				if (!this.texts) return { kind: "document", source, path };
				c.optStr();
				if (c.flag()) {
					c.optStr();
					c.str();
				}
				return { kind: "document", source, path, text: c.str() };
			}
			case ItemKind.Diagnostic:
				return { kind: "diagnostic", diagnostic: diagnosticAt(bytes, start, end) };
			case ItemKind.Link:
				return { kind: "link", link: linkAt(bytes, start, end) };
			default:
				return { kind: "other", code: kind, payload: new Payload(bytes.subarray(start, end)) };
		}
	}

	private record(kind: number, bytes: Uint8Array, start: number, end: number, sites: boolean): TypedRecord<I> {
		const c = new Cursor(bytes, start, end);
		const h = head(c, kind);
		const layout = this.schema.layout;
		const role: Role = kind === ItemKind.Declaration ? "declaration" : "record";
		let cached = this.handlers[h.node];
		const nodeName = layout.nodeName(h.node);
		const typeName = h.type !== 0 ? layout.typeName(h.type) : nodeName;
		if (cached === undefined || cached.type !== h.type) {
			const fields = layout.blockFields(h.node, h.type);
			cached = {
				type: h.type,
				handler: handlerOf(this.processor, role, nodeName, typeName),
				fields,
				names: fields.map((field) => field.name),
			};
			this.handlers[h.node] = cached;
		}
		const blockStart = c.at;
		let value: unknown;
		let error: MismatchError | undefined;
		if (cached.handler === undefined) {
			error = new MismatchError(this.processor.name, role, typeName, undefined);
		} else {
			const d = this.decoder;
			d.u8 = bytes;
			d.err = null;
			const f = d.block(blockStart, end, cached.names);
			value = cached.handler.read(f);
			f.end();
			if (d.err !== null) {
				error = new MismatchError(this.processor.name, role, typeName, d.err);
				value = undefined;
			}
		}
		return {
			role,
			node: h.id,
			nodeName,
			typeName,
			identity: h.identity,
			span: h.span,
			site: h.site,
			parent: h.parent,
			document: this.documents.get(h.id.source) ?? "",
			sites: sites ? sitesOf(layout, bytes, blockStart, end, cached.fields) : [],
			value,
			error,
		} as TypedRecord<I>;
	}
}

/** The sites a field block's values, their list and map elements, and under `valueSites` the values within them, carry. */
function sitesOf(layout: Layout, bytes: Uint8Array, start: number, end: number, fields: readonly Field[]): Site[] {
	const c = new Cursor(bytes, start, end);
	const out: Site[] = [];
	const n = c.count();
	for (let at = 0; at < n; at++) {
		const tag = c.byte();
		const [s, e] = c.span();
		if (tag === Tag.Absent) continue;
		sited(layout, bytes, tag, s, e, at < fields.length ? fields[at]!.name : `#${at}`, out);
	}
	const extras = c.count();
	for (let at = 0; at < extras; at++) {
		const name = c.str();
		const tag = c.byte();
		const [s, e] = c.span();
		sited(layout, bytes, tag, s, e, name, out);
	}
	return out;
}

function sited(
	layout: Layout,
	bytes: Uint8Array,
	tag: number,
	start: number,
	end: number,
	path: string,
	out: Site[],
): void {
	let c = new Cursor(bytes, start, end);
	if (tag === Tag.Site) {
		const at = location(c);
		tag = c.byte();
		const [s, e] = c.span();
		out.push({ path, source: at.source, start: at.start, end: at.end });
		c = new Cursor(bytes, s, e);
	}
	if (tag === Tag.List) {
		const n = c.count();
		for (let at = 0; at < n; at++) {
			const inner = c.byte();
			const [s, e] = c.span();
			sited(layout, bytes, inner, s, e, `${path}.${at}`, out);
		}
	} else if (tag === Tag.Map) {
		const n = c.count();
		for (let at = 0; at < n; at++) {
			let keyTag = c.byte();
			let [ks, ke] = c.span();
			while (keyTag === Tag.Site) {
				const k = new Cursor(bytes, ks, ke);
				skipSite(k);
				keyTag = k.byte();
				[ks, ke] = k.span();
			}
			const inner = c.byte();
			const [s, e] = c.span();
			let key = "";
			if (keyTag === Tag.String) key = textOf(bytes, ks, ke);
			else if (keyTag === Tag.Reference) key = reference(new Cursor(bytes, ks, ke)).written;
			sited(layout, bytes, inner, s, e, `${path}.${key}`, out);
		}
	} else if (tag === Tag.Object) {
		const type = layout.types[c.uvarint()];
		const fields = type?.kind === "object" ? type.fields : [];
		const n = c.count();
		for (let at = 0; at < n; at++) {
			const inner = c.byte();
			const [s, e] = c.span();
			if (inner === Tag.Absent) continue;
			sited(layout, bytes, inner, s, e, `${path}.${at < fields.length ? fields[at]!.name : `#${at}`}`, out);
		}
		const extras = c.count();
		for (let at = 0; at < extras; at++) {
			const name = c.str();
			const inner = c.byte();
			const [s, e] = c.span();
			sited(layout, bytes, inner, s, e, `${path}.${name}`, out);
		}
	} else if (tag === Tag.Variant) {
		const type = layout.types[c.uvarint()];
		const variant = c.uvarint();
		const form = c.byte();
		const inner = c.byte();
		const [s, e] = c.span();
		// A node form spells its discriminator; a scalar is the value.
		const name = (type?.kind === "union" ? type.variants[variant]?.discriminator : undefined) ?? `#${variant}`;
		sited(layout, bytes, inner, s, e, form === 0 ? `${path}.${name}` : path, out);
	}
}

/**
 * Reads documents under a schema into a generated reader's types. A
 * reader is immutable: {@link withOptions} and {@link withHost} make
 * another.
 */
export class TypedReader<I extends ItemValue> {
	readonly schema: Schema;
	readonly processor: Processor<I>;
	readonly options: ReadOptions;
	readonly host: Host;

	constructor(schema: Schema, processor: Processor<I>, options: ReadOptions = {}, host: Host = {}) {
		this.schema = schema;
		this.processor = processor;
		this.options = options;
		this.host = host;
	}

	/** Read with `options`. */
	withOptions(options: ReadOptions): TypedReader<I> {
		return new TypedReader(this.schema, this.processor, options, this.host);
	}

	/** Answer the reading's requests with `host`. */
	withHost(host: Host): TypedReader<I> {
		return new TypedReader(this.schema, this.processor, this.options, host);
	}

	/**
	 * Read `entries` (paths, or documents held in memory) synchronously,
	 * giving each item to `each` in stream order. Every answer of the
	 * host must be given at once. Returns whether an error diagnostic was
	 * among the items.
	 */
	read(entries: readonly Entry[], each: Each<I>): boolean {
		return this.readWith(entries, this.options, each).failed;
	}

	/** Read `entries`, waiting for the host's answers that are promises. */
	async readAsync(entries: readonly Entry[], each: Each<I>): Promise<boolean> {
		return (await this.readWithAsync(entries, this.options, each)).failed;
	}

	/** @internal */
	readWith(entries: readonly Entry[], options: ReadOptions, each: Each<I>): ReadResult {
		const stream = new Stream(this.schema, this.processor, each);
		return this.schema.readBatches(entries, options, this.host, (bytes, start, end) =>
			stream.batches(bytes, start, end),
		);
	}

	/** @internal */
	readWithAsync(entries: readonly Entry[], options: ReadOptions, each: Each<I>): Promise<ReadResult> {
		const stream = new Stream(this.schema, this.processor, each);
		return this.schema.readBatchesAsync(entries, options, this.host, (bytes, start, end) =>
			stream.batches(bytes, start, end),
		);
	}

	/**
	 * Type batches a reading wrote earlier (kdlith-wire/1 batches back to
	 * back, as `kdlith vet data --format wire` writes them) under the
	 * reader's schema, giving each item to `each` in stream order.
	 */
	decode(batches: Uint8Array, each: Each<I>): void {
		try {
			new Stream(this.schema, this.processor, each).batches(batches, 0, batches.length);
		} catch (error) {
			if (error instanceof Malformed) throw new KdlithError(Status.Decode, error.message);
			throw error;
		}
	}

	/** Read `entries` whole, linked: the reader's options with links on. */
	collect(entries: readonly Entry[]): Reading<I> {
		const reading = new Reading<I>();
		reading.failed = this.readWith(entries, { ...this.options, links: true }, (item) => reading.add(item)).failed;
		return reading;
	}

	/** Read `entries` whole, linked, waiting for the host's answers that are promises. */
	async collectAsync(entries: readonly Entry[]): Promise<Reading<I>> {
		const reading = new Reading<I>();
		const result = await this.readWithAsync(entries, { ...this.options, links: true }, (item) => reading.add(item));
		reading.failed = result.failed;
		return reading;
	}
}
