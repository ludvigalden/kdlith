#!/usr/bin/env node
// Test tool: runs the scenarios only the WASI lane runs, under Node's
// WASI, and compares each run's stdout, stderr and exit code, and the
// files it leaves, with goldens the native build made:
//   scenarios.mjs <kdlith-wasi.wasm> <wasi-suite-dir>
// Each directory of the suite is a scenario: its inputs, and `cases/`,
// one directory per run. A run's directory holds
//   args            one argument per line; `{scenario}` is the absolute
//                   path of the run's copy of the scenario, so a run
//                   over absolute arguments has goldens that do not
//                   depend on where the checkout is
//   golden.stdout, golden.stderr, golden.exit
//                   what the native build prints and exits with, as
//                   bytes; refresh them from the native binary, never
//                   from the WASI one:
//                     cd <scenario-dir> && kdlith $(cat args) \
//                       >golden.stdout 2>golden.stderr; printf %s $? >golden.exit
// and optionally
//   stdin           the bytes the run gets on standard input (without
//                   one, standard input is empty, never the harness's)
//   stdin.gen       a byte count: standard input is that many bytes of
//                   comment lines (generated, so no large file is
//                   committed); the native recipe is
//                     yes "//$(printf 'a%.0s' $(seq 1021))" | head -c N
//   files.gen       lines `<path> <bytes>`: files of that many bytes of
//                   the same comment lines, made in the run's copy
//                   `{sha256}` in a golden stands for a source digest that
//                   hashes the path of an absolute argument, which is the
//                   run's copy: every `sha256:<hex>` of that stream is
//                   then read as `sha256:{sha256}` before the comparison
//   absent          lines `<path>`: paths the run must not leave
//   links           lines `<path> <target>`: symbolic links planted in
//                   the run's copy; each must still be a link to the
//                   same target afterwards
//   expect/         files the run must leave, compared byte for byte
//                   with the same path in the run's copy
//   preopen         `.` (the default: the run's copy, named `.`), `/`
//                   (the host's root; the copy is handed over as `PWD`),
//                   or `none` (no directory at all)
// The scenario directory itself is a run too when it holds `args`. The
// run happens in a copy of the scenario directory, so a run may write.
// Output is libtest's JSON events, a test named `wasi/<scenario>` for
// a scenario's own run and `wasi/<scenario>/<case>` for each case, which
// relmap's `rust.libtest-json` parser reads.
import {
	closeSync,
	cpSync,
	existsSync,
	lstatSync,
	mkdirSync,
	mkdtempSync,
	openSync,
	readFileSync,
	readdirSync,
	readlinkSync,
	rmSync,
	symlinkSync,
	writeSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { WASI } from "node:wasi";

const [wasm, suiteArg] = process.argv.slice(2);
if (wasm === undefined || suiteArg === undefined) {
	process.stderr.write("usage: scenarios.mjs <kdlith-wasi.wasm> <wasi-suite-dir>\n");
	process.exit(2);
}
const event = (name, fields) => process.stdout.write(`${JSON.stringify({ type: "test", name, ...fields })}\n`);

// The comment lines a generated input is made of: 1024 bytes a line.
const LINE = Buffer.from(`//${"a".repeat(1021)}\n`);
function generated(size) {
	const out = Buffer.alloc(size);
	for (let at = 0; at < size; at += LINE.length) {
		LINE.copy(out, at, 0, Math.min(LINE.length, size - at));
	}
	return out;
}

const lines = (path) =>
	readFileSync(path, "utf8")
		.split("\n")
		.filter((line) => line !== "");

// Write all of `bytes` to the descriptor, however large.
function writeAll(fd, bytes) {
	for (let at = 0; at < bytes.length; ) {
		at += writeSync(fd, bytes, at);
	}
}

// One run of the module: `dir` holds `args` and the goldens, `scenario`
// the inputs. The problems found, each a message; none is a pass.
function run(scenario, dir) {
	const scratch = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), "kdlith-wasi-"));
	try {
		return runIn(scratch, scenario, dir);
	} finally {
		rmSync(scratch, { recursive: true, force: true });
	}
}

