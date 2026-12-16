// The TypeScript lane: the scenarios under <suite>/ts, each read through
// a TypeScript module kdlith generated (committed under gen/, kept
// current by the fixture suite's `gen schema --lang ts --check`
// scenarios), the runtime package @kdlith/core (pkg/es/core) and the
// core built as WebAssembly (kdlith-core.wasm), as a JavaScript host
// reads with them.
//
//	node main.ts --ts-suite DIR --ts-kdlith KDLITH --ts-core WASM [--format json|pretty] [--exact] [FILTER]
//
// The results are a libtest event stream, one test a scenario, named by
// its directory under the suite. The scenarios run one after another in
// this process, each in the directory it names.

import * as k from "../../../pkg/es/core/src/index.ts";
import { runScenario } from "./cases.ts";
import { fs, process } from "./node.ts";

/** What the lane was asked to run. */
export interface Lane {
	suite: string;
	kdlith: string;
	corePath: string;
	module: WebAssembly.Module;
	cores: Map<string, k.Core>;
}

interface Args {
	suite: string;
	kdlith: string;
	core: string;
	json: boolean;
	filter: string;
	exact: boolean;
}

function parse(argv: readonly string[]): Args {
	const args: Args = { suite: "", kdlith: "", core: "", json: false, filter: "", exact: false };
	for (let i = 0; i < argv.length; i++) {
		const flag = argv[i]!;
		const value = (): string => {
			const next = argv[++i];
			if (next === undefined) throw new Error(`${flag} needs a value`);
			return next;
		};
		switch (flag) {
			case "--ts-suite":
				args.suite = value();
				break;
			case "--ts-kdlith":
				args.kdlith = value();
				break;
			case "--ts-core":
				args.core = value();
				break;
			case "--format":
				args.json = value() === "json";
				break;
			case "-Z":
				value();
				break;
			case "--exact":
				args.exact = true;
				break;
			default:
				if (flag.startsWith("-")) throw new Error(`unknown flag ${flag}`);
				args.filter = flag;
		}
	}
	if (args.suite === "" || args.kdlith === "" || args.core === "") {
		throw new Error("usage: main.ts --ts-suite DIR --ts-kdlith KDLITH --ts-core WASM [--format json] [FILTER]");
	}
	return args;
}

function absolute(path: string): string {
	return path.startsWith("/") ? path : `${process.cwd()}/${path}`;
}

function emit(text: string): void {
	process.stdout.write(text);
}

async function main(): Promise<number> {
	let args: Args;
	try {
		args = parse(process.argv.slice(2));
	} catch (error) {
		process.stderr.write(`kdlith-ts: ${(error as Error).message}\n`);
		return 2;
	}
	const suite = absolute(args.suite);
	const corePath = absolute(args.core);
	const kdlith = args.kdlith.includes("/") ? absolute(args.kdlith) : args.kdlith;
	const tsDir = `${suite}/ts`;
	const names = fs
		.readdirSync(tsDir, { withFileTypes: true })
		.filter((entry) => entry.isDirectory() && fs.existsSync(`${tsDir}/${entry.name}/ts.json`))
		.map((entry) => `ts/${entry.name}`)
		.sort();
	if (names.length === 0) {
		process.stderr.write(`kdlith-ts: no scenarios under ${tsDir}\n`);
		return 2;
	}
	const selected = names.filter(
		(name) => args.filter === "" || (args.exact ? name === args.filter : name.includes(args.filter)),
	);
	const filtered = names.length - selected.length;
	const bytes = fs.readFileSync(corePath);
	process.stderr.write(`kdlith-core.wasm: ${corePath} (${bytes.length} bytes)\n`);
	const lane: Lane = { suite, kdlith, corePath, module: new WebAssembly.Module(bytes), cores: new Map() };
	const start = process.hrtime.bigint();
	if (args.json) emit(`{ "type": "suite", "event": "started", "test_count": ${selected.length} }\n`);
	else emit(`\nrunning ${selected.length} tests\n`);
	let passed = 0;
	let failed = 0;
	const home = process.cwd();
	for (const name of selected) {
		if (args.json) emit(`{ "type": "test", "event": "started", "name": ${JSON.stringify(name)} }\n`);
		let failure: string | undefined;
		try {
			await runScenario(lane, name);
		} catch (error) {
			failure = error instanceof Error ? (error.stack ?? error.message) : String(error);
			if (error instanceof Error && !(error instanceof k.KdlithError) && error.name === "Error") {
				failure = error.message;
			}
		} finally {
			process.chdir(home);
		}
		if (failure === undefined) {
			passed++;
			if (args.json) emit(`{ "type": "test", "name": ${JSON.stringify(name)}, "event": "ok" }\n`);
			else emit(`test ${name} ... ok\n`);
			continue;
		}
		failed++;
		if (args.json) {
			emit(
				`{ "type": "test", "name": ${JSON.stringify(name)}, "event": "failed", "stdout": ${JSON.stringify(`Error: "${failure}"\n`)} }\n`,
			);
		} else {
			emit(`test ${name} ... FAILED\n${failure}\n`);
		}
	}
	const seconds = Number(process.hrtime.bigint() - start) / 1e9;
	const event = failed > 0 ? "failed" : "ok";
	if (args.json) {
		emit(
			`{ "type": "suite", "event": "${event}", "passed": ${passed}, "failed": ${failed}, "ignored": 0, "measured": 0, "filtered_out": ${filtered}, "exec_time": ${seconds} }\n`,
		);
	} else {
		emit(
			`\ntest result: ${event}. ${passed} passed; ${failed} failed; 0 ignored; 0 measured; ${filtered} filtered out; finished in ${seconds.toFixed(2)}s\n\n`,
		);
	}
	return failed > 0 ? 1 : 0;
}

process.exitCode = await main();
