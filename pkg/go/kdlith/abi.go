package kdlith

import (
	"runtime"
	"unsafe"

	"github.com/ebitengine/purego"
)

// ABIVersion is the kdlith-abi version this package speaks.
const ABIVersion = 1

// CallbacksVersion is the kdlith-callbacks version of the requests this
// package answers.
const CallbacksVersion = 1

// The structures of kdlith.h as C lays them out on a 64-bit platform
// (LP64: Linux and macOS on amd64 and arm64): every member is a uint32,
// a uint64, a pointer or a size_t, so Go's layout rules give the same
// offsets and sizes as C's, which the sizes below pin. Pointers are
// unsafe.Pointer, and every structure handed to the core is pinned for
// the call with a runtime.Pinner, with the Go memory it points at: a
// goroutine's stack moves when it grows or shrinks, so memory the core
// reaches through a structure must be on the heap, where nothing moves.
//
// No structure is ever passed by value: every function of kdlith.h takes
// pointers, so purego's rules on struct arguments do not apply.

// cStr is kdlith_str.
type cStr struct {
	ptr unsafe.Pointer
	len uintptr
}

// cPair is kdlith_pair.
type cPair struct {
	name  cStr
	value cStr
}

// cSchemaOptions is kdlith_schema_options.
type cSchemaOptions struct {
	abi        uint32
	size       uint32
	flags      uint32
	reserved   uint32
	name       cStr
	text       cStr
	imports    unsafe.Pointer
	importsLen uintptr
	path       cStr
	digest     uint64
	handlers   unsafe.Pointer
	handlerLen uintptr
	resolver   cStr
	cacheDir   cStr
	callbacks  unsafe.Pointer
	entries    unsafe.Pointer
	entriesLen uintptr
	sources    unsafe.Pointer
	sourcesLen uintptr
}

// cReadOptions is kdlith_read_options.
type cReadOptions struct {
	abi         uint32
	size        uint32
	wire        uint32
	scope       uint32
	flags       uint32
	batchBytes  uint32
	profiles    unsafe.Pointer
	profilesLen uintptr
	root        cStr
	sources     unsafe.Pointer
	sourcesLen  uintptr
}

// cSourceOptions is kdlith_source_options.
type cSourceOptions struct {
	abi    uint32
	size   uint32
	name   cStr
	text   cStr
	source cStr
	dir    cStr
}

// The sizes and offsets kdlith.h gives these structures on LP64; a
// layout that drifted from them fails to compile.
const (
	sizeStr           = 16
	sizePair          = 32
	sizeSchemaOptions = 176
	sizeReadOptions   = 72
	sizeSourceOptions = 72
)

var (
	_ [sizeStr - unsafe.Sizeof(cStr{})]byte
	_ [unsafe.Sizeof(cStr{}) - sizeStr]byte
	_ [sizePair - unsafe.Sizeof(cPair{})]byte
	_ [unsafe.Sizeof(cPair{}) - sizePair]byte
	_ [sizeSchemaOptions - unsafe.Sizeof(cSchemaOptions{})]byte
	_ [unsafe.Sizeof(cSchemaOptions{}) - sizeSchemaOptions]byte
	_ [sizeReadOptions - unsafe.Sizeof(cReadOptions{})]byte
	_ [unsafe.Sizeof(cReadOptions{}) - sizeReadOptions]byte
	_ [sizeSourceOptions - unsafe.Sizeof(cSourceOptions{})]byte
	_ [unsafe.Sizeof(cSourceOptions{}) - sizeSourceOptions]byte
	_ [80 - unsafe.Offsetof(cSchemaOptions{}.digest)]byte
	_ [unsafe.Offsetof(cSchemaOptions{}.digest) - 80]byte
	_ [136 - unsafe.Offsetof(cSchemaOptions{}.callbacks)]byte
	_ [unsafe.Offsetof(cSchemaOptions{}.callbacks) - 136]byte
	_ [40 - unsafe.Offsetof(cReadOptions{}.root)]byte
	_ [unsafe.Offsetof(cReadOptions{}.root) - 40]byte
)

// strOf is s as a kdlith_str, its bytes pinned by pin; the string's
// bytes stay the caller's.
func strOf(pin *runtime.Pinner, s string) cStr {
	if len(s) == 0 {
		return cStr{}
	}
	data := unsafe.StringData(s)
	pin.Pin(data)
	return cStr{ptr: unsafe.Pointer(data), len: uintptr(len(s))}
}

// strsOf is a kdlith_str array, pinned by pin with every string's bytes;
// nil when empty.
func strsOf(pin *runtime.Pinner, list []string) (unsafe.Pointer, uintptr) {
	if len(list) == 0 {
		return nil, 0
	}
	out := make([]cStr, len(list))
	for i, s := range list {
		out[i] = strOf(pin, s)
	}
	pin.Pin(&out[0])
	return unsafe.Pointer(&out[0]), uintptr(len(out))
}

