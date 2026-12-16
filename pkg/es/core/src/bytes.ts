// The primitives of kdlith-wire/1 and kdlith-callbacks/1: unsigned
// LEB128 varints, length-prefixed UTF-8 strings, presence bytes, read
// from a Uint8Array by position and written into a growing buffer.

/** The one TextDecoder every string the package reads goes through. */
const utf8 = new TextDecoder("utf-8", { fatal: false, ignoreBOM: true });
const encoder = new TextEncoder();

/** Strings up to this many bytes are read without the TextDecoder when ASCII. */
const SHORT = 24;

/**
 * The text of bytes [start, end) of `u8`: a short ASCII string is
 * spelled code by code, which is cheaper than a TextDecoder call; any
 * other goes through the shared TextDecoder.
 */
export function textOf(u8: Uint8Array, start: number, end: number): string {
	const n = end - start;
	if (n === 0) return "";
	if (n <= SHORT) {
		let out = "";
		for (let at = start; at < end; at++) {
			const byte = u8[at]!;
			if (byte >= 0x80) return utf8.decode(u8.subarray(start, end));
			out += String.fromCharCode(byte);
		}
		return out;
	}
	return utf8.decode(u8.subarray(start, end));
}

/** The UTF-8 bytes of `text`. */
export function utf8Of(text: string): Uint8Array {
	return encoder.encode(text);
}

/** The failure of reading bytes that are not what kdlith-wire/1 says. */
export class Malformed extends Error {
	override name = "Malformed";
}

const short = (): never => {
	throw new Malformed("the bytes end inside a value");
};

/**
 * A reader of kdlith-wire/1 primitives over `u8`, from `at` to `end`.
 * Every read past `end` throws a {@link Malformed}: the bytes come from
 * the core, so a malformed batch is a defect, not a case to recover
 * from value by value.
 */
export class Cursor {
	u8: Uint8Array;
	at: number;
	end: number;

	constructor(u8: Uint8Array, at = 0, end = u8.length) {
		this.u8 = u8;
		this.at = at;
		this.end = end;
	}

	done(): boolean {
		return this.at >= this.end;
	}

	byte(): number {
		if (this.at >= this.end) short();
		return this.u8[this.at++]!;
	}

	/** An unsigned LEB128 integer; exact up to 2^53. */
	uvarint(): number {
		const u8 = this.u8;
		let at = this.at;
		if (at >= this.end) short();
		let byte = u8[at++]!;
		if (byte < 0x80) {
			this.at = at;
			return byte;
		}
		let value = byte & 0x7f;
		let scale = 0x80;
		for (;;) {
			if (at >= this.end) short();
			byte = u8[at++]!;
			value += (byte & 0x7f) * scale;
			if (byte < 0x80) break;
			scale *= 0x80;
			if (scale > 2 ** 63) throw new Malformed("an integer exceeds 64 bits");
		}
		this.at = at;
		return value;
	}

	/** A count or length that must fit what is left of the bytes. */
	count(): number {
		const n = this.uvarint();
		if (n > this.end - this.at) short();
		return n;
	}

	/** A length-prefixed string. */
	str(): string {
		const n = this.count();
		const start = this.at;
		this.at = start + n;
		return textOf(this.u8, start, start + n);
	}

	/** A presence byte and, when present, a string. */
	optStr(): string | undefined {
		const flag = this.byte();
		if (flag === 0) return undefined;
		if (flag !== 1) throw new Malformed("a presence byte is not 0 or 1");
		return this.str();
	}

	flag(): boolean {
		const flag = this.byte();
		if (flag > 1) throw new Malformed("a presence byte is not 0 or 1");
		return flag === 1;
	}

	strings(): string[] {
		const n = this.count();
		const out = new Array<string>(n);
		for (let at = 0; at < n; at++) out[at] = this.str();
		return out;
	}

	/** Eight bytes, little-endian, as a bigint. */
	fixed64(): bigint {
		if (this.end - this.at < 8) short();
		const u8 = this.u8;
		const at = this.at;
		const low = (u8[at]! | (u8[at + 1]! << 8) | (u8[at + 2]! << 16) | (u8[at + 3]! << 24)) >>> 0;
		const high = (u8[at + 4]! | (u8[at + 5]! << 8) | (u8[at + 6]! << 16) | (u8[at + 7]! << 24)) >>> 0;
		this.at = at + 8;
		return (BigInt(high) << 32n) | BigInt(low);
	}

	/** Step over a length-prefixed byte string; its [start, end). */
	span(): [number, number] {
		const n = this.count();
		const start = this.at;
		this.at = start + n;
		return [start, start + n];
	}

	/** The bytes left, copied. */
	rest(): Uint8Array {
		return this.u8.slice(this.at, this.end);
	}
}

/** A growing byte buffer, for the answers a host writes. */
export class Writer {
	private buf: Uint8Array;
	length = 0;

	constructor(capacity = 64) {
		this.buf = new Uint8Array(capacity);
	}

	private room(n: number): void {
		if (this.length + n <= this.buf.length) return;
		let size = this.buf.length * 2;
		while (size < this.length + n) size *= 2;
		const grown = new Uint8Array(size);
		grown.set(this.buf.subarray(0, this.length));
		this.buf = grown;
	}

	byte(value: number): this {
		this.room(1);
		this.buf[this.length++] = value;
		return this;
	}

	uvarint(value: number): this {
		this.room(10);
		let v = value;
		while (v >= 0x80) {
			this.buf[this.length++] = (v % 0x80) | 0x80;
			v = Math.floor(v / 0x80);
		}
		this.buf[this.length++] = v;
		return this;
	}

	bytes(bytes: Uint8Array): this {
		this.room(bytes.length);
		this.buf.set(bytes, this.length);
		this.length += bytes.length;
		return this;
	}

	/** A length-prefixed string. */
	str(text: string): this {
		const bytes = encoder.encode(text);
		return this.uvarint(bytes.length).bytes(bytes);
	}

	/** The bytes written. */
	done(): Uint8Array {
		return this.buf.subarray(0, this.length);
	}
}
