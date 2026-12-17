// What a reading asks of its host (kdlith-callbacks/1, 49_core_callbacks.md):
// the files it reads, the context handlers its schema names and the
// computed defaults it leaves to the host. Every answer may be given
// synchronously or as a promise; a synchronous reading takes only the
// former.

import { Cursor, textOf, utf8Of, Writer } from "./bytes.ts";
import { Decoder } from "./decode.ts";
import { Layout } from "./layout.ts";
import { type Asset, type Location, type RawKDL, Ref } from "./values.ts";
import { location, reference, skipSite, Tag } from "./wire.ts";

/** The kdlith-callbacks/1 request kinds. */
export const Request = {
	Locate: 1,
	Read: 2,
	Stat: 3,
	List: 4,
	Handler: 5,
	Value: 6,
	Contributions: 7,
} as const;

/** The kdlith-callbacks/1 answer statuses. */
export const AnswerStatus = { OK: 0, NotFound: 1, Error: 2, Outside: 3 } as const;

/** A value now, or one to come: what a host's answer may be. */
export type Maybe<T> = T | PromiseLike<T>;

/** What a path names. */
export type EntryKind = "file" | "directory" | "link" | "other";

/** A file's or directory's kind and size. */
export interface Stat {
	kind: "file" | "directory" | "other";
	size: number;
}

/** One entry of a directory. */
export interface DirEntry {
	name: string;
	kind: EntryKind;
}

/**
 * The files a reading reads, as the host answers them. Each answers
 * `undefined` for a path that names nothing, and throws (or rejects)
 * with the reason it cannot answer. Paths are as the reading spells
 * them: an entry as it was added, an import resolved against its
 * document's location.
 */
export interface FileSystem {
	/** The canonical location of `path`, which the reading shows and resolves imports against. */
	locate(path: string): Maybe<string | undefined>;
	/** The bytes of the file at `path`; at most `max` of them when `max` is not 0. */
	read(path: string, max: number): Maybe<Uint8Array | string | undefined>;
	stat(path: string): Maybe<Stat | undefined>;
	/** The entries of the directory at `path`, in any order. */
	list(path: string): Maybe<DirEntry[] | undefined>;
}

/** A number as a generic value holds it: its spelling. */
export class KdlNumber {
	readonly text: string;

	constructor(text: string) {
		this.text = text;
	}

	valueOf(): number {
		return Number(this.text);
	}

	toString(): string {
		return this.text;
	}

	toJSON(): unknown {
		const raw = (JSON as { rawJSON?: (text: string) => unknown }).rawJSON;
		return raw !== undefined && /^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?$/.test(this.text)
			? raw(this.text)
			: this.text;
	}
}

/**
 * A generic value, as a handler's fields and a context are given and as
 * a host answers: null, a boolean, a number (its spelling), a string, a
 * list, a map by string keys, and, given only, a reference, an asset or
 * raw KDL.
 */
export type AnyValue = null | boolean | KdlNumber | string | AnyValue[] | Map<string, AnyValue> | Ref | Asset | RawKDL;

/** A value a host answers: a generic value, where a JavaScript number or bigint stands for its spelling. */
export type HostValue = null | boolean | number | bigint | KdlNumber | string | HostValue[] | Map<string, HostValue>;

/** A context control's call of a host handler. */
export interface HandlerRequest {
	handler: string;
	node: string;
	/** The effects' target: the node's children, else its following siblings. */
	children: boolean;
	fields: Map<string, AnyValue>;
	context: Map<string, AnyValue>;
}

/** One effect of a handler on its target's context. */
export type Effect =
	| { op: "set"; slot: string; value: HostValue }
	| { op: "remove"; slot: string }
	| { op: "clear"; namespace: string };

/** Set `slot` to `value`. */
export function setSlot(slot: string, value: HostValue): Effect {
	return { op: "set", slot, value };
}

/** Remove `slot`. */
export function removeSlot(slot: string): Effect {
	return { op: "remove", slot };
}

/** Clear every slot of `namespace`. */
export function clearNamespace(namespace: string): Effect {
	return { op: "clear", namespace };
}

/** How sensitive a computed field's value is. */
export type Sensitivity = "none" | "secret" | "reference";