// pairsOf is a kdlith_pair array, pinned by pin with every string's
// bytes; nil when empty.
func pairsOf(pin *runtime.Pinner, names, values []string) (unsafe.Pointer, uintptr) {
	if len(names) == 0 {
		return nil, 0
	}
	out := make([]cPair, len(names))
	for i := range names {
		out[i] = cPair{name: strOf(pin, names[i]), value: strOf(pin, values[i])}
	}
	pin.Pin(&out[0])
	return unsafe.Pointer(&out[0]), uintptr(len(out))
}

// api is every function of kdlith.h this package calls, by address.
type api struct {
	abiVersion      uintptr
	version         uintptr
	lastError       uintptr
	lastDiagnostics uintptr
	schemaOpen      uintptr
	schemaDigest    uintptr
	schemaLayout    uintptr
	schemaFree      uintptr
	readerNew       uintptr
	readerAddPath   uintptr
	readerAddSource uintptr
	// readerAddSourceIn is kdlith_reader_add_source_in, 0 in a library
	// that predates it.
	readerAddSourceIn uintptr
	step              uintptr
	answer            uintptr
	readerFailed      uintptr
	readerFree        uintptr
}

// resolve looks every function up; a library that lacks one is no core.
func resolve(handle uintptr) (api, error) {
	var a api
	for _, sym := range []struct {
		name string
		at   *uintptr
	}{
		{"kdlith_abi_version", &a.abiVersion},
		{"kdlith_version", &a.version},
		{"kdlith_last_error", &a.lastError},
		{"kdlith_last_diagnostics", &a.lastDiagnostics},
		{"kdlith_schema_open", &a.schemaOpen},
		{"kdlith_schema_digest", &a.schemaDigest},
		{"kdlith_schema_layout", &a.schemaLayout},
		{"kdlith_schema_free", &a.schemaFree},
		{"kdlith_reader_new", &a.readerNew},
		{"kdlith_reader_add_path", &a.readerAddPath},
		{"kdlith_reader_add_source", &a.readerAddSource},
		{"kdlith_step", &a.step},
		{"kdlith_reader_answer", &a.answer},
		{"kdlith_reader_failed", &a.readerFailed},
		{"kdlith_reader_free", &a.readerFree},
	} {
		address, err := dlsym(handle, sym.name)
		if err != nil {
			return a, &Error{Status: StatusLoad, Message: "the library exports no " + sym.name + ": " + err.Error()}
		}
		*sym.at = address
	}
	// Later minor additions, which an older library lacks.
	if address, err := dlsym(handle, "kdlith_reader_add_source_in"); err == nil {
		a.readerAddSourceIn = address
	}
	return a, nil
}

// call runs one function of the core. Every pointer argument must be an
// unsafe.Pointer converted to uintptr in the argument list of the call
// to call itself, never in a helper: the uintptrescapes directive below
// then moves what it points at to the heap and keeps it alive for the
// call. The same directive on SyscallN covers only the conversions in
// its own argument list, none of which are pointers here; without this
// one, a pointer into the caller's stack went stale when the stack moved
// before the core wrote through it. Memory the core reaches through a
// structure is pinned instead, with a runtime.Pinner held across the
// call.
//
//go:uintptrescapes
func call(fn uintptr, args ...uintptr) uintptr {
	r, _, _ := purego.SyscallN(fn, args...)
	return r
}

// lastError is the calling thread's last failure, as the core holds it,
// with its diagnostics. The caller has locked the goroutine to its
// thread since the call that failed.
func (c *Core) lastError(status int32) *Error {
	var msg unsafe.Pointer
	var msgLen uintptr
	var diag unsafe.Pointer
	var diagLen uintptr
	call(c.api.lastError, uintptr(unsafe.Pointer(&msg)), uintptr(unsafe.Pointer(&msgLen)))
	call(c.api.lastDiagnostics, uintptr(unsafe.Pointer(&diag)), uintptr(unsafe.Pointer(&diagLen)))
	err := &Error{Status: Status(status), Message: string(borrowed(msg, msgLen))}
	if diagLen > 0 {
		err.Diagnostics = diagnosticsOf(append([]byte(nil), borrowed(diag, diagLen)...))
	}
	return err
}

// checked runs fn on a thread of its own for the call, so a failure's
// message, which the core keeps per thread, is read on the thread that
// failed.
func (c *Core) checked(fn func() int32) error {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	if status := fn(); status != 0 {
		return c.lastError(status)
	}
	return nil
}

// borrowed is the core's bytes at ptr, not copied: valid until the next
// call on the handle or thread that handed them out.
func borrowed(ptr unsafe.Pointer, n uintptr) []byte {
	if ptr == nil || n == 0 {
		return nil
	}
	return unsafe.Slice((*byte)(ptr), n)
}
