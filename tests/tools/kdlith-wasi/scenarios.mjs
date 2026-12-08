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
// Beside that case, each directory under `cases/` is one more run over
// the scenario's inputs, with its own `args` and goldens, and optionally
// a `stdin` file the run gets on standard input and a `preopen` file
// holding `/`, which preopens the host's root instead of `.` (the
// process stands in the scenario directory, handed to the module as
// `PWD`, as a launcher does). `{scenario}` in `args` and goldens is the
// scenario's absolute path, so a run over absolute arguments has goldens
// that do not depend on where the checkout is.
// Output is libtest's JSON events, one test named `wasi/smoke` for the
// scenario and `wasi/smoke/<case>` for each case, which relmap's
// `rust.libtest-json` parser reads.
import { closeSync, existsSync, mkdtempSync, openSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { WASI } from "node:wasi";

const [wasm, scenarioArg] = process.argv.slice(2);
if (wasm === undefined || scenarioArg === undefined) {
	process.stderr.write("usage: smoke.mjs <kdlith-wasi.wasm> <scenario-dir>\n");
	process.exit(2);
}
const event = (name, fields) => process.stdout.write(`${JSON.stringify({ type: "test", name, ...fields })}\n`);

// One run of the module: the case directory holds `args` and the
// goldens, and the scenario directory the inputs. The problems found,
// each a message; none is a pass.
function run(scenario, dir) {
	const fill = (text) => text.replaceAll("{scenario}", scenario);
	const args = fill(readFileSync(join(dir, "args"), "utf8"))
		.split("\n")
		.filter((line) => line !== "");
	const root = existsSync(join(dir, "preopen"));
	const input = existsSync(join(dir, "stdin")) ? join(dir, "stdin") : undefined;

	const scratch = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), "kdlith-wasi-"));
	const outPath = join(scratch, "stdout");
	const errPath = join(scratch, "stderr");
	const outFd = openSync(outPath, "w");
	const errFd = openSync(errPath, "w");
	// Without a `stdin` file the run's standard input is empty, never
	// the harness's own.
	const inFd = openSync(input ?? "/dev/null", "r");

	process.chdir(scenario);
	const wasi = new WASI({
		version: "preview1",
		args: ["kdlith", ...args],
		env: { ...process.env, PWD: scenario },
		preopens: root ? { "/": "/" } : { ".": scenario },
		stdin: inFd,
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
	closeSync(inFd);
	closeSync(outFd);
	closeSync(errFd);

	// The streams are compared as bytes, never as decoded text.
	const got = {
		stdout: readFileSync(outPath),
		stderr: readFileSync(errPath),
		exit: Buffer.from(String(code)),
	};
	rmSync(scratch, { recursive: true, force: true });

	const problems = [];
	for (const stream of ["stdout", "stderr", "exit"]) {
		const want = Buffer.from(fill(readFileSync(join(dir, `golden.${stream}`), "utf8")));
		if (!got[stream].equals(want)) {
			problems.push(
				`${stream} differs from the native golden\n--- want\n${want}\n--- got\n${got[stream]}\n`,
			);
		}
	}
	return problems;
}

// The scenario's own run, then each case's, every one a test of its own.
function suite() {
	const scenario = resolve(scenarioArg);
	const cases = join(scenario, "cases");
	const found = existsSync(cases)
		? readdirSync(cases, { withFileTypes: true })
				.filter((entry) => entry.isDirectory())
				.map((entry) => entry.name)
				.sort()
		: [];
	return [
		["wasi/smoke", scenario],
		...found.map((name) => [`wasi/smoke/${name}`, join(cases, name)]),
	].map(([name, dir]) => ({ name, dir, scenario }));
}

let failed = false;
for (const { name, dir, scenario } of suite()) {
	event(name, { event: "started" });
	let problems;
	try {
		problems = run(scenario, dir);
	} catch (error) {
		// A missing golden or args file, or anything else the comparison
		// could not do, fails the test rather than end without a verdict.
		problems = [`the smoke run failed: ${error?.stack ?? error}`];
	}
	if (problems.length > 0) {
		failed = true;
		event(name, { event: "failed", stdout: problems.join("\n") });
	} else {
		event(name, { event: "ok" });
	}
}
process.exit(failed ? 1 : 0);
