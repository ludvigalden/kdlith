// The kdlith core as a WebAssembly module (kdlith-core.wasm, kdlith-abi/1
// over wasm32: 48_core_abi.md), its instances, the schemas compiled in
// them and the readings run through them.
//
// One compiled module serves every form. A synchronous reading runs in
// an instance whose host import answers at once. An asynchronous one
// runs, where the engine has JavaScript Promise Integration, in a
// second instance whose host import suspends the core while a promise
// settles (WebAssembly.Suspending); without it, it replays: the reading
// runs synchronously, the answers it lacks are awaited, and it runs
// again until every answer was at hand, its batches decoded only then.

import { utf8Of } from "./bytes.ts";
import { type Diagnostic, diagnosticsOf } from "./diagnostics.ts";
import { KdlithError, Status } from "./errors.ts";
import { type Answer, AnswerStatus, type FileSystem, type Host, isThenable, serve } from "./host.ts";
import { Layout } from "./layout.ts";
import { wasiImports } from "./wasi.ts";

/** The kdlith-abi version this package speaks. */
export const ABI_VERSION = 1;

/** A named text: a schema document by the name its imports spell, or an in-memory entry document by the name it is shown as. */
export interface Document {
	name: string;
	text: string;
	/**
	 * Where an entry document lies, so its relative imports resolve
	 * there as a file of its name would; absent, it belongs to no source
	 * and only its `$NAME/` locations resolve. A schema's texts take none.
	 */
	place?: Place | undefined;
}

/**
 * A place for an entry held in memory: a file of `dir` (a relative
 * path; empty for the root) in the named source `source`, or, without
 * one, in the local source (the reading's root, else the process's
 * directory). The file need not exist.
 */
export interface Place {
	source?: string | undefined;
	dir: string;
}

/** A named source: the directory a `$NAME/` location addresses. */
export interface NamedSource {
	name: string;
	dir: string;
}

/**
 * What a schema is opened from: its texts (`name` and `text` the main
 * document, `imports` the others, each by the path an import spells
 * relative to the main one, or `$NAME/PATH` for a document of the named
 * source NAME), the entry documents after the main one by their names
 * among the imports, and the digest the host was generated against.
 */
export interface SchemaSource {
	name: string;
	text: string;
	imports?: readonly Document[] | undefined;
	entries?: readonly string[] | undefined;
	/** With `checkDigest`, a schema that compiles to another digest is refused (Status.Digest) before any reading. */
	digest?: bigint | undefined;
	checkDigest?: boolean | undefined;
	/** The context handlers the host answers (HANDLER requests); the schema may name only these. */
	handlers?: readonly string[] | undefined;
	/** The contribution resolver the host answers; none: the core's own. */
	resolver?: string | undefined;
}

/** What a reading's batches carry and how its host is asked. */
export interface ReadOptions {
	/** Wrap each field value in its site, so a record can say where each of its values was written. */
	sites?: boolean | undefined;
	/**
	 * Wrap the values within a field value in their sites too: each field of a nested value, and each element of its
	 * lists and maps. It asks for `sites` as well. A core that predates it gives the sites `sites` gives.
	 */
	valueSites?: boolean | undefined;
	/** End each field block with its fields' origins. */
	origins?: boolean | undefined;
	/** Follow the reading's items with its links. */
	links?: boolean | undefined;
	/**
	 * Leave the reading's references unchecked, as `kdlith vet data --scope local` does. Without it each is resolved
	 * across the reading, and one that names nothing fails it, its diagnostic following the items.
	 */
	local?: boolean | undefined;
	/** Hand over the values of `sensitivity=secret` fields; without it each `Secret` is withheld. A core that predates it withholds them. */
	secrets?: boolean | undefined;
	/** Ask the host for absent computed defaults. */
	hostValues?: boolean | undefined;
	/** End each document item with the document's text, which a typed reading gives as the item's `text`; a core that predates it gives none. */
	texts?: boolean | undefined;
	/** What a batch gathers before it is handed on; 0: 64 KiB. */
	batchBytes?: number | undefined;
	/** The profile set every entry binds under; none: each entry's own. */
	profiles?: readonly string[] | undefined;
	/** The project root; none: none. */
	root?: string | undefined;
	/** The named sources a `$NAME/` location addresses, each a directory as the host's files name it. */
	sources?: readonly NamedSource[] | undefined;
}

