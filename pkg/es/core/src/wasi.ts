// The WASI preview 1 imports the core's module names, answered without
// any file of the machine: an environment of PWD=/, one preopened
// directory "/" that holds nothing but itself, a clock, randomness and
// standard error. The core's own file reading is never used: every file
// a reading reads goes through the host (kdlith_host.request).

const ESUCCESS = 0;
const EBADF = 8;
const EINVAL = 28;
const ENOENT = 44;
const ENOSYS = 52;

/** The preopened directory's descriptor. */
const ROOT_FD = 3;

const ENVIRON = new TextEncoder().encode("PWD=/\0");

/** A WASI exit, thrown out of the module. */
export class WasiExit extends Error {
	override name = "WasiExit";
	readonly code: number;

	constructor(code: number) {
		super(`kdlith: the core exited with ${code}`);
		this.code = code;
	}
}

/** The `wasi_snapshot_preview1` imports, over the memory `memory()` names once the module is instantiated. */
export function wasiImports(
	memory: () => WebAssembly.Memory,
	stderr: (bytes: Uint8Array) => void,
): Record<string, (...args: never[]) => number> {
	const view = () => new DataView(memory().buffer);
	const bytes = (at: number, n: number) => new Uint8Array(memory().buffer, at, n);
	const imports = {
		random_get(at: number, n: number): number {
			const out = bytes(at, n);
			for (let start = 0; start < n; start += 65536) {
				crypto.getRandomValues(out.subarray(start, Math.min(n, start + 65536)));
			}
			return ESUCCESS;
		},
		environ_sizes_get(count: number, size: number): number {
			const v = view();
			v.setUint32(count, 1, true);
			v.setUint32(size, ENVIRON.length, true);
			return ESUCCESS;
		},
		environ_get(pointers: number, buffer: number): number {
			view().setUint32(pointers, buffer, true);
			bytes(buffer, ENVIRON.length).set(ENVIRON);
			return ESUCCESS;
		},
		clock_time_get(id: number, _precision: bigint, out: number): number {
			const now = id === 0 ? BigInt(Date.now()) * 1_000_000n : BigInt(Math.round(performance.now() * 1e6));
			view().setBigUint64(out, now, true);
			return ESUCCESS;
		},
		fd_write(fd: number, iovs: number, n: number, written: number): number {
			const v = view();
			let total = 0;
			for (let at = 0; at < n; at++) {
				const start = v.getUint32(iovs + at * 8, true);
				const length = v.getUint32(iovs + at * 8 + 4, true);
				if (fd === 2) stderr(bytes(start, length).slice());
				total += length;
			}
			v.setUint32(written, total, true);
			return fd === 1 || fd === 2 ? ESUCCESS : EBADF;
		},
		fd_prestat_get(fd: number, out: number): number {
			if (fd !== ROOT_FD) return EBADF;
			const v = view();
			v.setUint32(out, 0, true);
			v.setUint32(out + 4, 1, true);
			return ESUCCESS;
		},
		fd_prestat_dir_name(fd: number, at: number, n: number): number {
			if (fd !== ROOT_FD || n < 1) return EBADF;
			bytes(at, 1)[0] = 0x2f;
			return ESUCCESS;
		},
		path_filestat_get(fd: number, _flags: number, at: number, n: number, out: number): number {
			if (fd !== ROOT_FD) return EBADF;
			const path = new TextDecoder().decode(bytes(at, n));
			if (path !== "" && path !== "." && path !== "/") return ENOENT;
			bytes(out, 64).fill(0);
			view().setUint8(out + 16, 3);
			return ESUCCESS;
		},
		path_open: (): number => ENOENT,
		path_readlink: (): number => EINVAL,
		path_create_directory: (): number => ENOSYS,
		fd_close: (): number => EBADF,
		fd_fdstat_get: (): number => EBADF,
		fd_filestat_get: (): number => EBADF,
		fd_read: (): number => EBADF,
		fd_readdir: (): number => EBADF,
		sched_yield: (): number => ESUCCESS,
		proc_exit(code: number): number {
			throw new WasiExit(code);
		},
	};
	return imports as unknown as Record<string, (...args: never[]) => number>;
}
