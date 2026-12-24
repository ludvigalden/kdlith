// The cases a ts.json scenario names, and the forms a reading takes.

import * as k from "../../../pkg/es/core/src/index.ts";
import { loadCore, nodeFileSystem } from "../../../pkg/es/core/src/node.ts";
import type { Lane } from "./main.ts";
import { type Module, modules } from "./modules.ts";
import { fs, inspect, process } from "./node.ts";
import { judgeLinks, judgeSites } from "./oracle.ts";

/** The directory of a relative `/`-separated path, empty for a bare name. */
function dirname(path: string): string {
	const at = path.lastIndexOf("/");
	return at < 0 ? "" : path.slice(0, at);
}

/** A ts.json manifest: one reading, or one refusal, through a generated module. */
export interface Scenario {
	description: string;
	/**
	 * typed (records compared with a golden in every form), collect
	 * (references resolved across the reading), secrets (what each
	 * secret field holds, withheld and handed over), values (absent computed
	 * defaults answered by the host), stop (the reading stopped after its
	 * first record), digest, core, host-error, handler-error,
	 * link-escape (an import through a link out of the tree, refused
	 * alike in every form) or stale-use (a module whose extern module was
	 * generated from another version of the used schema, refused by its
	 * reader).
	 */
	case: string;
	module?: string;
	/** The directory, under the suite, the entries are named from and the scenario runs in. */
	dir?: string;
	entries?: string[];
	/**
	 * Links planted in a scratch copy of dir, which the scenario then
	 * runs in: each name in the copy points to the absolute path of a
	 * file under the suite (the corpus holds no links).
	 */
	links?: Record<string, string>;
	/** NAME=DIR named sources, DIR under the suite. */
	sources?: string[];
	/** The schema's entry document under the suite, for the CLI the sites and links are judged against. */
	schema?: string;
	handlers?: string[];
	/** Judge every record's sites against the CLI's. */
	sites?: boolean;
	/** Judge them, those of the values within a value among them, read with `valueSites`. */
	"value-sites"?: boolean;
	/** Read with ReadOptions.local: no reference is linked across the reading. */
	local?: boolean;
	/** Read with `texts` and require every document item's text to be its file's. */
	texts?: boolean;
	/**
	 * The forms the reading takes: node (the operating system's files
	 * through node:fs, synchronously), memory (the scenario's directory
	 * held in memory), documents (the entries held in memory, each placed
	 * as a file of its own directory), and
	 * promise-jspi and promise-replay (the directory held in memory,
	 * every answer of the host a promise, read in the asynchronous form
	 * named). All five when empty.
	 */
	forms?: string[];
	/** The file, under the suite, the case's lines must equal. */
	golden?: string;
	/** The key=value file, in dir, the values case answers from. */
	values?: string;
	/** What the core case loads: env, absent, missing, abi or streaming. */
	core?: string;
	expect?: Expect;
}

interface Expect {
	status?: number;
	"message-contains"?: string;
	failed?: boolean;
	"diagnostic-contains"?: string;
	/** A CLI scenario's golden of standard error, under the suite, the diagnostics must render as in every form. */
	rendered?: string;
}

const KEYS = new Set([
	"description",
	"case",
	"module",
	"dir",
	"entries",
	"links",
	"sources",
	"schema",
	"handlers",
	"sites",
	"value-sites",
	"local",
	"texts",
	"forms",
	"golden",
	"values",
	"core",
	"expect",
]);

const ALL_FORMS = ["node", "memory", "documents", "promise-jspi", "promise-replay"];

/** One scenario's run. */
export class Run {
	readonly lane: Lane;
	readonly name: string;
	readonly s: Scenario;
	/** The scenario's directory. */
	readonly dir: string;
	/** The scratch directory the links are planted in, when any. */
	readonly scratch: string | undefined;
	private readonly schemas = new Map<string, k.Schema>();