/** An entry of a reading: a document's path, or a document held in memory. A reading reads one kind or the other. */
export type Entry = string | Document;

/**
 * Where a batch of a reading lies: bytes `[start, end)` of `bytes`,
 * valid only for the call. Return `false` to stop the reading.
 */
// biome-ignore lint/suspicious/noConfusingVoidType: a sink that returns nothing reads on
export type BatchSink = (bytes: Uint8Array, start: number, end: number) => boolean | undefined | void;

/** How a reading ended: whether an error diagnostic was among its items, and whether the sink stopped it. */
export interface ReadResult {
	failed: boolean;
	stopped: boolean;
}

/** How an asynchronous reading waits for its host: JSPI where the engine has it, else replay. */
export type AsyncForm = "jspi" | "replay";

/** What may be loaded as the core: its module, its bytes, a response or the URL that serves it. */
export type CoreSource = WebAssembly.Module | BufferSource | Response | PromiseLike<Response> | URL | string;

export interface CoreOptions {
	/** What the core is called in messages: its path or URL. */
	name?: string | undefined;
	/** The files a reading reads when its host names none. */
	files?: FileSystem | undefined;
	/** The asynchronous form; default JSPI where the engine has it, else replay. */
	asyncForm?: AsyncForm | undefined;
	/** Where the core's standard error goes; default nowhere. */
	stderr?: ((bytes: Uint8Array) => void) | undefined;
}

interface Exports {
	memory: WebAssembly.Memory;
	_initialize?: () => void;
	kdlith_abi_version(): number;
	kdlith_version(): number;
	kdlith_alloc(n: number): number;
	kdlith_dealloc(ptr: number, n: number): void;
	kdlith_answer_bytes(answer: number, ptr: number, n: number): number;
	kdlith_last_error(message: number, length: number): number;
	kdlith_last_diagnostics(batch: number, length: number): number;
	kdlith_schema_open(options: number, out: number): number;
	kdlith_schema_digest(schema: number): bigint;
	kdlith_schema_layout(schema: number, ptr: number, length: number): number;
	kdlith_schema_free(schema: number): void;
	kdlith_reader_new(schema: number, options: number, out: number): number;
	kdlith_reader_add_path(reader: number, ptr: number, n: number): number;
	kdlith_reader_add_source(reader: number, name: number, nameLength: number, text: number, textLength: number): number;
	/** Absent from a core that predates it. */
	kdlith_reader_add_source_in?: (reader: number, options: number) => number;
	kdlith_read(reader: number, callbacks: number, each: number, user: number): number | Promise<number>;
	kdlith_reader_failed(reader: number): number;
	kdlith_reader_free(reader: number): void;
}

const REQUIRED: readonly (keyof Exports)[] = [
	"memory",
	"kdlith_version",
	"kdlith_alloc",
	"kdlith_dealloc",
	"kdlith_answer_bytes",
	"kdlith_last_error",
	"kdlith_last_diagnostics",
	"kdlith_schema_open",
	"kdlith_schema_digest",
	"kdlith_schema_layout",
	"kdlith_schema_free",
	"kdlith_reader_new",
	"kdlith_reader_add_path",
	"kdlith_reader_add_source",
	"kdlith_read",
	"kdlith_reader_failed",
	"kdlith_reader_free",
];

const SCHEMA_OPTIONS = 104;
const READ_OPTIONS = 48;
const SOURCE_OPTIONS = 40;
const READ_HOST_FS = 1;
const READ_HOST_VALUES = 2;
const READ_SECRETS = 4;

interface JSPI {
	Suspending: new (fn: (...args: never[]) => unknown) => unknown;
	promising: <F>(fn: F) => (...args: unknown[]) => Promise<number>;
}

const jspi = WebAssembly as unknown as Partial<JSPI>;

/** Whether this engine has JavaScript Promise Integration, which an asynchronous reading suspends the core with. */
export const HAS_JSPI = typeof jspi.Suspending === "function" && typeof jspi.promising === "function";

