// @kdlith/core: the kdlith reading core as WebAssembly, and the runtime
// a generated TypeScript reader reads through (52_ts_package_contract.md).

export { Cursor, Malformed, textOf, utf8Of, Writer } from "./bytes.ts";
export {
	ABI_VERSION,
	type AsyncForm,
	type BatchSink,
	Core,
	type CoreOptions,
	type CoreSource,
	type Document,
	type Entry,
	HAS_JSPI,
	type NamedSource,
	type Place,
	type ReadOptions,
	type ReadResult,
	Schema,
	type SchemaSource,
} from "./core.ts";
export { Decoder, Entries, Fields, List, Mismatch, parseInteger, type UnionVariant } from "./decode.ts";
export {
	type ByteSpan,
	type Diagnostic,
	diagnosticAt,
	diagnosticOf,
	diagnosticsOf,
	type Label,
	renderDiagnostic,
	type Severity,
} from "./diagnostics.ts";
export { digestMismatch, hex, KdlithError, Status, statusName, statusOf } from "./errors.ts";
export {
	AnswerStatus,
	type AnyValue,
	cleanPath,
	clearNamespace,
	type DirEntry,
	type Effect,
	type EntryKind,
	type FileSystem,
	type HandlerFn,
	type HandlerRequest,
	type Host,
	type HostValue,
	KdlNumber,
	type Maybe,
	memoryFileSystem,
	type Provider,
	Request,
	removeSlot,
	type Sensitivity,
	type Stat,
	setSlot,
	type ValueFn,
	type ValueRequest,
} from "./host.ts";
export { type Field, Layout, type NodeEntry, Scalar, type Shape, type TypeEntry, type Variant } from "./layout.ts";
export {
	type Candidate,
	type Link,
	LinkError,
	type LinkFailure,
	type LinkOutcome,
	Reading,
	type UnmetQualifier,
} from "./links.ts";
export {
	type Each,
	type Handler,
	type Item,
	type ItemValue,
	MismatchError,
	type Processor,
	type RecordHead,
	type Role,
	type Site,
	siteOf,
	TypedReader,
	type TypedRecord,
} from "./typed.ts";
export {
	type Asset,
	compareRef,
	compareText,
	type Decimal,
	type Identity,
	type Location,
	type NodeId,
	Payload,
	type Position,
	type Qualifier,
	RawKDL,
	type RawSchema,
	Ref,
	Secret,
	type SourceSpan,
	type Span,
	sortedMap,
	stringify,
	type ValueExpr,
} from "./values.ts";
export { BatchFlag, ItemKind, Tag } from "./wire.ts";
