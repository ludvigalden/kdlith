package kdlith

import (
	"errors"
	"runtime"
	"sync"
	"unsafe"
)

// ReadOptions says what a reading's batches carry and how its host is
// asked.
type ReadOptions struct {
	// Sites wraps each field value in its site, so a record can say
	// where each of its values was written.
	Sites bool
	// ValueSites wraps the values within a field value in their sites
	// too: each field of a nested value, and each element of its lists
	// and maps. It asks for Sites as well. A core that predates it gives
	// the sites Sites gives.
	ValueSites bool
	// Origins ends each field block with its fields' origins.
	Origins bool
	// Links has the reading's links follow its items.
	Links bool
	// Local leaves the reading's references unchecked, as
	// `kdlith vet data --scope local` does. Without it each is resolved
	// across the reading, and one that names nothing fails it, its
	// diagnostic following the items.
	Local bool
	// Secrets hands over the values of sensitivity=secret fields;
	// without it each Secret is withheld. A core that predates it
	// withholds them.
	Secrets bool
	// HostFS reads every file through the host (Host.FS, else the
	// operating system through Go) instead of the core's own files.
	HostFS bool
	// HostValues asks the host for absent computed defaults.
	HostValues bool
	// Texts ends each document item with the document's text, which a
	// typed reading gives as the document item's Text. A core that
	// predates it gives none.
	Texts bool
	// BatchBytes is what a batch gathers before it is handed on; 0:
	// 64 KiB.
	BatchBytes uint32
	// Profiles is the profile set every entry binds under; empty: each
	// entry's own.
	Profiles []string
	// Root is the project root; empty: none.
	Root string
	// Sources are the named sources a `$NAME/` location addresses.
	Sources []NamedSource
}

// Reader is one reading under a schema, in the core's pause/resume
// form: Step runs it to its next batch or request. Read drives it to the
// end. A reader is used by one goroutine at a time.
type Reader struct {
	schema *Schema
	handle *readerHandle
	// cleanup frees the reader once it is unreachable.
	cleanup runtime.Cleanup
}

type readerHandle struct {
	once    sync.Once
	core    *Core
	address uintptr
}

func (h *readerHandle) free() {
	h.once.Do(func() { call(h.core.api.readerFree, h.address) })
}

// NewReader is a reader of documents under s.
func (s *Schema) NewReader(options ReadOptions) (*Reader, error) {
	c := s.core
	// The options, and the Go memory they point at, are pinned for the
	// call: the core reads them through pointers.
	var pin runtime.Pinner
	defer pin.Unpin()
	names := make([]string, len(options.Sources))
	dirs := make([]string, len(options.Sources))
	for i, named := range options.Sources {
		names[i], dirs[i] = named.Name, named.Dir
	}
	o := &cReadOptions{
		abi:        ABIVersion,
		size:       sizeReadOptions,
		batchBytes: options.BatchBytes,
		root:       strOf(&pin, options.Root),
	}
	o.profiles, o.profilesLen = strsOf(&pin, options.Profiles)
	o.sources, o.sourcesLen = pairsOf(&pin, names, dirs)
	if options.Sites || options.ValueSites {
		o.wire |= 1
	}
	if options.Origins {
		o.wire |= 1 << 1
	}
	if options.Links {
		o.wire |= 1 << 8
	}
	if options.Texts {
		o.wire |= 1 << 3
	}
	if options.ValueSites {
		o.wire |= 1 << 4
	}
	if !options.Local {
		o.scope = 1
	}
	if options.HostFS {
		o.flags |= 1
	}
	if options.HostValues {
		o.flags |= 1 << 1
	}
	if options.Secrets {
		o.flags |= 1 << 2
	}
	pin.Pin(o)
	var handle uintptr
	err := c.checked(func() int32 {
		return int32(call(c.api.readerNew, s.handle.address, uintptr(unsafe.Pointer(o)), uintptr(unsafe.Pointer(&handle))))
	})
	runtime.KeepAlive(s)
	if err != nil {
		return nil, err
	}
	held := &readerHandle{core: c, address: handle}
	r := &Reader{schema: s, handle: held}
	r.cleanup = runtime.AddCleanup(r, func(h *readerHandle) { h.free() }, held)
	return r, nil
}

// Schema is the schema the reader reads under.
func (r *Reader) Schema() *Schema { return r.schema }

// AddPath adds an entry document by its path; entries are read in the
// order added. A reader reads either paths or in-memory sources.
func (r *Reader) AddPath(path string) error {
	c := r.schema.core
	return c.checked(func() int32 {
		return int32(call(c.api.readerAddPath, r.handle.address,
			uintptr(unsafe.Pointer(unsafe.StringData(path))), uintptr(len(path))))
	})
}