/** A reading's link to the instance it runs in: what the host imports answer and hand batches to. */
interface Session {
	request(kind: number, payload: Uint8Array): Answer | Promise<Answer>;
	batch(bytes: Uint8Array, start: number, end: number): boolean;
	/** The first exception a batch sink threw, rethrown once the reading returns. */
	error: { value: unknown } | undefined;
	stopped: boolean;
}

/** One instance of the core's module: its memory, the reading it runs and the readings waiting for it. */
class Instance {
	readonly exports: Exports;
	readonly name: string;
	readonly suspending: boolean;
	private u8 = new Uint8Array(0);
	/** Eight bytes of the core's memory for out parameters. */
	readonly out: number;
	private scratch = 0;
	private scratchSize = 0;
	session: Session | undefined;
	/** The asynchronous readings, one after another. */
	queue: Promise<unknown> = Promise.resolve();
	/** Set once the core trapped: nothing more runs in it. */
	broken: unknown;
	readonly read: (reader: number) => number | Promise<number>;

	constructor(module: WebAssembly.Module, name: string, suspending: boolean, stderr: (bytes: Uint8Array) => void) {
		this.name = name;
		this.suspending = suspending;
		let memory: WebAssembly.Memory | undefined;
		const wasi: Record<string, unknown> = wasiImports(() => memory!, stderr);
		for (const entry of WebAssembly.Module.imports(module)) {
			if (entry.module === "wasi_snapshot_preview1" && !(entry.name in wasi)) wasi[entry.name] = () => 52;
		}
		const request = (_user: number, kind: number, ptr: number, length: number, answer: number) =>
			this.request(kind, ptr, length, answer);
		const host = {
			request: suspending ? new jspi.Suspending!(request) : request,
			batch: (_user: number, ptr: number, length: number) => this.batch(ptr, length),
		};
		let instance: WebAssembly.Instance;
		try {
			instance = new WebAssembly.Instance(module, {
				wasi_snapshot_preview1: wasi as WebAssembly.ModuleImports,
				kdlith_host: host as WebAssembly.ModuleImports,
			});
		} catch (error) {
			throw new KdlithError(Status.Load, `${name}: the module does not instantiate: ${(error as Error).message}`, [], {
				cause: error,
			});
		}
		const exports = instance.exports as unknown as Exports;
		// The version is checked before anything else is looked up, so a
		// core of another ABI is refused as that, whatever it exports.
		if (typeof exports.kdlith_abi_version !== "function") {
			throw new KdlithError(Status.Load, `${name}: the module exports no kdlith_abi_version`);
		}
		const version = exports.kdlith_abi_version();
		if (version !== ABI_VERSION) {
			throw new KdlithError(Status.ABI, `${name} speaks kdlith-abi/${version}, this package kdlith-abi/${ABI_VERSION}`);
		}
		for (const export_ of REQUIRED) {
			if (exports[export_] === undefined) {
				throw new KdlithError(Status.Load, `${name}: the module exports no ${export_}`);
			}
		}
		memory = exports.memory;
		this.exports = exports;
		exports._initialize?.();
		this.out = exports.kdlith_alloc(16);
		if (suspending) {
			const promising = jspi.promising!(exports.kdlith_read);
			this.read = (reader) => promising(reader, 0, 0, 0);
		} else {
			this.read = (reader) => exports.kdlith_read(reader, 0, 0, 0) as number;
		}
	}

	/** The core's memory as bytes, current after any growth. */
	bytes(): Uint8Array {
		const buffer = this.exports.memory.buffer;
		if (this.u8.buffer !== buffer) this.u8 = new Uint8Array(buffer);
		return this.u8;
	}

	u32(at: number): number {
		const u8 = this.bytes();
		return (u8[at]! | (u8[at + 1]! << 8) | (u8[at + 2]! << 16) | (u8[at + 3]! << 24)) >>> 0;
	}

