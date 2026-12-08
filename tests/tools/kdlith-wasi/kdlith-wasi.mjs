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
const module = new WebAssembly.Module(readFileSync(path));
const instance = new WebAssembly.Instance(module, wasi.getImportObject());
process.exitCode = wasi.start(instance);