	constructor(lane: Lane, name: string, s: Scenario) {
		this.lane = lane;
		this.name = name;
		this.s = s;
		const dir = s.dir === undefined ? lane.suite : `${lane.suite}/${s.dir}`;
		const links = Object.entries(s.links ?? {});
		if (links.length === 0) {
			this.dir = dir;
			return;
		}
		this.scratch = fs.mkdtempSync(`${process.env.TMPDIR ?? "/tmp"}/kdlith-ts-links-`);
		this.dir = `${fs.realpathSync(this.scratch)}/tree`;
		fs.cpSync(dir, this.dir, { recursive: true });
		for (const [name, target] of links) {
			fs.symlinkSync(fs.realpathSync(`${lane.suite}/${target}`), `${this.dir}/${name}`);
		}
	}

	get entries(): string[] {
		return this.s.entries ?? [];
	}

	module(): Module {
		const module = modules[this.s.module ?? ""];
		if (module === undefined) throw new Error(`no generated module ${JSON.stringify(this.s.module)}`);
		return module;
	}

	/** The lane's core of `form`, compiled once: sync, jspi or replay. */
	core(form: string): k.Core {
		let core = this.lane.cores.get(form);
		if (core === undefined) {
			const asyncForm = form === "jspi" || form === "replay" ? form : undefined;
			core = new k.Core(this.lane.module, { name: this.lane.corePath, files: nodeFileSystem, asyncForm });
			this.lane.cores.set(form, core);
		}
		return core;
	}

	/** The scenario's module's schema, opened in the core of `form`. */
	schema(form: string): k.Schema {
		const core = coreForm(form);
		let schema = this.schemas.get(core);
		if (schema === undefined) {
			const module = this.module();
			schema = module.open(this.core(core));
			if (schema.digest !== module.digest) {
				throw new Error(
					`the schema opened to ${k.hex(schema.digest)}, the module was generated against ${k.hex(module.digest)}`,
				);
			}
			this.schemas.set(core, schema);
		}
		return schema;
	}

	close(): void {
		for (const schema of this.schemas.values()) schema.close();
		if (this.scratch !== undefined) fs.rmSync(this.scratch, { recursive: true, force: true });
	}

	/** The handlers the scenario names, each answering after `wrap`. */
	handlers(wrap: <T>(value: T) => k.Maybe<T>): Record<string, k.HandlerFn> {
		const out: Record<string, k.HandlerFn> = {};
		for (const name of this.s.handlers ?? []) {
			if (name === "copy-fields") out[name] = (request) => wrap(copyFields(request));
		}
		return out;
	}

	/**
	 * The reading of `form`: the reader's options and host, the entries
	 * as the form gives them, and whether it reads asynchronously.
	 */
	form(form: string, options: k.ReadOptions = {}, host: k.Host = {}): Form {
		const sources = this.s.sources ?? [];
		const named = (inMemory: boolean): k.NamedSource[] =>
			sources.map((spec) => {
				const [name, dir] = split(spec);
				const path = `${this.lane.suite}/${dir}`;
				if (!inMemory) return { name, dir: path };
				if (!path.startsWith(`${this.dir}/`)) {
					throw new Error(`the named source ${name} is outside the scenario's directory`);
				}
				return { name, dir: path.slice(this.dir.length) };
			});
		switch (form) {
			case "node":
				return {
					async: false,
					entries: this.entries,
					options: { ...options, sources: named(false) },
					host: { handlers: this.handlers(now), ...host },
					core: "sync",
				};
			case "memory":
				return {
					async: false,
					entries: this.entries,
					options: { ...options, sources: named(true) },
					host: { files: k.memoryFileSystem(tree(this.dir)), handlers: this.handlers(now), ...host },
					core: "sync",
				};
			case "documents":
				return {
					async: false,
					// Each entry placed as a file of its own directory, so an
					// import beside it resolves as it does from the disk.
					entries: this.entries.map((entry) => ({
						name: entry,
						text: fs.readFileSync(entry, "utf8"),
						place: { dir: dirname(entry) },
					})),
					options: { ...options, sources: named(false) },
					host: { handlers: this.handlers(now), ...host },
					core: "sync",
				};
			case "promise-jspi":
			case "promise-replay":
				return {
					async: true,
					entries: this.entries,
					options: { ...options, sources: named(true) },
					host: { files: promised(k.memoryFileSystem(tree(this.dir))), handlers: this.handlers(later), ...host },
					core: form.slice("promise-".length),
				};
		}
		throw new Error(`unknown form ${form}`);
	}