	/** The core's last failure, as an error of `status`. */
	lastError(status: number): KdlithError {
		const e = this.exports;
		e.kdlith_last_error(this.out, this.out + 4);
		const message = new TextDecoder().decode(
			this.bytes().slice(this.u32(this.out), this.u32(this.out) + this.u32(this.out + 4)),
		);
		e.kdlith_last_diagnostics(this.out, this.out + 4);
		const length = this.u32(this.out + 4);
		let diagnostics: Diagnostic[] = [];
		if (length > 0) {
			const at = this.u32(this.out);
			diagnostics = diagnosticsOf(this.bytes().slice(at, at + length));
		}
		return new KdlithError(status, message, diagnostics);
	}

	checked(status: number): void {
		if (status !== 0) throw this.lastError(status);
	}

	/** `bytes` copied into the core's scratch buffer: its address there. */
	private place(bytes: Uint8Array): number {
		if (bytes.length > this.scratchSize) {
			if (this.scratchSize > 0) this.exports.kdlith_dealloc(this.scratch, this.scratchSize);
			this.scratchSize = Math.max(bytes.length, this.scratchSize * 2, 4096);
			this.scratch = this.exports.kdlith_alloc(this.scratchSize);
		}
		this.bytes().set(bytes, this.scratch);
		return this.scratch;
	}

	private answer(answer: number, reply: Answer): number {
		if (reply.body.length > 0) {
			const at = this.place(reply.body);
			const status = this.exports.kdlith_answer_bytes(answer, at, reply.body.length);
			if (status !== 0) return AnswerStatus.Error;
		}
		return reply.status;
	}

	/** The `kdlith_host.request` import: never throws into the core. */
	private request(kind: number, ptr: number, length: number, answer: number): number | Promise<number> {
		const session = this.session;
		if (session === undefined) return AnswerStatus.Error;
		const payload = this.bytes().slice(ptr, ptr + length);
		let reply: Answer | Promise<Answer>;
		try {
			reply = session.request(kind, payload);
		} catch (error) {
			session.error ??= { value: error };
			return AnswerStatus.Error;
		}
		if (reply instanceof Promise) {
			return reply.then(
				(settled) => this.answer(answer, settled),
				(error: unknown) => {
					session.error ??= { value: error };
					return AnswerStatus.Error;
				},
			);
		}
		return this.answer(answer, reply);
	}

	/** The `kdlith_host.batch` import: nonzero stops the reading. */
	private batch(ptr: number, length: number): number {
		const session = this.session;
		if (session === undefined) return 1;
		try {
			if (session.batch(this.bytes(), ptr, ptr + length)) return 0;
			session.stopped = true;
		} catch (error) {
			session.error ??= { value: error };
		}
		return 1;
	}
}

/** Memory taken in the core for one call, freed after it. */
class Scope {
	private readonly held: [number, number][] = [];
	readonly instance: Instance;

	constructor(instance: Instance) {
		this.instance = instance;
	}

	/** `n` zeroed bytes. */
	alloc(n: number): number {
		const at = this.instance.exports.kdlith_alloc(n);
		this.held.push([at, n]);
		this.instance.bytes().fill(0, at, at + n);
		return at;
	}

	/** `text` as UTF-8 in the core: its address and length. */
	text(text: string | undefined): [number, number] {
		if (text === undefined || text === "") return [0, 0];
		const bytes = utf8Of(text);
		const at = this.instance.exports.kdlith_alloc(bytes.length);
		this.held.push([at, bytes.length]);
		this.instance.bytes().set(bytes, at);
		return [at, bytes.length];
	}

	/** A kdlith_str at `at`. */
	str(at: number, text: string | undefined): void {
		const [ptr, length] = this.text(text);
		this.u32(at, ptr);
		this.u32(at + 4, length);
	}

	/** An array of kdlith_str: its address and length. */
	strs(texts: readonly string[] | undefined): [number, number] {
		if (texts === undefined || texts.length === 0) return [0, 0];
		const at = this.alloc(texts.length * 8);
		texts.forEach((text, n) => {
			this.str(at + n * 8, text);
		});
		return [at, texts.length];
	}

	/** An array of kdlith_pair: its address and length. */
	pairs(pairs: readonly (readonly [string, string])[] | undefined): [number, number] {
		if (pairs === undefined || pairs.length === 0) return [0, 0];
		const at = this.alloc(pairs.length * 16);
		pairs.forEach(([one, other], n) => {
			this.str(at + n * 16, one);
			this.str(at + n * 16 + 8, other);
		});
		return [at, pairs.length];
	}

