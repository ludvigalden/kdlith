// The part of Node's built-in modules the lane uses, taken from
// process.getBuiltinModule so the lane, like @kdlith/core, needs no Node
// type definitions.

export interface Stats {
	isFile(): boolean;
	isDirectory(): boolean;
}

export interface Dirent {
	name: string;
	isFile(): boolean;
	isDirectory(): boolean;
}

export interface Fs {
	readFileSync(path: string): Uint8Array<ArrayBuffer>;
	readFileSync(path: string, encoding: "utf8"): string;
	writeFileSync(path: string, data: string): void;
	readdirSync(path: string, options: { withFileTypes: true }): Dirent[];
	existsSync(path: string): boolean;
	statSync(path: string): Stats;
	mkdtempSync(prefix: string): string;
	rmSync(path: string, options: { recursive: true; force: true }): void;
	cpSync(source: string, destination: string, options: { recursive: true }): void;
	symlinkSync(target: string, path: string): void;
	realpathSync(path: string): string;
}

export interface SpawnResult {
	status: number | null;
	stdout: Uint8Array;
	stderr: Uint8Array;
	error?: Error;
}

export interface ChildProcess {
	spawnSync(
		command: string,
		args: readonly string[],
		options: { input?: Uint8Array; cwd?: string; maxBuffer?: number; env?: Record<string, string | undefined> },
	): SpawnResult;
}

export interface Process {
	argv: string[];
	env: Record<string, string | undefined>;
	exitCode: number | undefined;
	cwd(): string;
	chdir(dir: string): void;
	getBuiltinModule(id: string): unknown;
	stdout: { write(text: string): boolean };
	stderr: { write(text: string): boolean };
	hrtime: { bigint(): bigint };
}

export const process = (globalThis as unknown as { process: Process }).process;
export const fs = process.getBuiltinModule("node:fs") as Fs;
export const inspect = (
	process.getBuiltinModule("node:util") as {
		inspect(value: unknown, options: { showHidden: boolean; getters: boolean; depth: null }): string;
	}
).inspect;
export const childProcess = process.getBuiltinModule("node:child_process") as ChildProcess;
