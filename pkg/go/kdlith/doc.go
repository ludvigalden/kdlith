// Package kdlith reads KDL documents written in a kdlith schema through
// libkdlith, kdlith's reading core, loaded at run time.
//
// The core is a shared library (libkdlith.so, libkdlith.dylib) with a C
// ABI, kdlith-abi/1. This package loads it without cgo, through purego's
// dlopen, so a program that imports it builds with CGO_ENABLED=0 and
// cross-compiles like any other Go program. It drives a reading through
// the core's pause/resume form only (kdlith_step, kdlith_reader_answer):
// the core never calls into Go. Each step hands over a kdlith-wire/1
// batch, which this package decodes by position, or a request (a file to
// read, a context handler, a computed default), which the reading's Host
// answers.
//
// # Finding the core
//
// [Load] looks for the library in this order:
//
//  1. the file KDLITH_CORE names (and nothing else when it is set);
//  2. the library `kdlith core path` prints, with kdlith found on PATH
//     (in a relmap repository, PATH's kdlith is the one relmap installed,
//     and the release archive carries the library beside it);
//  3. otherwise it fails with an error that says how to get one.
//
// The library must speak kdlith-abi/1 ([ABIVersion]).
//
// # Generated readers
//
// `kdlith gen schema --lang go` generates a package for one schema: Go
// types for its logical types, the schema's texts and digest, and
// decoders that read each record's field block by position. A generated
// package opens its schema with [Core.OpenSchema] from the embedded
// texts, the digest checked ([SchemaSource.CheckDigest]), and reads
// through a [TypedReader]. Everything that does not depend on the schema
// is this package's: loading, the reading loop, the host, the wire
// decoder, diagnostics, sites and reference resolution.
//
// # Ownership
//
// A batch the core hands over is copied once into memory the Go
// collector owns, and the strings a decoder reads from it point into
// that copy instead of being copied again. A string kept from a record
// therefore keeps its whole batch (about 64 KiB) alive; copy it
// (strings.Clone) to keep it alone.
package kdlith