	u32(at: number, value: number): void {
		const u8 = this.instance.bytes();
		u8[at] = value & 0xff;
		u8[at + 1] = (value >>> 8) & 0xff;
		u8[at + 2] = (value >>> 16) & 0xff;
		u8[at + 3] = (value >>> 24) & 0xff;
	}

	u64(at: number, value: bigint): void {
		this.u32(at, Number(value & 0xffffffffn));
		this.u32(at + 4, Number((value >> 32n) & 0xffffffffn));
	}

	free(): void {
		for (const [at, n] of this.held) this.instance.exports.kdlith_dealloc(at, n);
		this.held.length = 0;
	}
}

function trapped(instance: Instance, error: unknown): KdlithError {
	instance.broken = error;
	if (error instanceof KdlithError) return error;
	return new KdlithError(Status.Internal, `the core failed: ${(error as Error)?.message ?? String(error)}`, [], {
		cause: error,
	});
}

/**
 * The kdlith core: its WebAssembly module, compiled once, and the
 * instances its readings run in. Load it with {@link Core.load}
 * (from a URL, a response or the module's bytes, compiled while they
 * stream where they can) or {@link Core.compile} (bytes, synchronously).
 */
export class Core {
	readonly module: WebAssembly.Module;
	/** What the core is called in messages: its path or URL. */
	readonly name: string;
	/** The files a reading reads when its host names none. */
	files: FileSystem | undefined;
	readonly asyncForm: AsyncForm;
	private readonly stderr: (bytes: Uint8Array) => void;
	private syncInstance: Instance | undefined;
	private asyncInstance: Instance | undefined;

	/** The core of a compiled module; its kdlith-abi version is checked here. */
	constructor(module: WebAssembly.Module, options: CoreOptions = {}) {
		this.module = module;
		this.name = options.name ?? "kdlith-core.wasm";
		this.files = options.files;
		const form = options.asyncForm ?? (HAS_JSPI ? "jspi" : "replay");
		if (form === "jspi" && !HAS_JSPI) {
			throw new KdlithError(Status.Unsupported, "this engine has no JavaScript Promise Integration (JSPI)");
		}
		this.asyncForm = form;
		this.stderr = options.stderr ?? (() => {});
		this.instance(false);
	}

	/**
	 * Load the core from `source`: a URL or a response is compiled while
	 * it streams (WebAssembly.compileStreaming) where it is served as
	 * application/wasm, else from its bytes.
	 */
	static async load(source: CoreSource, options: CoreOptions = {}): Promise<Core> {
		let name = options.name;
		let module: WebAssembly.Module;
		try {
			if (source instanceof WebAssembly.Module) {
				module = source;
			} else if (ArrayBuffer.isView(source) || source instanceof ArrayBuffer) {
				module = await WebAssembly.compile(source as BufferSource);
			} else {
				let pending: Response | PromiseLike<Response>;
				if (typeof source === "string" || source instanceof URL) {
					name ??= String(source);
					pending = fetch(source);
				} else {
					pending = source;
				}
				const response = await pending;
				name ??= response.url || undefined;
				if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
				module = await compileResponse(response);
			}
		} catch (error) {
			if (error instanceof KdlithError) throw error;
			throw new KdlithError(Status.Load, `${name ?? "the core"}: ${(error as Error).message}`, [], { cause: error });
		}
		return new Core(module, { ...options, name });
	}

	/** The core compiled from its bytes, synchronously (where an engine allows a module this size). */
	static compile(bytes: BufferSource, options: CoreOptions = {}): Core {
		let module: WebAssembly.Module;
		try {
			module = new WebAssembly.Module(bytes);
		} catch (error) {
			throw new KdlithError(Status.Load, `${options.name ?? "the core"}: ${(error as Error).message}`, [], {
				cause: error,
			});
		}
		return new Core(module, options);
	}

	/** @internal The instance of one form, made when first used, and made again after the core trapped. */
	instance(suspending: boolean): Instance {
		let instance = suspending ? this.asyncInstance : this.syncInstance;
		if (instance === undefined || instance.broken !== undefined) {
			instance = new Instance(this.module, this.name, suspending, this.stderr);
			if (suspending) this.asyncInstance = instance;
			else this.syncInstance = instance;
		}
		return instance;
	}