// AddSource adds an entry document held in memory, shown as name.
func (r *Reader) AddSource(name, text string) error {
	c := r.schema.core
	return c.checked(func() int32 {
		return int32(call(c.api.readerAddSource, r.handle.address,
			uintptr(unsafe.Pointer(unsafe.StringData(name))), uintptr(len(name)),
			uintptr(unsafe.Pointer(unsafe.StringData(text))), uintptr(len(text))))
	})
}

// AddSourceIn adds an entry document held in memory, shown as name, at
// place: its relative imports resolve there, as a file of its name in
// that directory would. A core that predates
// kdlith_reader_add_source_in refuses it (StatusUnsupported).
func (r *Reader) AddSourceIn(name, text string, place Place) error {
	c := r.schema.core
	if c.api.readerAddSourceIn == 0 {
		return &Error{Status: StatusUnsupported, Message: "the core places no source held in memory: it predates kdlith_reader_add_source_in"}
	}
	var pin runtime.Pinner
	defer pin.Unpin()
	o := &cSourceOptions{
		abi:    ABIVersion,
		size:   sizeSourceOptions,
		name:   strOf(&pin, name),
		text:   strOf(&pin, text),
		source: strOf(&pin, place.Source),
		dir:    strOf(&pin, place.Dir),
	}
	pin.Pin(o)
	return c.checked(func() int32 {
		return int32(call(c.api.readerAddSourceIn, r.handle.address, uintptr(unsafe.Pointer(o))))
	})
}

// addDocument adds an entry document held in memory, at its place when
// it has one.
func (r *Reader) addDocument(document Document) error {
	if document.Place != nil {
		return r.AddSourceIn(document.Name, document.Text, *document.Place)
	}
	return r.AddSource(document.Name, document.Text)
}

// StepKind is what a step of a reading yields.
type StepKind int

// The steps.
const (
	StepBatch StepKind = 1
	StepNeed  StepKind = 2
	StepDone  StepKind = 3
)

// Step runs the reading to its next step: a batch (its bytes), a
// request (its kind and payload; answer it with Answer before the next
// step) or the end. The bytes are the core's, valid until the next call
// on the reader.
func (r *Reader) Step() (StepKind, uint64, []byte, error) {
	c := r.schema.core
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	var ptr unsafe.Pointer
	var n uintptr
	step := int32(call(c.api.step, r.handle.address, uintptr(unsafe.Pointer(&ptr)), uintptr(unsafe.Pointer(&n))))
	bytes := borrowed(ptr, n)
	switch step {
	case 1:
		return StepBatch, 0, bytes, nil
	case 2:
		cur := Cursor{b: bytes}
		kind := cur.uvarint()
		if cur.err != nil {
			return 0, 0, nil, &Error{Status: StatusDecode, Message: "a request is malformed: " + cur.err.Error()}
		}
		return StepNeed, kind, cur.rest(), nil
	case 3:
		return StepDone, 0, nil, nil
	default:
		var msg unsafe.Pointer
		var msgLen uintptr
		status := int32(call(c.api.lastError, uintptr(unsafe.Pointer(&msg)), uintptr(unsafe.Pointer(&msgLen))))
		err := &Error{Status: Status(status), Message: string(borrowed(msg, msgLen))}
		if err.Message == "" {
			err.Message = string(bytes)
		}
		return 0, 0, nil, err
	}
}

// Answer answers the request the last step returned.
func (r *Reader) answer(a answer) error {
	c := r.schema.core
	return c.checked(func() int32 {
		return int32(call(c.api.answer, r.handle.address, uintptr(a.status),
			uintptr(unsafe.Pointer(unsafe.SliceData(a.body))), uintptr(len(a.body))))
	})
}

// Failed says whether an error diagnostic was among the reading's
// items; ok is false before the reading ended.
func (r *Reader) Failed() (failed, ok bool) {
	switch int32(call(r.schema.core.api.readerFailed, r.handle.address)) {
	case 0:
		return false, true
	case 1:
		return true, true
	default:
		return false, false
	}
}

// Close frees the reader, also in the middle of a reading.
func (r *Reader) Close() {
	r.cleanup.Stop()
	r.handle.free()
	runtime.KeepAlive(r.schema)
}

// ErrStop stops a reading when a batch callback returns it; Read then
// returns nil.
var ErrStop = errors.New("kdlith: the reading was stopped")

// Read drives the reading to its end: each batch, copied into Go memory
// once, is given to each, and each request is answered by host (nil: as
// the core answers one no host serves). It reports whether an error
// diagnostic was among the reading's items.
func (r *Reader) Read(host *Host, each func(batch []byte) error) (bool, error) {
	for {
		kind, request, bytes, err := r.Step()
		if err != nil {
			return false, err
		}
		switch kind {
		case StepBatch:
			if err := each(append([]byte(nil), bytes...)); err != nil {
				if errors.Is(err, ErrStop) {
					return false, nil
				}
				return false, err
			}
		case StepNeed:
			if err := r.answer(host.serve(request, bytes, true)); err != nil {
				return false, err
			}
		case StepDone:
			failed, _ := r.Failed()
			return failed, nil
		}
	}
}