	forms(fallback: readonly string[] = ALL_FORMS): string[] {
		const forms = this.s.forms ?? [];
		return forms.length === 0 ? [...fallback] : forms;
	}

	/** Compare `lines` with the scenario's golden; KDLITH_TS_BLESS=1 writes the golden instead. */
	golden(what: string, lines: readonly string[]): void {
		if (this.s.golden === undefined) throw new Error("the scenario names no golden");
		const text = `${lines.join("\n")}\n`;
		const path = `${this.lane.suite}/${this.s.golden}`;
		if (process.env.KDLITH_TS_BLESS === "1") {
			fs.writeFileSync(path, text);
			return;
		}
		const want = fs.readFileSync(path, "utf8");
		if (want !== text) throw new Error(`${what} differs from ${this.s.golden}\n${diff(want, text)}`);
	}

	/** Judge a refusal against the scenario's expect. */
	expectError(error: unknown): void {
		if (error === undefined) throw new Error("no error; the scenario expects one");
		const expect = this.s.expect ?? {};
		const status = k.statusOf(error);
		const message = error instanceof Error ? error.message : String(error);
		if (expect.status !== undefined && status !== expect.status) {
			throw new Error(`status ${status} (${message}); the scenario expects ${expect.status}`);
		}
		const contains = expect["message-contains"];
		if (contains !== undefined && !message.includes(contains)) {
			throw new Error(`error ${JSON.stringify(message)} does not contain ${JSON.stringify(contains)}`);
		}
	}
}

interface Form {
	async: boolean;
	entries: readonly k.Entry[];
	options: k.ReadOptions;
	host: k.Host;
	core: string;
}

function coreForm(form: string): string {
	if (form === "promise-jspi" || form === "jspi") return "jspi";
	if (form === "promise-replay" || form === "replay") return "replay";
	return "sync";
}

function split(spec: string): [string, string] {
	const at = spec.indexOf("=");
	if (at < 0) throw new Error(`source ${JSON.stringify(spec)} is not NAME=DIR`);
	return [spec.slice(0, at), spec.slice(at + 1)];
}

function now<T>(value: T): k.Maybe<T> {
	return value;
}

/** `value` a little later, as a host that waits for its answers gives it. */
function later<T>(value: T): k.Maybe<T> {
	return new Promise((resolve) => setTimeout(() => resolve(value), 0));
}

/** Every file under `dir`, by its path from `dir` as the root. */
function tree(dir: string): Map<string, Uint8Array> {
	const out = new Map<string, Uint8Array>();
	const walk = (path: string, under: string): void => {
		for (const entry of fs.readdirSync(path, { withFileTypes: true })) {
			const child = `${path}/${entry.name}`;
			if (entry.isDirectory()) walk(child, `${under}/${entry.name}`);
			else if (entry.isFile()) out.set(`${under}/${entry.name}`, fs.readFileSync(child));
		}
	};
	walk(dir, "");
	return out;
}

/** `files` answering every request as a promise. */
function promised(files: k.FileSystem): k.FileSystem {
	return {
		locate: async (path) => {
			await later(0);
			return files.locate(path);
		},
		read: async (path, max) => {
			await later(0);
			return files.read(path, max);
		},
		stat: async (path) => {
			await later(0);
			return files.stat(path);
		},
		list: async (path) => {
			await later(0);
			return files.list(path);
		},
	};
}

/** The copy-fields context handler, as the CLI's built-in makes it: a set of each field's slot to its value. */
function copyFields(request: k.HandlerRequest): k.Effect[] {
	return [...request.fields].map(([key, value]) => k.setSlot(key, value as k.HostValue));
}

function diff(want: string, got: string): string {
	const w = want.split("\n");
	const g = got.split("\n");
	for (let i = 0; i < w.length || i < g.length; i++) {
		if (w[i] !== g[i]) return `line ${i + 1}:\n  golden ${w[i] ?? ""}\n  read   ${g[i] ?? ""}`;
	}
	return "";
}