	/** The kdlith-abi version the module implements. */
	abiVersion(): number {
		return this.instance(false).exports.kdlith_abi_version();
	}

	/** The module's kdlith version. */
	version(): string {
		const instance = this.instance(false);
		const at = instance.exports.kdlith_version();
		const u8 = instance.bytes();
		let end = at;
		while (u8[end] !== 0 && end < u8.length) end++;
		return new TextDecoder().decode(u8.subarray(at, end));
	}

	/** Compile a schema under the canonical meta-schema and read its layout. */
	openSchema(source: SchemaSource): Schema {
		return new Schema(this, source);
	}
}

async function compileResponse(response: Response): Promise<WebAssembly.Module> {
	const type = response.headers.get("content-type") ?? "";
	if (typeof WebAssembly.compileStreaming === "function" && type.split(";")[0]!.trim() === "application/wasm") {
		return WebAssembly.compileStreaming(response);
	}
	return WebAssembly.compile(await response.arrayBuffer());
}

const registry = new FinalizationRegistry<Map<Instance, number>>((handles) => {
	for (const [instance, handle] of handles) {
		if (instance.broken === undefined) instance.exports.kdlith_schema_free(handle);
	}
});

/**
 * A compiled schema: its digest and layout, and its handle in each
 * instance of the core a reading of it ran in. {@link close} frees it;
 * so does the collector once it is unreachable.
 */
export class Schema {
	readonly core: Core;
	readonly source: SchemaSource;
	readonly digest: bigint;
	readonly layout: Layout;
	private readonly handles = new Map<Instance, number>();
	private closed = false;

	constructor(core: Core, source: SchemaSource) {
		this.core = core;
		this.source = source;
		const instance = core.instance(false);
		const handle = this.open(instance);
		const e = instance.exports;
		let layout: Layout;
		try {
			instance.checked(e.kdlith_schema_layout(handle, instance.out, instance.out + 4));
			const at = instance.u32(instance.out);
			const bytes = instance.bytes().slice(at, at + instance.u32(instance.out + 4));
			try {
				layout = Layout.parse(bytes);
			} catch (error) {
				throw new KdlithError(Status.Decode, `the schema's layout: ${(error as Error).message}`);
			}
		} catch (error) {
			e.kdlith_schema_free(handle);
			throw error;
		}
		const digest = BigInt.asUintN(64, e.kdlith_schema_digest(handle));
		if (digest !== layout.digest) {
			e.kdlith_schema_free(handle);
			throw new KdlithError(
				Status.Decode,
				`the schema's layout is for digest ${layout.digest.toString(16).padStart(16, "0")}, the schema's is ${digest.toString(16).padStart(16, "0")}`,
			);
		}
		this.digest = digest;
		this.layout = layout;
		this.handles.set(instance, handle);
		registry.register(this, this.handles, this);
	}

	private open(instance: Instance): number {
		const source = this.source;
		const scope = new Scope(instance);
		try {
			const o = scope.alloc(SCHEMA_OPTIONS);
			scope.u32(o, ABI_VERSION);
			scope.u32(o + 4, SCHEMA_OPTIONS);
			scope.u32(o + 8, source.checkDigest ? 1 : 0);
			scope.str(o + 16, source.name);
			scope.str(o + 24, source.text);
			const [imports, importCount] = scope.pairs(source.imports?.map((doc) => [doc.name, doc.text] as const));
			scope.u32(o + 32, imports);
			scope.u32(o + 36, importCount);
			scope.u64(o + 48, source.digest ?? 0n);
			const [handlers, handlerCount] = scope.strs(source.handlers);
			scope.u32(o + 56, handlers);
			scope.u32(o + 60, handlerCount);
			scope.str(o + 64, source.resolver);
			const [entries, entryCount] = scope.strs(source.entries);
			scope.u32(o + 84, entries);
			scope.u32(o + 88, entryCount);
			const out = scope.alloc(4);
			instance.checked(instance.exports.kdlith_schema_open(o, out));
			return instance.u32(out);
		} finally {
			scope.free();
		}
	}

