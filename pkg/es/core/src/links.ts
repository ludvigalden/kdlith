// What the link stage made of each reference, and a reading collected
// whole and linked, so a reference a record holds resolves to the
// declaration it names.

import { Cursor } from "./bytes.ts";
import type { Diagnostic } from "./diagnostics.ts";
import type { Item, ItemValue, TypedRecord } from "./typed.ts";
import type { Identity, NodeId, Ref } from "./values.ts";
import { identity, nodeId, reference } from "./wire.ts";

/** How a reference linked. */
export type LinkOutcome = "resolved" | "external" | "unresolved" | "ambiguous" | "unmet-qualifier" | "unknown";

const OUTCOMES: readonly LinkOutcome[] = ["resolved", "external", "unresolved", "ambiguous", "unmet-qualifier"];

/** A qualifier a reference's candidate did not meet. */
export interface UnmetQualifier {
	qualifier: string;
	spelled: string | undefined;
	declared: string | undefined;
}

/** A declaration a reference may name. */
export interface Candidate {
	node: NodeId;
	identity: Identity;
}

/** What the link stage made of one reference. */
export interface Link {
	/** The reference type's position among the definition's reference types. */
	referenceType: number;
	reference: Ref;
	node: string | undefined;
	field: string | undefined;
	key: boolean;
	attempt: string | undefined;
	outcome: LinkOutcome;
	unmet: UnmetQualifier[];
	candidates: Candidate[];
	gated: string[];
	mistyped: string[];
}

/** The link item at bytes `[start, end)`. */
export function linkAt(bytes: Uint8Array, start: number, end: number): Link {
	const c = new Cursor(bytes, start, end);
	const referenceType = c.uvarint();
	const ref = reference(c);
	const node = c.optStr();
	const field = c.optStr();
	const key = c.flag();
	const attempt = c.optStr();
	const code = c.byte();
	const outcome = OUTCOMES[code] ?? "unknown";
	const unmet: UnmetQualifier[] = [];
	if (outcome === "unmet-qualifier") {
		const n = c.count();
		for (let at = 0; at < n; at++) {
			unmet.push({ qualifier: c.str(), spelled: c.optStr(), declared: c.optStr() });
		}
	}
	const candidates: Candidate[] = [];
	const n = c.count();
	for (let at = 0; at < n; at++) candidates.push({ node: nodeId(c), identity: identity(c) });
	const gated = c.strings();
	const mistyped = c.strings();
	return { referenceType, reference: ref, node, field, key, attempt, outcome, unmet, candidates, gated, mistyped };
}

/** Why a reference does not resolve to a declaration. */
export type LinkFailure = "not-linked-here" | "external" | "not-of-type" | "outcome";

/**
 * A reference that did not resolve: the reading made no link for it, it
 * linked as external, its declaration is not of the type asked for, or
 * its link's outcome is not one declaration (with the namespaces that
 * hid a match).
 */
export class LinkError extends Error {
	override name = "LinkError";
	readonly reason: LinkFailure;
	readonly outcome: LinkOutcome | undefined;
	readonly gated: readonly string[];

	constructor(reason: LinkFailure, outcome?: LinkOutcome, gated: readonly string[] = []) {
		super(
			reason === "not-linked-here"
				? "kdlith: the reading made no link for the reference"
				: reason === "external"
					? "kdlith: the reference resolved external"
					: reason === "not-of-type"
						? "kdlith: the declaration is not of the type asked for"
						: `kdlith: the reference is ${outcome}`,
		);
		this.reason = reason;
		this.outcome = outcome;
		this.gated = gated;
	}
}

function siteKey(ref: Ref): string {
	const site = ref.site;
	return `${site.source}:${site.start.offset}:${site.start.line}:${site.start.column}:${site.end.offset}:${site.end.line}:${site.end.column}`;
}

function sameRef(a: Ref, b: Ref): boolean {
	if (a.domain !== b.domain || a.name.length !== b.name.length || a.qualifiers.length !== b.qualifiers.length) {
		return false;
	}
	for (let at = 0; at < a.name.length; at++) if (a.name[at] !== b.name[at]) return false;
	for (let at = 0; at < a.qualifiers.length; at++) {
		const x = a.qualifiers[at]!;
		const y = b.qualifiers[at]!;
		if (x.name !== y.name || x.value !== y.value) return false;
	}
	return true;
}

/**
 * A typed reading collected whole and linked: its items in stream order,
 * and the link each of its references made.
 */
export class Reading<I extends ItemValue> {
	/** Its items in stream order; the links are kept apart, in {@link links}. */
	readonly items: Item<I>[] = [];
	/** Each document's path, by its source. */
	readonly documents = new Map<number, string>();
	/** Its diagnostics, in stream order. */
	readonly diagnostics: Diagnostic[] = [];
	/** Whether an error diagnostic was among the items. */
	failed = false;
	/** Every link the reading made, in the order made. */
	readonly links: Link[] = [];
	private readonly sites = new Map<string, Link[]>();
	private readonly declarations = new Map<string, TypedRecord<I>>();

	/** @internal */
	add(item: Item<I>): void {
		switch (item.kind) {
			case "document":
				this.documents.set(item.source, item.path);
				break;
			case "diagnostic":
				this.diagnostics.push(item.diagnostic);
				break;
			case "link": {
				this.links.push(item.link);
				const key = siteKey(item.link.reference);
				const known = this.sites.get(key);
				if (known === undefined) this.sites.set(key, [item.link]);
				else known.push(item.link);
				return;
			}
			case "record":
				// Any item may be a target: one that holds nested nodes'
				// identities is what their references resolve to.
				this.declarations.set(`${item.record.node.source}/${item.record.node.index}`, item.record);
				break;
		}
		this.items.push(item);
	}

	/** Every record and declaration, in stream order. */
	records(): TypedRecord<I>[] {
		const out: TypedRecord<I>[] = [];
		for (const item of this.items) if (item.kind === "record") out.push(item.record);
		return out;
	}

	/** The link the reading made for `ref`: found by the site it was bound at and what it names. */
	linkOf(ref: Ref): Link | undefined {
		for (const link of this.sites.get(siteKey(ref)) ?? []) {
			if (sameRef(link.reference, ref)) return link;
		}
		return undefined;
	}

	/** The declaration `ref` resolved to; throws a {@link LinkError} when it resolved to none. */
	resolve(ref: Ref): TypedRecord<I> {
		const link = this.linkOf(ref);
		if (link === undefined) throw new LinkError("not-linked-here");
		if (link.outcome === "external") throw new LinkError("external");
		if (link.outcome !== "resolved" || link.candidates.length !== 1) {
			throw new LinkError("outcome", link.outcome, link.gated);
		}
		const node = link.candidates[0]!.node;
		const record = this.declarations.get(`${node.source}/${node.index}`);
		if (record === undefined) throw new LinkError("not-of-type");
		return record;
	}

	/** The value of the declaration `ref` resolved to, read as the type `typeName`. */
	resolveAs<T extends I["typeName"]>(ref: Ref, typeName: T): Extract<I, { typeName: T }>["value"] {
		const record = this.resolve(ref);
		if (record.error !== undefined) throw record.error;
		if (record.typeName !== typeName) throw new LinkError("not-of-type");
		return record.value as Extract<I, { typeName: T }>["value"];
	}
}