/** One typed reading, as the scenarios compare it. */
export interface Outcome {
	lines: string[];
	sites: k.Site[][];
	failed: boolean;
	stopped: boolean;
	diagnostics: k.Diagnostic[];
}

/** A record's or declaration's canonical line: as the Go lane and the Rust oracle print it. */
function line(record: k.TypedRecord<k.ItemValue>): string {
	if (record.error !== undefined) return `mismatch ${record.nodeName} ${record.typeName} ${record.error.message}`;
	return `${record.role} ${record.nodeName} ${record.typeName} ${k.stringify(record.value)}`;
}

/** Read the scenario's entries in `form`, at most `limit` records. */
async function readTyped(
	run: Run,
	form: string,
	options: k.ReadOptions = {},
	host: k.Host = {},
	limit = Infinity,
): Promise<Outcome> {
	const f = run.form(
		form,
		{ sites: run.s.sites, valueSites: run.s["value-sites"], texts: run.s.texts, local: run.s.local, ...options },
		host,
	);
	const reader = run.module().reader(run.schema(form)).withOptions(f.options).withHost(f.host);
	const out: Outcome = { lines: [], sites: [], failed: false, stopped: false, diagnostics: [] };
	let records = 0;
	let texts = 0;
	const each = (item: k.Item<k.ItemValue>): boolean => {
		if (item.kind === "document" && run.s.texts === true) {
			if (item.text !== fs.readFileSync(item.path, "utf8")) {
				throw new Error(`${form}: ${item.path}: the document item's text is not its file's`);
			}
			texts++;
		} else if (item.kind === "record") {
			out.lines.push(line(item.record));
			out.sites.push(item.record.sites);
			if (++records >= limit) {
				out.stopped = true;
				return false;
			}
		} else if (item.kind === "diagnostic") {
			out.lines.push(`diagnostic ${item.diagnostic.code}`);
			out.diagnostics.push(item.diagnostic);
		}
		return true;
	};
	out.failed = f.async ? await reader.readAsync(f.entries, each) : reader.read(f.entries, each);
	if (run.s.texts === true && texts === 0) throw new Error(`${form}: no document item carried a text`);
	return out;
}

/** The secrets a value holds, in field order: a line each, its path and that it is withheld or its value. */
function secretsOf(value: unknown, path: string): string[] {
	if (value instanceof k.Secret)
		return [value.withheld ? `${path} withheld` : `${path} holds ${k.stringify(value.value)}`];
	if (typeof value !== "object" || value === null || value instanceof Map) return [];
	return Object.entries(value).flatMap(([key, held]) => secretsOf(held, path === "" ? key : `${path}.${key}`));
}

/**
 * Read the entries once as they are and once with ReadOptions.secrets:
 * each record as it stringifies, which shows no secret either way, then
 * what each secret it holds holds.
 */
function secretsCase(run: Run): void {
	const lines: string[] = [];
	for (const secrets of [false, true]) {
		const how = secrets ? "handed" : "withheld";
		const f = run.form("node", { secrets }, {});
		const reader = run.module().reader(run.schema("node")).withOptions(f.options).withHost(f.host);
		reader.read(f.entries, (item) => {
			if (item.kind === "diagnostic")
				lines.push(`${how} diagnostic ${item.diagnostic.code} ${item.diagnostic.message}`);
			if (item.kind === "other" && item.code === 4) {
				if (new TextDecoder().decode(item.payload.bytes()).includes("sk-1") !== secrets)
					throw new Error(`a contribution read ${how}`);
				for (const text of [
					JSON.stringify(item),
					String(item.payload),
					inspect(item, { showHidden: true, getters: true, depth: null }),
				]) {
					if (!/\[\d+ bytes\]/.test(text) || text.includes("sk-1"))
						throw new Error("a contribution prints its payload");
				}
			}
			if (item.kind !== "record") return;
			if (item.record.error !== undefined) {
				lines.push(`${how} mismatch ${item.record.error.mismatch}`);
				return;
			}
			lines.push(`${how} ${line(item.record)}`, ...secretsOf(item.record.value, "").map((one) => `${how} ${one}`));
			const printed = [
				JSON.stringify(item.record.value),
				inspect(item.record.value, { showHidden: true, getters: true, depth: null }),
			];
			if (printed.some((text) => text.includes("sk-1"))) throw new Error("a record prints its secret");
		});
	}
	run.golden("secrets", lines);
}

