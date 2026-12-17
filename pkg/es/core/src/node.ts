// @kdlith/core/node: the core loaded from a file, and the operating
// system's files answered synchronously through node:fs.
//
// node:fs is taken from process.getBuiltinModule (Node 22.3 and later)
// rather than imported, so the package needs no Node type definitions
// and a bundle for a browser that never calls this module carries no
// import of it. The interfaces below are the part of node:fs it uses.

import { Core, type CoreOptions } from "./core.ts";
import { KdlithError, Status } from "./errors.ts";
import type { DirEntry, FileSystem } from "./host.ts";

interface NodeStats {
	isFile(): boolean;
	isDirectory(): boolean;
	size: number;
}

interface NodeDirent {
	name: string;
	isFile(): boolean;
	isDirectory(): boolean;
	isSymbolicLink(): boolean;
}

interface NodeFs {
	readFileSync(path: string): Uint8Array<ArrayBuffer>;
	readdirSync(path: string, options: { withFileTypes: true }): NodeDirent[];
	realpathSync(path: string): string;
	statSync(path: string): NodeStats;
}

interface NodeProcess {
	env: Record<string, string | undefined>;
	cwd(): string;
	getBuiltinModule?(id: string): unknown;
}

function nodeProcess(): NodeProcess {
	const process = (globalThis as { process?: NodeProcess }).process;
	if (process?.getBuiltinModule === undefined) {
		throw new KdlithError(Status.Load, "@kdlith/core/node needs Node.js 22.3 or later (process.getBuiltinModule)");
	}
	return process;
}

let fsModule: NodeFs | undefined;

function fs(): NodeFs {
	fsModule ??= nodeProcess().getBuiltinModule!("node:fs") as NodeFs;
	return fsModule;
}

/** `path` made absolute against the process's directory, as path.resolve would for a POSIX path. */
function absolute(path: string): string {
	return path.startsWith("/") ? path : `${nodeProcess().cwd()}/${path}`;
}

function missing(error: unknown): boolean {
	const code = (error as { code?: string }).code;
	return code === "ENOENT" || code === "ENOTDIR";
}

/** The environment variable naming the core's module, kdlith-core.wasm. */
export const CORE_WASM_ENV = "KDLITH_CORE_WASM";

/** The operating system's files, read synchronously; a path is relative to the process's directory. */
export const nodeFileSystem: FileSystem = {
	locate(path) {
		try {
			return fs().realpathSync(absolute(path));
		} catch (error) {
			if (missing(error)) return undefined;
			throw error;
		}
	},
	read(path, max) {
		try {
			const bytes = fs().readFileSync(path);
			return max > 0 && bytes.length > max ? bytes.subarray(0, max) : bytes;
		} catch (error) {
			if (missing(error)) return undefined;
			throw error;
		}
	},
	stat(path) {
		try {
			const stat = fs().statSync(path);
			return { kind: stat.isFile() ? "file" : stat.isDirectory() ? "directory" : "other", size: stat.size };
		} catch (error) {
			if (missing(error)) return undefined;
			throw error;
		}
	},
	list(path) {
		try {
			return fs()
				.readdirSync(path, { withFileTypes: true })
				.map(
					(entry): DirEntry => ({
						name: entry.name,
						kind: entry.isSymbolicLink()
							? "link"
							: entry.isFile()
								? "file"
								: entry.isDirectory()
									? "directory"
									: "other",
					}),
				);
		} catch (error) {
			if (missing(error)) return undefined;
			throw error;
		}
	},
};

/**
 * The module the published package carries beside its code
 * (`kdlith-core.wasm` at the package's root), when it is there: a
 * checkout of the source has none.
 */
function bundledCore(): string | undefined {
	const url = new URL("../kdlith-core.wasm", import.meta.url);
	if (url.protocol !== "file:") return undefined;
	const node = nodeProcess().getBuiltinModule?.("node:url") as { fileURLToPath(url: URL): string } | undefined;
	if (node === undefined) return undefined;
	const path = node.fileURLToPath(url);
	try {
		return fs().statSync(path).isFile() ? path : undefined;
	} catch {
		return undefined;
	}
}

/**
 * The core compiled from the module at `path`, else the one
 * KDLITH_CORE_WASM names, else the one the published package carries,
 * its readings reading the operating system's files unless their host
 * names others.
 */
export function loadCore(path?: string, options: CoreOptions = {}): Core {
	const env = nodeProcess().env[CORE_WASM_ENV];
	const file = path ?? (env === undefined || env === "" ? bundledCore() : env);
	if (file === undefined || file === "") {
		throw new KdlithError(
			Status.Load,
			`kdlith-core.wasm was not found: pass its path, or set ${CORE_WASM_ENV} to it (a kdlith release publishes it as kdlith-core-VERSION.wasm)`,
		);
	}
	let bytes: Uint8Array<ArrayBuffer>;
	try {
		bytes = fs().readFileSync(file);
	} catch (error) {
		throw new KdlithError(Status.Load, `${file}: ${(error as Error).message} (${CORE_WASM_ENV} names the module)`, [], {
			cause: error,
		});
	}
	return Core.compile(bytes, { name: file, files: nodeFileSystem, ...options });
}

export { Core };