/** A provider a computed default's dependencies name. */
export interface Provider {
	id: string;
	ttl: number | undefined;
	command: string[];
}

/** An absent computed default asked of the host. */
export interface ValueRequest {
	document: string;
	site: Location;
	node: string;
	field: string;
	type: string;
	sensitivity: Sensitivity;
	dependencies: string[];
	providers: Provider[];
	context: Map<string, AnyValue>;
}

/** A context handler: the effects on the context the handler's control node passes on. */
export type HandlerFn = (request: HandlerRequest) => Maybe<Effect[]>;

/** The answer to an absent computed default. */
export type ValueFn = (request: ValueRequest) => Maybe<HostValue>;

/**
 * What a reading's requests are answered from: its files (every file a
 * reading reads goes through the host); the context handlers its schema
 * names, by name; and absent computed defaults, under
 * `ReadOptions.hostValues`. A request the host has no answer for is
 * answered as the core answers one no host serves: LOCATE keeps the
 * path as given, anything else fails. CONTRIBUTIONS requests are not
 * served yet.
 */
export interface Host {
	files?: FileSystem | undefined;
	handlers?: Readonly<Record<string, HandlerFn>> | ReadonlyMap<string, HandlerFn> | undefined;
	value?: ValueFn | undefined;
}

/** One answer: its status and body. */
export interface Answer {
	status: number;
	body: Uint8Array;
}

const EMPTY = new Uint8Array(0);

function ok(body: Uint8Array): Answer {
	return { status: AnswerStatus.OK, body };
}

function notFound(): Answer {
	return { status: AnswerStatus.NotFound, body: EMPTY };
}

/** The answer of a host that failed: its reason. */
export function failed(error: unknown): Answer {
	const message = error instanceof Error ? error.message : String(error);
	return { status: AnswerStatus.Error, body: utf8Of(message) };
}

/** Whether `value` is a promise (or any thenable). */
export function isThenable<T>(value: Maybe<T>): value is PromiseLike<T> {
	return typeof value === "object" && value !== null && typeof (value as { then?: unknown }).then === "function";
}

/** `then` applied to `value` now, or once it settles; a failure answers an error. */
function after<T>(value: Maybe<T>, then: (value: T) => Answer): Maybe<Answer> {
	if (isThenable(value)) {
		return Promise.resolve(value).then(then, failed);
	}
	return then(value);
}

function handlerOf(host: Host, name: string): HandlerFn | undefined {
	const handlers = host.handlers;
	if (handlers === undefined) return undefined;
	if (handlers instanceof Map) return handlers.get(name);
	return Object.hasOwn(handlers, name) ? (handlers as Record<string, HandlerFn>)[name] : undefined;
}

/**
 * The answer to the request of `kind` with `payload`, which the call
 * may keep (it is the host's copy): now, or, where the host answers with
 * a promise, once it settles.
 */
export function serve(host: Host, kind: number, payload: Uint8Array): Maybe<Answer> {
	try {
		switch (kind) {
			case Request.Locate:
			case Request.Read:
			case Request.Stat:
			case Request.List:
				if (host.files !== undefined) return fileAnswer(host.files, kind, payload);
				break;
			case Request.Handler:
				if (host.handlers !== undefined) return handlerAnswer(host, payload);
				break;
			case Request.Value:
				if (host.value !== undefined) return valueAnswer(host.value, payload);
				break;
		}
	} catch (error) {
		return failed(error);
	}
	if (kind === Request.Locate) return ok(payload);
	return { status: AnswerStatus.Error, body: utf8Of(`the host answers no request ${kind}`) };
}

const KINDS: Record<EntryKind, number> = { file: 1, directory: 2, link: 3, other: 4 };

