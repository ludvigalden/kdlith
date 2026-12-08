#!/usr/bin/env node
// Test tool: runs kdlith's WASI build over the smoke scenario under
// Node's WASI and compares its stdout, stderr and exit code with the
// goldens the native build made:
//   smoke.mjs <kdlith-wasi.wasm> <scenario-dir>
// The scenario directory holds the inputs, `args` (one argument per
// line) and `golden.stdout`, `golden.stderr`, `golden.exit`. Refresh the
// goldens from the native binary, never from the WASI one:
//   cd <scenario-dir> && kdlith $(cat args) >golden.stdout 2>golden.stderr; \
//   printf %s $? >golden.exit
// The scenario directory is the module's one preopen, named `.`, so
// the relative paths of `args` resolve in it as they do natively.
// Output is libtest's JSON events, one test named `wasi/smoke`, which
// relmap's `rust.libtest-json` parser reads.
import { closeSync, mkdtempSync, openSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { WASI } from "node:wasi";

const [wasm, scenarioArg] = process.argv.slice(2);
if (wasm === undefined || scenarioArg === undefined) {
	process.stderr.write("usage: smoke.mjs <kdlith-wasi.wasm> <scenario-dir>\n");
	process.exit(2);
}
const scenario = resolve(scenarioArg);
const args = readFileSync(join(scenario, "args"), "utf8").split("\n").filter((line) => line !== "");

const scratch = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), "kdlith-wasi-"));
const outPath = join(scratch, "stdout");
const errPath = join(scratch, "stderr");
const outFd = openSync(outPath, "w");
const errFd = openSync(errPath, "w");

process.chdir(scenario);
const wasi = new WASI({
	version: "preview1",
	args: ["kdlith", ...args],
	env: { ...process.env, PWD: scenario },
	preopens: { ".": scenario },
	stdout: outFd,
	stderr: errFd,
	returnOnExit: true,
});
let code;
try {
	const module = new WebAssembly.Module(readFileSync(wasm));
	const instance = new WebAssembly.Instance(module, wasi.getImportObject());
	code = wasi.start(instance);
} catch (error) {
	// A trap (a Rust panic aborts as `unreachable`) ends the run: the
	// streams so far are the evidence.
	code = `trap: ${error?.message ?? error}`;
}
closeSync(outFd);
closeSync(errFd);

const got = {
	stdout: readFileSync(outPath, "utf8"),
	stderr: readFileSync(errPath, "utf8"),
	exit: String(code),
};
rmSync(scratch, { recursive: true, force: true });

const name = "wasi/smoke";
const problems = [];
for (const stream of ["stdout", "stderr", "exit"]) {
	const want = readFileSync(join(scenario, `golden.${stream}`), "utf8");
	if (got[stream] !== want) {
		problems.push(
			`${stream} differs from the native golden\n--- want\n${want}\n--- got\n${got[stream]}\n`,
		);
	}
}
const event = (fields) => process.stdout.write(`${JSON.stringify({ type: "test", name, ...fields })}\n`);
event({ event: "started" });
if (problems.length > 0) {
	event({ event: "failed", stdout: problems.join("\n") });
	process.exit(1);
}
event({ event: "ok" });