	/** @internal The schema's handle in `instance`, opened there when first asked for. */
	handle(instance: Instance): number {
		if (this.closed) throw new KdlithError(Status.State, "the schema is closed");
		let handle = this.handles.get(instance);
		if (handle === undefined) {
			handle = this.open(instance);
			this.handles.set(instance, handle);
		}
		return handle;
	}

	/** Free the schema in the core. */
	close(): void {
		this.closed = true;
		registry.unregister(this);
		for (const [instance, handle] of this.handles) {
			if (instance.broken === undefined) instance.exports.kdlith_schema_free(handle);
		}
		this.handles.clear();
	}

	/**
	 * Read `entries` synchronously, handing each batch to `sink` as the
	 * core writes it. Every file is read through the host: `host.files`,
	 * else the core's default files; a host answer that is a promise
	 * fails the request (read with {@link readBatchesAsync}).
	 */
	readBatches(entries: readonly Entry[], options: ReadOptions, host: Host, sink: BatchSink): ReadResult {
		const instance = this.core.instance(false);
		if (instance.session !== undefined) {
			throw new KdlithError(Status.State, "a reading is already running in this core's synchronous instance");
		}
		const answering = this.answering(host);
		const session: Session = {
			request(kind, payload) {
				const answer = serve(answering, kind, payload);
				if (isThenable(answer)) {
					return {
						status: AnswerStatus.Error,
						body: utf8Of(
							`the host answered request ${kind} with a promise: a synchronous reading takes only answers given at once`,
						),
					};
				}
				return answer;
			},
			batch: (bytes, start, end) => sink(bytes, start, end) !== false,
			error: undefined,
			stopped: false,
		};
		return this.run(instance, entries, options, session) as ReadResult;
	}

	/**
	 * Read `entries`, waiting for the host's answers that are promises:
	 * suspending the core (JSPI) where the engine has it, else replaying
	 * the reading until every answer is at hand. Readings of one core
	 * run one after another.
	 */
	readBatchesAsync(entries: readonly Entry[], options: ReadOptions, host: Host, sink: BatchSink): Promise<ReadResult> {
		const answering = this.answering(host);
		if (this.core.asyncForm === "jspi") {
			const instance = this.core.instance(true);
			const run = () => {
				const session: Session = {
					request: (kind, payload) => Promise.resolve(serve(answering, kind, payload)),
					batch: (bytes, start, end) => sink(bytes, start, end) !== false,
					error: undefined,
					stopped: false,
				};
				return this.run(instance, entries, options, session);
			};
			const done = instance.queue.then(run, run);
			instance.queue = done.catch(() => undefined);
			return done;
		}
		return this.replay(entries, options, answering, sink);
	}

	private answering(host: Host): Host {
		return host.files === undefined && this.core.files !== undefined ? { ...host, files: this.core.files } : host;
	}

	/** Replay a reading until every answer the host gives as a promise was at hand. */
	private async replay(
		entries: readonly Entry[],
		options: ReadOptions,
		host: Host,
		sink: BatchSink,
	): Promise<ReadResult> {
		const instance = this.core.instance(false);
		const answers = new Map<string, Answer>();
		const latin1 = new TextDecoder("latin1");
		for (;;) {
			if (instance.session !== undefined) {
				throw new KdlithError(Status.State, "a reading is already running in this core's synchronous instance");
			}
			const waiting = new Map<string, Promise<void>>();
			const batches: Uint8Array[] = [];
			const session: Session = {
				request(kind, payload) {
					const key = `${kind}:${latin1.decode(payload)}`;
					const known = answers.get(key);
					if (known !== undefined) return known;
					const answer = serve(host, kind, payload);
					if (!isThenable(answer)) {
						answers.set(key, answer);
						return answer;
					}
					if (!waiting.has(key)) {
						waiting.set(
							key,
							Promise.resolve(answer).then((settled) => {
								answers.set(key, settled);
							}),
						);
					}
					return { status: AnswerStatus.Error, body: utf8Of("the host's answer is not at hand yet") };
				},
				batch(bytes, start, end) {
					if (waiting.size === 0) batches.push(bytes.slice(start, end));
					return true;
				},
				error: undefined,
				stopped: false,
			};
			let result: ReadResult;
			try {
				result = this.run(instance, entries, options, session) as ReadResult;
			} catch (error) {
				if (waiting.size === 0) throw error;
				result = { failed: true, stopped: false };
			}
			if (waiting.size === 0) {
				for (const batch of batches) {
					if (sink(batch, 0, batch.length) === false) return { failed: false, stopped: true };
				}
				return result;
			}
			await Promise.all(waiting.values());
		}
	}