/** Run the scenario `name` of the lane. */
export async function runScenario(lane: Lane, name: string): Promise<void> {
	const raw = JSON.parse(fs.readFileSync(`${lane.suite}/${name}/ts.json`, "utf8")) as Record<string, unknown>;
	for (const key of Object.keys(raw)) {
		if (!KEYS.has(key)) throw new Error(`${name}/ts.json: unknown field ${JSON.stringify(key)}`);
	}
	const run = new Run(lane, name, raw as unknown as Scenario);
	process.chdir(run.dir);
	try {
		switch (run.s.case) {
			case "typed":
				return await typedCase(run);
			case "stop":
				return await stopCase(run);
			case "collect":
				return await collectCase(run);
			case "secrets":
				return secretsCase(run);
			case "values":
				return await valuesCase(run);
			case "digest":
				return digestCase(run);
			case "core":
				return await coreCase(run);
			case "host-error":
				return await hostErrorCase(run);
			case "handler-error":
				return await handlerErrorCase(run);
			case "link-escape":
				return await linkEscapeCase(run);
			case "stale-use":
				return staleUseCase(run);
		}
		throw new Error(`unknown case ${JSON.stringify(run.s.case)}`);
	} finally {
		run.close();
	}
}

/** Read the entries in every form; each form's lines must be the golden, and with sites each record's sites the CLI's. */
async function typedCase(run: Run): Promise<void> {
	let first: Outcome | undefined;
	for (const form of run.forms()) {
		const out = await readTyped(run, form).catch((error: unknown) => {
			throw new Error(`${form}: read: ${(error as Error).message}`, { cause: error });
		});
		run.golden(form, out.lines);
		const rendered = run.s.expect?.rendered;
		if (rendered !== undefined) {
			// What the command says of itself, a line that begins `kdlith:`, is
			// no diagnostic.
			const printed = fs.readFileSync(`${run.lane.suite}/${rendered}`, "utf8");
			const want = printed.replace(/^kdlith: .*\n/gm, "");
			const got = out.diagnostics.map((diagnostic) => `${k.renderDiagnostic(diagnostic)}\n`).join("");
			if (got !== want) throw new Error(`${form}: the diagnostics do not render as ${rendered}:\n${got}`);
		}
		first ??= out;
	}
	const expect = run.s.expect?.failed;
	if (expect !== undefined && first!.failed !== expect) {
		throw new Error(`the reading failed=${first!.failed}; the scenario expects ${expect}`);
	}
	if (run.s.sites || run.s["value-sites"]) judgeSites(run, first!.sites);
}

/**
 * Stop the reading after its first record, in every form: the reading
 * ends without an error and gives nothing more, and the same schema
 * reads again, to the end, afterwards.
 */
async function stopCase(run: Run): Promise<void> {
	if (run.s.golden === undefined) throw new Error("the scenario names no golden");
	const want = fs.readFileSync(`${run.lane.suite}/${run.s.golden}`, "utf8").split("\n");
	const firstRecord = want.findIndex((text) => !text.startsWith("diagnostic "));
	for (const form of run.forms()) {
		const out = await readTyped(run, form, {}, {}, 1);
		if (!out.stopped) throw new Error(`${form}: the reading did not stop`);
		const expected = want.slice(0, firstRecord + 1);
		if (out.lines.join("\n") !== expected.join("\n")) {
			throw new Error(
				`${form}: the stopped reading read ${JSON.stringify(out.lines)}, not ${JSON.stringify(expected)}`,
			);
		}
		const again = await readTyped(run, form);
		run.golden(`${form} after the stop`, again.lines);
	}
}