function runIn(scratch, scenario, dir) {
	// The run's copy of the scenario, without its cases.
	const copy = join(scratch, "scenario");
	cpSync(scenario, copy, {
		recursive: true,
		filter: (source) => source !== join(scenario, "cases"),
	});
	const fill = (text) => text.replaceAll("{scenario}", copy);
	const args = lines(join(dir, "args")).map(fill);
	const preopen = existsSync(join(dir, "preopen")) ? readFileSync(join(dir, "preopen"), "utf8").trim() : ".";
	const input = existsSync(join(dir, "stdin")) ? join(dir, "stdin") : undefined;

	for (const line of existsSync(join(dir, "files.gen")) ? lines(join(dir, "files.gen")) : []) {
		const [path, size] = line.split(" ");
		const file = join(copy, path);
		mkdirSync(dirname(file), { recursive: true });
		const fd = openSync(file, "w");
		writeAll(fd, generated(Number(size)));
		closeSync(fd);
	}
	const links = existsSync(join(dir, "links"))
		? lines(join(dir, "links")).map((line) => line.split(" "))
		: [];
	for (const [path, target] of links) {
		mkdirSync(dirname(join(copy, path)), { recursive: true });
		symlinkSync(target, join(copy, path));
	}

	const outPath = join(scratch, "stdout");
	const errPath = join(scratch, "stderr");
	const outFd = openSync(outPath, "w");
	const errFd = openSync(errPath, "w");
	// Standard input is a file of the run's own, never the harness's.
	const inPath = join(scratch, "stdin");
	const inFd = openSync(inPath, "w+");
	if (input !== undefined) {
		writeAll(inFd, readFileSync(input));
	} else if (existsSync(join(dir, "stdin.gen"))) {
		writeAll(inFd, generated(Number(readFileSync(join(dir, "stdin.gen"), "utf8"))));
	}
	closeSync(inFd);
	const stdinFd = openSync(inPath, "r");

	process.chdir(copy);
	const preopens = { "/": { "/": "/" }, ".": { ".": copy }, none: {} }[preopen];
	if (preopens === undefined) {
		throw new Error(`preopen is "${preopen}": it is ".", "/" or "none"`);
	}
	const wasi = new WASI({
		version: "preview1",
		args: ["kdlith", ...args],
		env: { ...process.env, PWD: copy },
		preopens,
		stdin: stdinFd,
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
	closeSync(stdinFd);
	closeSync(outFd);
	closeSync(errFd);

	// The streams are compared as bytes, never as decoded text.
	const got = {
		stdout: readFileSync(outPath),
		stderr: readFileSync(errPath),
		exit: Buffer.from(String(code)),
	};
	const problems = [];
	const show = (bytes) => (bytes.length > 2000 ? `${bytes.subarray(0, 2000)}... (${bytes.length} bytes)` : bytes);
	for (const stream of ["stdout", "stderr", "exit"]) {
		const want = Buffer.from(fill(readFileSync(join(dir, `golden.${stream}`), "utf8")));
		const compared = want.includes("{sha256}") ? digestless(got[stream]) : got[stream];
		if (!compared.equals(want)) {
			problems.push(
				`${stream} differs from the native golden\n--- want\n${show(want)}\n--- got\n${show(compared)}\n`,
			);
		}
	}
	const expected = join(dir, "expect");
	for (const file of existsSync(expected) ? walk(expected) : []) {
		const left = join(copy, file);
		if (!existsSync(left)) {
			problems.push(`${file} is missing from the run's files`);
		} else if (!readFileSync(left).equals(readFileSync(join(expected, file)))) {
			problems.push(
				`${file} differs from its golden\n--- want\n${readFileSync(join(expected, file))}\n--- got\n${readFileSync(left)}\n`,
			);
		}
	}
	for (const path of existsSync(join(dir, "absent")) ? lines(join(dir, "absent")) : []) {
		if (existsSync(join(copy, path))) {
			problems.push(`${path} is left by the run`);
		}
	}
	for (const [path, target] of links) {
		const link = join(copy, path);
		if (!existsSync(link) || !lstatSync(link).isSymbolicLink() || readlinkSync(link) !== target) {
			problems.push(`${path} is no longer a link to ${target}`);
		}
	}
	return problems;
}

// The bytes with each `sha256:<hex>` read as `sha256:{sha256}`.
const digestless = (bytes) =>
	Buffer.from(bytes.toString("latin1").replace(/sha256:[0-9a-f]{64}/g, "sha256:{sha256}"), "latin1");

// The regular files under `root`, as paths relative to it.
function walk(root, at = "") {
	return readdirSync(join(root, at), { withFileTypes: true }).flatMap((entry) =>
		entry.isDirectory() ? walk(root, join(at, entry.name)) : [join(at, entry.name)],
	);
}

// Every scenario's own run, then each of its cases, every one a test of
// its own.
function suite() {
	const root = resolve(suiteArg);
	const directories = (dir) =>
		readdirSync(dir, { withFileTypes: true })
			.filter((entry) => entry.isDirectory())
			.map((entry) => entry.name)
			.sort();
	return directories(root).flatMap((name) => {
		const scenario = join(root, name);
		const cases = join(scenario, "cases");
		return [
			...(existsSync(join(scenario, "args")) ? [{ name: `wasi/${name}`, dir: scenario, scenario }] : []),
			...(existsSync(cases) ? directories(cases) : []).map((id) => ({
				name: `wasi/${name}/${id}`,
				dir: join(cases, id),
				scenario,
			})),
		];
	});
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
		problems = [`the run failed: ${error?.stack ?? error}`];
	}
	if (problems.length > 0) {
		failed = true;
		event(name, { event: "failed", stdout: problems.join("\n") });
	} else {
		event(name, { event: "ok" });
	}
}
process.exit(failed ? 1 : 0);
