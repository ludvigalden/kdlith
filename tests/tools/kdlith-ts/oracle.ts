// The CLI as the oracle of a reading's sites and links: `kdlith inspect
// wire`, the Rust decoding of the batches `vet data --format wire`
// writes for the same documents.

import type * as k from "../../../pkg/es/core/src/index.ts";
import type { Run } from "./cases.ts";
import { childProcess } from "./node.ts";

interface CliItem {
	item: string;
	data: unknown;
}

interface CliSite {
	path: string;
	source: number;
	span: [number, number];
	line: number;
	column: number;
}

interface CliLink {
	reference: { domain: string; written: string };
	outcome: string;
	candidates: { node: { source: number; index: number } }[];
}

const decoder = new TextDecoder();

/** Read the scenario's entries with the kdlith under test, the batches carrying `include`, and decode them with it. */
function cli(run: Run, include: string): CliItem[] {
	if (run.s.schema === undefined) throw new Error("the scenario names no schema for the CLI");
	const schema = `${run.lane.suite}/${run.s.schema}`;
	const common: string[] = [];
	for (const spec of run.s.sources ?? []) {
		const at = spec.indexOf("=");
		common.push("--source", `${spec.slice(0, at)}=${run.lane.suite}/${spec.slice(at + 1)}`);
	}
	for (const handler of run.s.handlers ?? []) common.push("--handler", handler);
	const vet = childProcess.spawnSync(
		run.lane.kdlith,
		["vet", "data", "--schema", schema, "--format", "wire", "--include", include, ...common, ...run.entries],
		{ maxBuffer: 1 << 28 },
	);
	// A reading with error diagnostics exits 1 and still writes its batches.
	if (vet.error !== undefined || (vet.status !== 0 && vet.stdout.length === 0)) {
		throw new Error(`kdlith vet data: ${vet.error?.message ?? `exit ${vet.status}`}: ${decoder.decode(vet.stderr)}`);
	}
	const inspect = childProcess.spawnSync(run.lane.kdlith, ["inspect", "wire", "--schema", schema, ...common], {
		input: vet.stdout,
		maxBuffer: 1 << 28,
	});
	if (inspect.error !== undefined || inspect.status !== 0) {
		throw new Error(
			`kdlith inspect wire: ${inspect.error?.message ?? `exit ${inspect.status}`}: ${decoder.decode(inspect.stderr)}`,
		);
	}
	return decoder
		.decode(inspect.stdout)
		.split("\n")
		.filter((text) => text !== "")
		.map((text) => JSON.parse(text) as CliItem);
}

/** Require every record's sites, in order, to be the ones the CLI decodes for it. */
export function judgeSites(run: Run, sites: readonly (readonly k.Site[])[]): void {
	const want: CliSite[][] = [];
	for (const item of cli(run, run.s["value-sites"] ? "value-sites" : "sites")) {
		if (item.item !== "record" && item.item !== "declaration") continue;
		want.push((item.data as { sites: CliSite[] }).sites);
	}
	if (want.length !== sites.length) {
		throw new Error(`the CLI reads ${want.length} records, the TypeScript reader ${sites.length}`);
	}
	let total = 0;
	for (let i = 0; i < want.length; i++) {
		const w = want[i]!;
		const g = sites[i]!;
		if (w.length !== g.length) {
			throw new Error(
				`record ${i}: the CLI has ${w.length} sites, the TypeScript reader ${g.length}: ${JSON.stringify(g)}`,
			);
		}
		for (let j = 0; j < w.length; j++) {
			const site = g[j]!;
			const got: CliSite = {
				path: site.path,
				source: site.source,
				span: [site.start.offset, site.end.offset],
				line: site.start.line,
				column: site.start.column,
			};
			if (JSON.stringify(got) !== JSON.stringify(w[j])) {
				throw new Error(
					`record ${i} site ${j}: the CLI has ${JSON.stringify(w[j])}, the TypeScript reader ${JSON.stringify(got)}`,
				);
			}
			total++;
		}
	}
	if (total === 0) throw new Error("no record has a site");
}

/** Require the reading's links to be the CLI's, in order: each reference, its outcome and the nodes it resolves to. */
export function judgeLinks(run: Run, links: readonly k.Link[]): void {
	const want: string[] = [];
	for (const item of cli(run, "links")) {
		if (item.item !== "link") continue;
		const link = item.data as CliLink;
		let text = `${link.reference.domain}:${link.reference.written} ${link.outcome}`;
		for (const candidate of link.candidates) text += ` ${candidate.node.source}/${candidate.node.index}`;
		want.push(text);
	}
	const got = links.map((link) => {
		let text = `${link.reference.domain}:${link.reference.written} ${link.outcome}`;
		for (const candidate of link.candidates) text += ` ${candidate.node.source}/${candidate.node.index}`;
		return text;
	});
	if (want.length === 0) throw new Error("the CLI reads no link");
	if (want.join("\n") !== got.join("\n")) {
		throw new Error(`links differ from the CLI's\n  cli ${JSON.stringify(want)}\n  ts  ${JSON.stringify(got)}`);
	}
}