	/** Run one reading in `instance` under `session`. */
	private run(
		instance: Instance,
		entries: readonly Entry[],
		options: ReadOptions,
		session: Session,
	): ReadResult | Promise<ReadResult> {
		const e = instance.exports;
		const schema = this.handle(instance);
		const scope = new Scope(instance);
		let reader = 0;
		try {
			const o = scope.alloc(READ_OPTIONS);
			scope.u32(o, ABI_VERSION);
			scope.u32(o + 4, READ_OPTIONS);
			scope.u32(
				o + 8,
				(options.sites || options.valueSites ? 1 : 0) |
					(options.valueSites ? 1 << 4 : 0) |
					(options.origins ? 2 : 0) |
					(options.texts ? 1 << 3 : 0) |
					(options.links ? 1 << 8 : 0),
			);
			scope.u32(o + 12, options.local ? 0 : 1);
			scope.u32(
				o + 16,
				READ_HOST_FS | (options.hostValues ? READ_HOST_VALUES : 0) | (options.secrets ? READ_SECRETS : 0),
			);
			scope.u32(o + 20, options.batchBytes ?? 0);
			const [profiles, profileCount] = scope.strs(options.profiles);
			scope.u32(o + 24, profiles);
			scope.u32(o + 28, profileCount);
			scope.str(o + 32, options.root);
			const [sources, sourceCount] = scope.pairs(options.sources?.map((named) => [named.name, named.dir] as const));
			scope.u32(o + 40, sources);
			scope.u32(o + 44, sourceCount);
			const out = scope.alloc(4);
			instance.checked(e.kdlith_reader_new(schema, o, out));
			reader = instance.u32(out);
			for (const entry of entries) {
				if (typeof entry === "string") {
					const [at, n] = scope.text(entry);
					instance.checked(e.kdlith_reader_add_path(reader, at, n));
				} else if (entry.place !== undefined) {
					const add = e.kdlith_reader_add_source_in;
					if (add === undefined) {
						throw new KdlithError(
							Status.Unsupported,
							"the core places no source held in memory: it predates kdlith_reader_add_source_in",
						);
					}
					const o = scope.alloc(SOURCE_OPTIONS);
					scope.u32(o, ABI_VERSION);
					scope.u32(o + 4, SOURCE_OPTIONS);
					scope.str(o + 8, entry.name);
					scope.str(o + 16, entry.text);
					scope.str(o + 24, entry.place.source);
					scope.str(o + 32, entry.place.dir);
					instance.checked(add(reader, o));
				} else {
					const [name, nameLength] = scope.text(entry.name);
					const [text, textLength] = scope.text(entry.text);
					instance.checked(e.kdlith_reader_add_source(reader, name, nameLength, text, textLength));
				}
			}
		} catch (error) {
			if (reader !== 0) e.kdlith_reader_free(reader);
			scope.free();
			throw error;
		}
		scope.free();
		instance.session = session;
		const finish = (status: number): ReadResult => {
			instance.session = undefined;
			try {
				if (session.error !== undefined) throw session.error.value;
				if (status !== 0) {
					if (session.stopped && status === Status.Cancelled) return { failed: false, stopped: true };
					throw instance.lastError(status);
				}
				return { failed: e.kdlith_reader_failed(reader) === 1, stopped: false };
			} finally {
				e.kdlith_reader_free(reader);
			}
		};
		const fail = (error: unknown): never => {
			instance.session = undefined;
			throw trapped(instance, error);
		};
		let status: number | Promise<number>;
		try {
			status = instance.read(reader);
		} catch (error) {
			return fail(error);
		}
		if (typeof status === "number") return finish(status);
		return status.then(finish, fail);
	}
}