/** The references a value holds, in field order. */
function refsOf(value: unknown, out: k.Ref[] = []): k.Ref[] {
	if (value instanceof k.Ref) {
		out.push(value);
	} else if (Array.isArray(value)) {
		for (const element of value) refsOf(element, out);
	} else if (value instanceof Map) {
		for (const element of value.values()) refsOf(element, out);
	} else if (typeof value === "object" && value !== null) {
		for (const element of Object.values(value)) refsOf(element, out);
	}
	return out;
}

function resolution(reading: k.Reading<k.ItemValue>, node: string, ref: k.Ref): string {
	const head = `ref ${node} ${ref.domain}:${ref.written}`;
	let target: k.TypedRecord<k.ItemValue>;
	try {
		target = reading.resolve(ref);
	} catch (error) {
		if (error instanceof k.LinkError && error.reason === "not-linked-here") return `${head} not linked here`;
		return `${head} error ${(error as Error).message}`;
	}
	return `${head} -> ${target.nodeName} ${target.typeName} ${k.stringify(target.value)}`;
}

/** Read the entries whole and resolve every reference the records hold against the reading's links. */
async function collectCase(run: Run): Promise<void> {
	let judged = false;
	for (const form of run.forms()) {
		const f = run.form(form);
		const reader = run.module().reader(run.schema(form)).withOptions(f.options).withHost(f.host);
		const reading = f.async ? await reader.collectAsync(f.entries) : reader.collect(f.entries);
		const lines: string[] = [];
		for (const record of reading.records()) {
			for (const ref of refsOf(record.value)) lines.push(resolution(reading, record.nodeName, ref));
		}
		for (const diagnostic of reading.diagnostics) lines.push(`diagnostic ${diagnostic.code}`);
		run.golden(form, lines);
		if (!judged) {
			judgeLinks(run, reading.links);
			judged = true;
		}
	}
}

/** A list of strings as Rust's Debug spells it. */
function debugList(items: readonly string[]): string {
	return `[${items.map((item) => JSON.stringify(item)).join(", ")}]`;
}

/**
 * Answer each absent computed default from the scenario's key=value
 * file, keyed by the incoming stage slot and the default's one
 * dependency, as the Rust resolver exercise does; every call is logged
 * in that exercise's form, then the records.
 */
async function valuesCase(run: Run): Promise<void> {
	if (run.s.values === undefined) throw new Error("the values case names no values file");
	const values = new Map<string, string>();
	for (const raw of fs.readFileSync(run.s.values, "utf8").split("\n")) {
		const text = raw.trim();
		if (text === "" || text.startsWith("#")) continue;
		const at = text.indexOf("=");
		if (at < 0) throw new Error(`malformed line ${JSON.stringify(text)}`);
		values.set(text.slice(0, at), text.slice(at + 1));
	}
	for (const form of run.forms(["node", "promise-jspi", "promise-replay"])) {
		const lines: string[] = [];
		const answer = (request: k.ValueRequest): string => {
			const stageValue = request.context.get("stage");
			const stage = typeof stageValue === "string" ? stageValue : "-";
			const providers = request.providers.map(
				(provider) =>
					`${provider.id} ttl=${provider.ttl ?? "-"} argc=${provider.command.length} argv=${debugList(provider.command)}`,
			);
			lines.push(
				`call source=${request.document} site=${request.site.start.line}:${request.site.start.column} node=${request.node} field=${request.field} type=${request.type} secret=${request.sensitivity === "secret"} stage=${stage} dependencies=${debugList(request.dependencies)} providers=${debugList(providers)}`,
			);
			if (request.dependencies.length !== 1) throw new Error("expected exactly one dependency");
			const key = `${stage}/${request.dependencies[0]}`;
			const value = values.get(key);
			if (value === undefined) throw new Error(`no fixture value for ${key}`);
			return value;
		};
		const async = form.startsWith("promise-");
		const out = await readTyped(
			run,
			form,
			{ hostValues: true },
			{ value: async ? (request) => later(answer(request)) : answer },
		);
		for (const diagnostic of out.diagnostics) lines.push(`message ${diagnostic.code} ${diagnostic.text}`);
		lines.push(...out.lines);
		if (fs.existsSync("provider-executed")) lines.push("provider command executed");
		run.golden(`${form}: calls and records`, lines);
	}
}

