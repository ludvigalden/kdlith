// The TypeScript modules kdlith generated under gen/ (kept current by the
// fixture suite's codegen/gen-ts-lane-current), by name: the scenarios
// name the module they read through.

import type * as k from "../../../pkg/es/core/src/index.ts";
import * as bind from "./gen/bind/index.ts";
import * as catalog from "./gen/catalog/index.ts";
import * as constructs from "./gen/constructs/index.ts";
import * as entries from "./gen/entries/index.ts";
import * as expressions from "./gen/expressions/index.ts";
import * as handler from "./gen/handler/index.ts";
import * as host from "./gen/host/index.ts";
import * as hoststale from "./gen/hoststale/index.ts";
import * as jobs from "./gen/jobs/index.ts";
import * as notes from "./gen/notes/index.ts";
import * as probe from "./gen/probe/index.ts";
import * as probes from "./gen/probes/index.ts";
import * as secrets from "./gen/secrets/index.ts";
import * as shelfasset from "./gen/shelfasset/index.ts";
import * as vault from "./gen/vault/index.ts";

/** What the lane uses of a generated module. */
export interface Module {
	digest: bigint;
	source(): k.SchemaSource;
	open(core: k.Core): k.Schema;
	reader(schema: k.Schema): k.TypedReader<k.ItemValue>;
}

interface Generated<I extends k.ItemValue> {
	SCHEMA_DIGEST: bigint;
	schemaSource(): k.SchemaSource;
	openSchema(core: k.Core): k.Schema;
	newReader(schema: k.Schema): k.TypedReader<I>;
}

function entry<I extends k.ItemValue>(generated: Generated<I>): Module {
	return {
		digest: generated.SCHEMA_DIGEST,
		source: generated.schemaSource,
		open: generated.openSchema,
		reader: (schema) => generated.newReader(schema) as unknown as k.TypedReader<k.ItemValue>,
	};
}

export const modules: Readonly<Record<string, Module>> = {
	bind: entry(bind),
	catalog: entry(catalog),
	constructs: entry(constructs),
	entries: entry(entries),
	expressions: entry(expressions),
	handler: entry(handler),
	host: entry(host),
	hoststale: entry(hoststale),
	jobs: entry(jobs),
	notes: entry(notes),
	probe: entry(probe),
	probes: entry(probes),
	secrets: entry(secrets),
	shelfasset: entry(shelfasset),
	vault: entry(vault),
};