function fileAnswer(files: FileSystem, kind: number, payload: Uint8Array): Maybe<Answer> {
	const c = new Cursor(payload);
	const path = c.str();
	switch (kind) {
		case Request.Locate:
			return after(files.locate(path), (found) =>
				found === undefined ? notFound() : ok(new Writer(found.length + 4).str(found).done()),
			);
		case Request.Read: {
			const max = c.uvarint();
			return after(files.read(path, max), (found) => {
				if (found === undefined) return notFound();
				let bytes = typeof found === "string" ? utf8Of(found) : found;
				if (max > 0 && bytes.length > max) bytes = bytes.subarray(0, max);
				return ok(bytes);
			});
		}
		case Request.Stat:
			return after(files.stat(path), (found) => {
				if (found === undefined) return notFound();
				const code = found.kind === "file" ? 1 : found.kind === "directory" ? 2 : 3;
				return ok(
					new Writer(12)
						.byte(code)
						.uvarint(found.size + 1)
						.done(),
				);
			});
		default:
			return after(files.list(path), (found) => {
				if (found === undefined) return notFound();
				const sorted = [...found].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
				const out = new Writer().uvarint(sorted.length);
				for (const entry of sorted) out.str(entry.name).byte(KINDS[entry.kind] ?? 4);
				return ok(out.done());
			});
	}
}

function handlerAnswer(host: Host, payload: Uint8Array): Maybe<Answer> {
	const c = new Cursor(payload);
	const handler = c.str();
	const node = c.str();
	const children = c.byte() !== 0;
	const fields = anyMap(c);
	const context = anyMap(c);
	const fn = handlerOf(host, handler);
	if (fn === undefined) return failed(`the host has no handler ${handler}`);
	return after(fn({ handler, node, children, fields, context }), (effects) => {
		const out = new Writer().uvarint(effects.length);
		for (const effect of effects) {
			switch (effect.op) {
				case "set":
					out.byte(0).str(effect.slot);
					putAny(out, effect.value);
					break;
				case "remove":
					out.byte(1).str(effect.slot);
					break;
				case "clear":
					out.byte(2).str(effect.namespace);
					break;
			}
		}
		return ok(out.done());
	});
}

const SENSITIVITIES: readonly Sensitivity[] = ["none", "secret", "reference"];

function valueAnswer(fn: ValueFn, payload: Uint8Array): Maybe<Answer> {
	const c = new Cursor(payload);
	const document = c.str();
	const site = location(c);
	const node = c.str();
	const field = c.str();
	const type = c.str();
	const sensitivity = SENSITIVITIES[c.byte()] ?? "none";
	const dependencies = c.strings();
	const providers: Provider[] = [];
	const n = c.count();
	for (let at = 0; at < n; at++) {
		const id = c.str();
		const ttl = c.flag() ? c.uvarint() : undefined;
		providers.push({ id, ttl, command: c.strings() });
	}
	const context = anyMap(c);
	const request = { document, site, node, field, type, sensitivity, dependencies, providers, context };
	return after(fn(request), (value) => {
		const out = new Writer();
		putAny(out, value);
		return ok(out.done());
	});
}

function anyMap(c: Cursor): Map<string, AnyValue> {
	const out = new Map<string, AnyValue>();
	const n = c.count();
	for (let at = 0; at < n; at++) {
		const name = c.str();
		out.set(name, anyAt(c));
	}
	return out;
}

/** The generic value at the cursor. */
function anyAt(c: Cursor): AnyValue {
	const tag = c.byte();
	const [start, end] = c.span();
	return anyOf(c.u8, tag, start, end);
}

function anyOf(u8: Uint8Array, tag: number, start: number, end: number): AnyValue {
	const c = new Cursor(u8, start, end);
	switch (tag) {
		case Tag.Null:
			return null;
		case Tag.Bool:
			return c.byte() !== 0;
		case Tag.Number:
			return new KdlNumber(textOf(u8, start, end));
		case Tag.String:
			return textOf(u8, start, end);
		case Tag.List: {
			const n = c.count();
			const out: AnyValue[] = [];
			for (let at = 0; at < n; at++) out.push(anyAt(c));
			return out;
		}
		case Tag.Map: {
			const n = c.count();
			const out = new Map<string, AnyValue>();
			for (let at = 0; at < n; at++) {
				const key = anyAt(c);
				const value = anyAt(c);
				if (typeof key === "string") out.set(key, value);
				else if (key instanceof Ref) out.set(key.written, value);
				else throw new Error("a map key is not a string");
			}
			return out;
		}
		case Tag.Reference:
			return reference(c);
		case Tag.Site: {
			skipSite(c);
			return anyAt(c);
		}
		case Tag.Asset:
		case Tag.Raw: {
			const d = new Decoder(EMPTY_LAYOUT);
			d.u8 = u8;
			d.tag = tag;
			d.s = start;
			d.e = end;
			const value = tag === Tag.Asset ? d.asset() : d.rawKDL();
			if (d.err !== null) throw new Error(d.err.toString());
			return value;
		}
		default:
			throw new Error(`a generic value has value tag ${tag}`);
	}
}