/**
 * A schema compiled to another digest than the host expects is refused
 * when it opens, and a module's reader refuses a schema of another
 * digest than its types were generated against.
 */
function digestCase(run: Run): void {
	const module = run.module();
	const core = run.core("sync");
	let refusal: unknown;
	try {
		core.openSchema({ ...module.source(), digest: module.digest ^ 1n, checkDigest: true });
	} catch (error) {
		refusal = error;
	}
	if (k.statusOf(refusal) !== k.Status.Digest) throw new Error(`another digest opened: ${String(refusal)}`);
	if (!(refusal as Error).message.includes(k.hex(module.digest))) {
		throw new Error(`the refusal does not name the compiled digest: ${(refusal as Error).message}`);
	}
	for (const [name, other] of Object.entries(modules)) {
		if (name === run.s.module || other.digest === module.digest) continue;
		const schema = other.open(core);
		try {
			module.reader(schema);
		} catch (error) {
			run.expectError(error);
			return;
		} finally {
			schema.close();
		}
		throw new Error(`the ${run.s.module} reader took the ${name} schema`);
	}
	throw new Error("no other module to refuse");
}

/**
 * A module generated against one version of a used schema, whose extern
 * module was generated from another, opens its schema, and its reader
 * refuses it, naming the use.
 */
function staleUseCase(run: Run): void {
	const module = run.module();
	const schema = module.open(run.core("sync"));
	try {
		module.reader(schema);
	} catch (error) {
		run.expectError(error);
		return;
	} finally {
		schema.close();
	}
	throw new Error(`the ${run.s.module} reader took its schema`);
}

/** A module of kdlith-abi/2: memory and kdlith_abi_version, which answers 2. */
const ABI2 = new Uint8Array([
	0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7f, 0x03, 0x02, 0x01, 0x00,
	0x05, 0x03, 0x01, 0x00, 0x01, 0x07, 0x1f, 0x02, 0x06, 0x6d, 0x65, 0x6d, 0x6f, 0x72, 0x79, 0x02, 0x00, 0x12, 0x6b,
	0x64, 0x6c, 0x69, 0x74, 0x68, 0x5f, 0x61, 0x62, 0x69, 0x5f, 0x76, 0x65, 0x72, 0x73, 0x69, 0x6f, 0x6e, 0x00, 0x00,
	0x0a, 0x06, 0x01, 0x04, 0x00, 0x41, 0x02, 0x0b,
]);

/** Load the core the way the scenario says and judge the load against the expectation. */
async function coreCase(run: Run): Promise<void> {
	const env = process.env.KDLITH_CORE_WASM;
	try {
		switch (run.s.core) {
			case "env": {
				process.env.KDLITH_CORE_WASM = run.lane.corePath;
				const core = loadCore();
				if (core.abiVersion() !== k.ABI_VERSION) throw new Error(`the core speaks kdlith-abi/${core.abiVersion()}`);
				run.module().open(core).close();
				return;
			}
			case "streaming": {
				// A response served as application/wasm compiles while it
				// streams, as a browser fetches the core.
				const response = new Response(fs.readFileSync(run.lane.corePath), {
					headers: { "content-type": "application/wasm" },
				});
				const core = await k.Core.load(response, { name: "kdlith-core.wasm", files: nodeFileSystem });
				const schema = run.module().open(core);
				const out = await readTypedWith(run, schema);
				run.golden("streaming", out);
				schema.close();
				return;
			}
			case "missing":
				delete process.env.KDLITH_CORE_WASM;
				run.expectError(attempt(() => loadCore()));
				return;
			case "absent":
				run.expectError(attempt(() => loadCore(`${run.lane.suite}/${run.name}/no-such-core.wasm`)));
				return;
			case "abi":
				run.expectError(attempt(() => k.Core.compile(ABI2, { name: "abi2.wasm" })));
				return;
		}
		throw new Error(`unknown core ${JSON.stringify(run.s.core)}`);
	} finally {
		if (env === undefined) delete process.env.KDLITH_CORE_WASM;
		else process.env.KDLITH_CORE_WASM = env;
	}
}

