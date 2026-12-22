#!/usr/bin/env node
// Test tool: drives the WebAssembly core (kdlith-core.wasm) through
// kdlith-abi/1 over the ABI scenarios, as a JavaScript host does.
//   wasm.mjs <kdlith-core.wasm> <suite>
// Each `golden` scenario without context handlers is read in the forms
// the WebAssembly core has: its entries from disk (`sync`, through
// WASI, the scenario's directory the module's PWD) and, where the
// scenario lists them, held in memory (`sync-sources`, and placed as a
// file of its own directory, `sync-placed`); its batches,
// handed over through the `kdlith_host.batch` import, must be the
// golden `vet data --format wire` wrote, byte for byte. The
// pause/resume form must refuse (KDLITH_ERR_UNSUPPORTED): the reactor
// has no thread to pause a reading on. The report is libtest's JSON
// event stream, a scenario per test; the exit is 1 when one fails.
import { readdirSync, readFileSync, existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { WASI } from "node:wasi";

const [modulePath, suiteArg] = process.argv.slice(2);
if (modulePath === undefined || suiteArg === undefined) {
	process.stderr.write("usage: wasm.mjs <kdlith-core.wasm> <suite>\n");
	process.exit(2);
}
const suite = resolve(suiteArg);
const module = new WebAssembly.Module(readFileSync(modulePath));
process.stderr.write(`kdlith-core.wasm: ${readFileSync(modulePath).length} bytes\n`);

const ABI_VERSION = 1;
const STEP_ERROR = 4;
const ERR_UNSUPPORTED = 11;
const WIRE = { sites: 1, origins: 1 << 1, texts: 1 << 3, "value-sites": 1 << 4, links: 1 << 8 };
const SOURCE_OPTIONS_SIZE = 40;
const SCHEMA_OPTIONS_SIZE = 104; // sizeof(kdlith_schema_options) on wasm32
const READ_OPTIONS_SIZE = 48; // sizeof(kdlith_read_options) on wasm32

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** One instance of the core, standing in `dir`. */
function instantiate(dir) {
	const wasi = new WASI({
		version: "preview1",
		env: { PWD: dir },
		preopens: { "/": "/" },
		returnOnExit: true,
	});
	const host = { batches: [], requests: 0 };
	let core;
	const imports = {
		...wasi.getImportObject(),
		kdlith_host: {
			// The scenarios this tool reads ask nothing of the host.
			request: () => {
				host.requests += 1;
				return 1;
			},
			batch: (_user, ptr, len) => {
				host.batches.push(new Uint8Array(core.memory.buffer, ptr, len).slice());
				return 0;
			},
		},
	};
	const instance = new WebAssembly.Instance(module, imports);
	wasi.initialize(instance);
	core = instance.exports;
	return { core, host };
}

/** Bytes placed in the core's memory: [pointer, length]. */
function place(core, bytes) {
	const ptr = core.kdlith_alloc(Math.max(bytes.length, 1));
	new Uint8Array(core.memory.buffer, ptr, bytes.length).set(bytes);
	return [ptr, bytes.length];
}

function lastError(core) {
	const out = core.kdlith_alloc(8);
	const status = core.kdlith_last_error(out, out + 4);
	const view = new DataView(core.memory.buffer);
	const ptr = view.getUint32(out, true);
	const len = view.getUint32(out + 4, true);
	const message = decoder.decode(new Uint8Array(core.memory.buffer, ptr, len));
	return { status, message };
}

function check(core, status, what) {
	if (status !== 0) {
		const error = lastError(core);
		throw new Error(`${what}: status ${status}: ${error.message}`);
	}
}

function openSchema(core, path, flags) {
	const [pathPtr, pathLen] = place(core, encoder.encode(path));
	const options = core.kdlith_alloc(SCHEMA_OPTIONS_SIZE);
	new Uint8Array(core.memory.buffer, options, SCHEMA_OPTIONS_SIZE).fill(0);
	const view = new DataView(core.memory.buffer);
	view.setUint32(options, ABI_VERSION, true);
	view.setUint32(options + 4, SCHEMA_OPTIONS_SIZE, true);
	view.setUint32(options + 40, pathPtr, true);
	view.setUint32(options + 44, pathLen, true);
	const out = core.kdlith_alloc(4);
	check(core, core.kdlith_schema_open(options, out), "kdlith_schema_open");
	return new DataView(core.memory.buffer).getUint32(out, true);
}

function newReader(core, schema, wire) {
	const options = core.kdlith_alloc(READ_OPTIONS_SIZE);
	new Uint8Array(core.memory.buffer, options, READ_OPTIONS_SIZE).fill(0);
	const view = new DataView(core.memory.buffer);
	view.setUint32(options, ABI_VERSION, true);
	view.setUint32(options + 4, READ_OPTIONS_SIZE, true);
	view.setUint32(options + 8, wire, true);
	const out = core.kdlith_alloc(4);
	check(core, core.kdlith_reader_new(schema, options, out), "kdlith_reader_new");
	return new DataView(core.memory.buffer).getUint32(out, true);
}

/** Read the scenario's entries in `form`: the batches, concatenated. */
function readForm(manifest, dir, form) {
	const { core, host } = instantiate(dir);
	if (core.kdlith_abi_version() !== ABI_VERSION) {
		throw new Error(`the core speaks kdlith-abi/${core.kdlith_abi_version()}`);
	}
	const schema = openSchema(core, join(suite, manifest.schema));
	const wire = (manifest.wire ?? []).reduce((flags, name) => flags | (WIRE[name] ?? 0), 0);
	const reader = newReader(core, schema, wire);
	for (const entry of manifest.entries) {
		if (form === "sync-sources") {
			const [namePtr, nameLen] = place(core, encoder.encode(entry));
			const [textPtr, textLen] = place(core, readFileSync(join(dir, entry)));
			check(core, core.kdlith_reader_add_source(reader, namePtr, nameLen, textPtr, textLen), "add_source");
		} else if (form === "sync-placed") {
			// Held in memory, placed as a file of its own directory in the
			// local source (kdlith_source_options, wasm32: 40 bytes).
			const at = entry.lastIndexOf("/");
			const fields = [entry, readFileSync(join(dir, entry)), "", at < 0 ? "" : entry.slice(0, at)].map((field) =>
				typeof field === "string" ? place(core, encoder.encode(field)) : place(core, field),
			);
			const options = core.kdlith_alloc(SOURCE_OPTIONS_SIZE);
			const view = new DataView(core.memory.buffer);
			view.setUint32(options, ABI_VERSION, true);
			view.setUint32(options + 4, SOURCE_OPTIONS_SIZE, true);
			fields.forEach(([ptr, len], n) => {
				view.setUint32(options + 8 + n * 8, len === 0 ? 0 : ptr, true);
				view.setUint32(options + 12 + n * 8, len, true);
			});
			check(core, core.kdlith_reader_add_source_in(reader, options), "add_source_in");
		} else {
			const [pathPtr, pathLen] = place(core, encoder.encode(entry));
			check(core, core.kdlith_reader_add_path(reader, pathPtr, pathLen), "add_path");
		}
	}
	// No callback table and no batch function: the imports answer.
	check(core, core.kdlith_read(reader, 0, 0, 0), "kdlith_read");
	const failed = core.kdlith_reader_failed(reader);
	core.kdlith_reader_free(reader);
	core.kdlith_schema_free(schema);
	const length = host.batches.reduce((sum, batch) => sum + batch.length, 0);
	const bytes = new Uint8Array(length);
	let at = 0;
	for (const batch of host.batches) {
		bytes.set(batch, at);
		at += batch.length;
	}
	return { bytes, failed, requests: host.requests };
}

/** The pause/resume form refuses with KDLITH_ERR_UNSUPPORTED. */
function stepRefused(manifest, dir) {
	const { core } = instantiate(dir);
	const schema = openSchema(core, join(suite, manifest.schema));
	const reader = newReader(core, schema, 0);
	const out = core.kdlith_alloc(8);
	const step = core.kdlith_step(reader, out, out + 4);
	const error = lastError(core);
	core.kdlith_reader_free(reader);
	core.kdlith_schema_free(schema);
	if (step !== STEP_ERROR || error.status !== ERR_UNSUPPORTED) {
		throw new Error(`step: ${step}, status ${error.status} (${error.message})`);
	}
}

function equal(one, other) {
	if (one.length !== other.length) return false;
	return one.every((byte, at) => byte === other[at]);
}

function scenario(name, manifest) {
	const dir = join(suite, manifest.dir);
	const golden = readFileSync(join(suite, manifest.golden));
	const listed = manifest.forms ?? ["sync"];
	const forms = ["sync", "sync-sources", "sync-placed"].filter(
		(form) => listed.includes(form) || (form === "sync" && !manifest.forms),
	);
	const lines = [];
	for (const form of forms) {
		const read = readForm(manifest, dir, form);
		if (read.failed !== (manifest.failed ? 1 : 0)) {
			throw new Error(`${form}: failed=${read.failed}`);
		}
		if (!equal(read.bytes, golden)) {
			throw new Error(`${form}: ${read.bytes.length} bytes differ from the golden's ${golden.length}`);
		}
		lines.push(`${form}: ${golden.length} bytes equal, ${read.requests} requests`);
	}
	stepRefused(manifest, dir);
	lines.push("step: refused, unsupported");
	return lines.join("\n");
}

const root = join(suite, "abi");
const cases = readdirSync(root)
	.sort()
	.map((dir) => ({ name: `abi/${dir}`, path: join(root, dir, "abi.json") }))
	.filter(({ path }) => existsSync(path))
	.map((entry) => ({ ...entry, manifest: JSON.parse(readFileSync(entry.path, "utf8")) }))
	.filter(({ manifest }) => manifest.case === "golden" && !(manifest.handlers?.length > 0))
	.filter(({ manifest }) => !manifest.forms || manifest.forms.some((form) => form.startsWith("sync")));

const event = (record) => process.stdout.write(`${JSON.stringify(record)}\n`);
event({ type: "suite", event: "started", test_count: cases.length });
let passed = 0;
let failed = 0;
const started = performance.now();
for (const { name, manifest } of cases) {
	event({ type: "test", event: "started", name });
	try {
		const stdout = scenario(name, manifest);
		event({ type: "test", name, event: "ok", stdout: `${stdout}\n` });
		passed += 1;
	} catch (error) {
		event({ type: "test", name, event: "failed", stdout: `${error?.message ?? error}\n` });
		failed += 1;
	}
}
event({
	type: "suite",
	event: failed === 0 ? "ok" : "failed",
	passed,
	failed,
	ignored: 0,
	measured: 0,
	filtered_out: 0,
	exec_time: (performance.now() - started) / 1000,
});
process.exitCode = failed === 0 ? 0 : 1;
