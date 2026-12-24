#!/usr/bin/env node
// Test tool: runs kdlith's WASI build as if it were the native binary:
// `kdlith-wasi.mjs <module.wasm> [arguments...]`. The host filesystem is
// preopened whole, the working directory reaches the module as PWD, and
// standard input, output and error are the process's own, so the
// fixture harness reads the streams as bytes from the module itself.
import { readFileSync } from "node:fs";
import { WASI } from "node:wasi";

const [path, ...args] = process.argv.slice(2);
if (path === undefined) {
	process.stderr.write("usage: kdlith-wasi.mjs <module.wasm> [arguments...]\n");
	process.exit(2);
}
const wasi = new WASI({
	version: "preview1",
	args: ["kdlith", ...args],
	env: { ...process.env, PWD: process.cwd() },
	preopens: { "/": "/" },
	returnOnExit: true,
});
// Loading the module is not running it: a missing or corrupt `.wasm` is
// a harness failure with its own message and exit 2. Only a trap while
// the module runs (a Rust panic aborts as `unreachable` on wasip1) is
// what a native panic is: a message on stderr and exit 101, never node's
// own exit 1 with a stack, which a scenario that expects exit 1 would
// take for its verdict.
let instance;
try {
	const module = new WebAssembly.Module(readFileSync(path));
	instance = new WebAssembly.Instance(module, wasi.getImportObject());
} catch (error) {
	process.stderr.write(`kdlith-wasi: cannot load ${path}: ${error?.message ?? error}\n`);
	process.exit(2);
}
// Node leaves a pipe non-blocking, and the module's write to a full one
// fails where a native build's would wait: a slow reader of a long
// standard error would end the run in a trap.
for (const stream of [process.stdout, process.stderr]) {
	stream._handle?.setBlocking?.(true);
}
try {
	process.exitCode = wasi.start(instance);
} catch (error) {
	process.stderr.write(`kdlith-wasi: the module trapped: ${error?.message ?? error}\n`);
	process.exitCode = 101;
}