async function readTypedWith(run: Run, schema: k.Schema): Promise<string[]> {
	const lines: string[] = [];
	const reader = run.module().reader(schema);
	await reader.readAsync(run.entries, (item) => {
		if (item.kind === "record") lines.push(line(item.record));
		else if (item.kind === "diagnostic") lines.push(`diagnostic ${item.diagnostic.code}`);
	});
	return lines;
}

function attempt(fn: () => unknown): unknown {
	try {
		fn();
	} catch (error) {
		return error;
	}
	return undefined;
}

/**
 * Files that all fail. The reading's directory stats as one, since a
 * reading through the host checks it before it reads a document.
 */
const failingFiles: k.FileSystem = {
	locate: (path) => path,
	read: () => {
		throw new Error("the host refuses to read");
	},
	stat: (path) => {
		if (k.cleanPath(path) === "/") return { kind: "directory", size: 0 };
		throw new Error("the host refuses to read");
	},
	list: () => {
		throw new Error("the host refuses to read");
	},
};

/** Read through a host whose files all fail, at once and as promises: the entry cannot be read, and the reading reports it as an error diagnostic. */
async function hostErrorCase(run: Run): Promise<void> {
	for (const form of run.forms(["node", "promise-jspi", "promise-replay"])) {
		const files = form.startsWith("promise-") ? promised(failingFiles) : failingFiles;
		const out = await readTyped(run, form, {}, { files });
		const expect = run.s.expect ?? {};
		if (expect.failed !== undefined && out.failed !== expect.failed) {
			throw new Error(`${form}: the reading failed=${out.failed}; the scenario expects ${expect.failed}`);
		}
		const contains = expect["diagnostic-contains"] ?? "";
		if (!out.diagnostics.some((diagnostic) => diagnostic.text.includes(contains))) {
			throw new Error(`${form}: no diagnostic contains ${JSON.stringify(contains)}: ${JSON.stringify(out.lines)}`);
		}
	}
}

/**
 * Read entries that import through a link leaving the scenario's tree,
 * from the operating system's files through node:fs, at once and as
 * promises under JSPI and under replay: every form refuses the import
 * with the diagnostic the scenario names, reads the same items, and
 * fails.
 */
async function linkEscapeCase(run: Run): Promise<void> {
	const expect = run.s.expect ?? {};
	const code = expect["diagnostic-contains"] ?? "";
	let first: Outcome | undefined;
	for (const form of run.forms(["node", "promise-jspi", "promise-replay"])) {
		const host = form.startsWith("promise-") ? { files: promised(nodeFileSystem) } : {};
		const out = await readTyped(run, form, {}, host);
		if (!out.failed) throw new Error(`${form}: the reading did not fail: ${JSON.stringify(out.lines)}`);
		if (!out.lines.includes(`diagnostic ${code}`)) {
			throw new Error(`${form}: no diagnostic ${code}: ${JSON.stringify(out.lines)}`);
		}
		first ??= out;
		if (out.lines.join("\n") !== first.lines.join("\n")) {
			throw new Error(`${form} read ${JSON.stringify(out.lines)}, the first form ${JSON.stringify(first.lines)}`);
		}
	}
}

/** Answer each HANDLER request with an error, at once and as a promise: the reading ends with the host's status and reason. */
async function handlerErrorCase(run: Run): Promise<void> {
	for (const form of run.forms(["node", "promise-jspi", "promise-replay"])) {
		const handlers: Record<string, k.HandlerFn> = {};
		for (const name of run.s.handlers ?? []) {
			handlers[name] = () => {
				const error = new Error(`the host refuses to handle ${name}`);
				if (form.startsWith("promise-")) return Promise.reject(error);
				throw error;
			};
		}
		let refusal: unknown;
		try {
			await readTyped(run, form, {}, { handlers });
		} catch (error) {
			refusal = error;
		}
		try {
			run.expectError(refusal);
		} catch (error) {
			throw new Error(`${form}: ${(error as Error).message}`);
		}
	}
}
