// Diagnostics: the records kdlith reports, which kdlith-wire/1 carries
// as their JSON text.

import { Cursor } from "./bytes.ts";
import { eachItem, ItemKind } from "./wire.ts";

export type Severity = "error" | "warning" | "note";

/** A byte span of a document. */
export interface ByteSpan {
	start: number;
	end: number;
}

/** A secondary place a diagnostic points at. */
export interface Label {
	sourcePath: string | null;
	span: ByteSpan;
	line: number | undefined;
	column: number | undefined;
	message: string;
}

/**
 * One diagnostic record, as kdlith reports it: its registered code and
 * severity, where (the document's path, the byte span, the 1-based line
 * and column), and why.
 */
export interface Diagnostic {
	code: string;
	severity: Severity;
	sourcePath: string | null;
	span: ByteSpan | null;
	line: number | null;
	column: number | null;
	origin: string | null;
	labels: Label[];
	related: string[];
	correction: string;
	message: string | null;
	facts: Record<string, unknown> | undefined;
	/** The message, else the code. */
	text: string;
}

interface RawLabel {
	source_path?: string | null;
	span: ByteSpan;
	line?: number;
	col?: number;
	message?: string;
}

interface RawDiagnostic {
	code: string;
	severity: Severity;
	source_path?: string | null;
	span?: ByteSpan | null;
	line?: number | null;
	col?: number | null;
	origin?: string | null;
	labels?: RawLabel[] | null;
	related?: string[] | null;
	correction?: string;
	message?: string | null;
	facts?: Record<string, unknown>;
}

/** A diagnostic from its JSON text. */
export function diagnosticOf(json: string): Diagnostic {
	const raw = JSON.parse(json) as RawDiagnostic;
	const message = raw.message ?? null;
	return {
		code: raw.code,
		severity: raw.severity,
		sourcePath: raw.source_path ?? null,
		span: raw.span ?? null,
		line: raw.line ?? null,
		column: raw.col ?? null,
		origin: raw.origin ?? null,
		labels: (raw.labels ?? []).map((label) => ({
			sourcePath: label.source_path ?? null,
			span: label.span,
			line: label.line,
			column: label.col,
			message: label.message ?? "",
		})),
		related: raw.related ?? [],
		correction: raw.correction ?? "",
		message,
		facts: raw.facts,
		text: message ?? raw.code,
	};
}

/**
 * The diagnostic as the command line prints it, without a line break at
 * its end: the severity, code and message, its place, a note for each
 * label, and the correction as help.
 */
export function renderDiagnostic(diagnostic: Diagnostic): string {
	const { severity, code, message, sourcePath, line, column, labels, correction } = diagnostic;
	const place = (path: string, line?: number | null, column?: number | null): string =>
		line == null || column == null ? path : `${path}:${line}:${column}`;
	let text = `${severity === "warning" || severity === "note" ? severity : "error"}[${code}]`;
	if (message !== null) text += `: ${message}`;
	if (sourcePath !== null) text += `\n  --> ${place(sourcePath, line, column)}`;
	for (const label of labels) {
		text += `\n  note: ${label.message}`;
		if (label.sourcePath !== null) text += ` (${place(label.sourcePath, label.line, label.column)})`;
	}
	if (correction !== "") text += `\n  help: ${correction}`;
	return text;
}

/** A diagnostic item's payload: its JSON text. */
export function diagnosticAt(u8: Uint8Array, start: number, end: number): Diagnostic {
	const c = new Cursor(u8, start, end);
	return diagnosticOf(c.str());
}

/** The diagnostic items of a batch the core handed out with a failure. */
export function diagnosticsOf(bytes: Uint8Array): Diagnostic[] {
	const out: Diagnostic[] = [];
	try {
		eachItem(bytes, (kind, start, end) => {
			if (kind === ItemKind.Diagnostic) out.push(diagnosticAt(bytes, start, end));
		});
	} catch {
		// What was read before the bytes went wrong is kept.
	}
	return out;
}