const EMPTY_LAYOUT = new Layout(0n, [], []);

/** Write a generic value a host answers. */
export function putAny(out: Writer, value: HostValue): void {
	if (value === null) {
		out.byte(Tag.Null).uvarint(0);
		return;
	}
	switch (typeof value) {
		case "boolean":
			out
				.byte(Tag.Bool)
				.uvarint(1)
				.byte(value ? 1 : 0);
			return;
		case "number":
			if (!Number.isFinite(value)) throw new Error(`a host cannot answer the number ${value}`);
			out.byte(Tag.Number).str(String(value));
			return;
		case "bigint":
			out.byte(Tag.Number).str(value.toString());
			return;
		case "string":
			out.byte(Tag.String).str(value);
			return;
	}
	if (value instanceof KdlNumber) {
		out.byte(Tag.Number).str(value.text);
		return;
	}
	const inner = new Writer();
	let tag: number;
	if (Array.isArray(value)) {
		tag = Tag.List;
		inner.uvarint(value.length);
		for (const item of value) putAny(inner, item);
	} else if (value instanceof Map) {
		tag = Tag.Map;
		inner.uvarint(value.size);
		for (const [key, item] of value) {
			inner.byte(Tag.String).str(key);
			putAny(inner, item);
		}
	} else {
		throw new Error(`kdlith: a host cannot answer a value of type ${Object.prototype.toString.call(value)}`);
	}
	const body = inner.done();
	out.byte(tag).uvarint(body.length).bytes(body);
}

/**
 * A file system held in memory: files by their path from its root ("/"),
 * as text or bytes. A path is relative to the root, and LOCATE answers
 * it cleaned, from the root: what a browser host reads through.
 */
export function memoryFileSystem(
	files: Readonly<Record<string, string | Uint8Array>> | ReadonlyMap<string, string | Uint8Array>,
): FileSystem {
	const held = new Map<string, Uint8Array>();
	const dirs = new Map<string, Map<string, EntryKind>>();
	dirs.set("/", new Map());
	const entries = files instanceof Map ? [...files] : Object.entries(files);
	for (const [name, content] of entries) {
		const path = cleanPath(name);
		if (path === "/") continue;
		held.set(path, typeof content === "string" ? utf8Of(content) : content);
		let child = path;
		let kind: EntryKind = "file";
		for (;;) {
			const parent = child.slice(0, child.lastIndexOf("/")) || "/";
			let listed = dirs.get(parent);
			if (listed === undefined) {
				listed = new Map();
				dirs.set(parent, listed);
			}
			listed.set(child.slice(child.lastIndexOf("/") + 1), kind);
			if (parent === "/") break;
			child = parent;
			kind = "directory";
		}
	}
	return {
		locate(path) {
			const clean = cleanPath(path);
			return held.has(clean) || dirs.has(clean) ? clean : undefined;
		},
		read(path) {
			return held.get(cleanPath(path));
		},
		stat(path) {
			const clean = cleanPath(path);
			const file = held.get(clean);
			if (file !== undefined) return { kind: "file", size: file.length };
			return dirs.has(clean) ? { kind: "directory", size: 0 } : undefined;
		},
		list(path) {
			const listed = dirs.get(cleanPath(path));
			return listed === undefined ? undefined : [...listed].map(([name, kind]) => ({ name, kind }));
		},
	};
}

/** `path` cleaned from the root ("/"), as a slash-separated absolute path: a `..` at the root stays there. */
export function cleanPath(path: string): string {
	const out: string[] = [];
	for (const segment of path.replaceAll("\\", "/").split("/")) {
		if (segment === "" || segment === ".") continue;
		if (segment === "..") {
			out.pop();
			continue;
		}
		out.push(segment);
	}
	return `/${out.join("/")}`;
}
