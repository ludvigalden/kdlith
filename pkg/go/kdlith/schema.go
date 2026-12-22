package kdlith

import (
	"fmt"
	"runtime"
	"strconv"
	"sync"
	"unsafe"
)

// Document is a named text: a schema document by the name its imports
// spell, or an in-memory entry document by the name it is shown as.
type Document struct {
	Name string
	Text string
	// Place, for an entry document, places it as a file of a directory,
	// so its relative imports resolve there; nil leaves it belonging to
	// no source, where only its $NAME/ locations resolve. A schema's
	// texts take no place.
	Place *Place
}

// Place is where an entry document held in memory lies: a file of Dir
// (a relative path; empty for the root) in the named source Source, or,
// with Source empty, in the local source (the reading's root, else the
// process's directory). The file need not exist.
type Place struct {
	Source string
	Dir    string
}

// NamedSource is a named source: the directory a `$NAME/` location
// addresses.
type NamedSource struct {
	Name string
	Dir  string
}

// SchemaSource is what a schema is opened from: its texts (Name and
// Text the main document, Imports the others, each by the path an import
// spells relative to the main one, or `$NAME/PATH` for a document of the
// named source NAME), or the path of its entry document (Path). Entries
// names the entry documents after the main one, among Imports with texts
// and as paths with Path; Sources the named sources a Path's `$NAME/`
// locations address.
type SchemaSource struct {
	Name    string
	Text    string
	Imports []Document
	Path    string
	Entries []string
	Sources []NamedSource
	// Digest is the digest the host was generated against; with
	// CheckDigest, a schema that compiles to another is refused
	// (StatusDigest) before any reading.
	Digest      uint64
	CheckDigest bool
	// Handlers names the context handlers the host answers (HANDLER
	// requests); the schema may name only these.
	Handlers []string
	// Resolver names the contribution resolver the host answers; empty:
	// the core's own.
	Resolver string
	// CacheDir is a directory the compiled schema is cached in across
	// processes; empty: in memory for the process only.
	CacheDir string
}

// Schema is a compiled schema in the core. A reader made from it keeps
// it alive; Close frees it, and so does the collector once it is
// unreachable.
type Schema struct {
	core    *Core
	handle  *schemaHandle
	digest  uint64
	layout  *Layout
	cleanup runtime.Cleanup
}

type schemaHandle struct {
	once    sync.Once
	core    *Core
	address uintptr
}

func (h *schemaHandle) free() {
	h.once.Do(func() { call(h.core.api.schemaFree, h.address) })
}

// OpenSchema compiles a schema under the canonical meta-schema, or takes
// it from the core's cache, and reads its layout.
func (c *Core) OpenSchema(source SchemaSource) (*Schema, error) {
	// The options, and the Go memory they point at, are pinned for the
	// call: the core reads them through pointers.
	var pin runtime.Pinner
	defer pin.Unpin()
	importNames := make([]string, len(source.Imports))
	importTexts := make([]string, len(source.Imports))
	for i, doc := range source.Imports {
		importNames[i], importTexts[i] = doc.Name, doc.Text
	}
	sourceNames := make([]string, len(source.Sources))
	sourceDirs := make([]string, len(source.Sources))
	for i, named := range source.Sources {
		sourceNames[i], sourceDirs[i] = named.Name, named.Dir
	}
	options := &cSchemaOptions{
		abi:      ABIVersion,
		size:     sizeSchemaOptions,
		name:     strOf(&pin, source.Name),
		text:     strOf(&pin, source.Text),
		path:     strOf(&pin, source.Path),
		digest:   source.Digest,
		resolver: strOf(&pin, source.Resolver),
		cacheDir: strOf(&pin, source.CacheDir),
	}
	options.imports, options.importsLen = pairsOf(&pin, importNames, importTexts)
	options.handlers, options.handlerLen = strsOf(&pin, source.Handlers)
	options.entries, options.entriesLen = strsOf(&pin, source.Entries)
	options.sources, options.sourcesLen = pairsOf(&pin, sourceNames, sourceDirs)
	if source.CheckDigest {
		options.flags = 1
	}
	pin.Pin(options)
	var handle uintptr
	err := c.checked(func() int32 {
		return int32(call(c.api.schemaOpen, uintptr(unsafe.Pointer(options)), uintptr(unsafe.Pointer(&handle))))
	})
	if err != nil {
		return nil, err
	}
	held := &schemaHandle{core: c, address: handle}
	var layoutPtr unsafe.Pointer
	var layoutLen uintptr
	err = c.checked(func() int32 {
		return int32(call(c.api.schemaLayout, handle, uintptr(unsafe.Pointer(&layoutPtr)), uintptr(unsafe.Pointer(&layoutLen))))
	})
	if err != nil {
		held.free()
		return nil, err
	}
	layout, err := ParseLayout(append([]byte(nil), borrowed(layoutPtr, layoutLen)...))
	if err != nil {
		held.free()
		return nil, &Error{Status: StatusDecode, Message: "the schema's layout: " + err.Error()}
	}
	digest := uint64(call(c.api.schemaDigest, handle))
	if digest != layout.Digest {
		held.free()
		return nil, &Error{Status: StatusDecode, Message: fmt.Sprintf(
			"the schema's layout is for digest %016x, the schema's is %016x", layout.Digest, digest)}
	}
	schema := &Schema{core: c, handle: held, digest: digest, layout: layout}
	schema.cleanup = runtime.AddCleanup(schema, func(h *schemaHandle) { h.free() }, held)
	return schema, nil
}

// Core is the core the schema was compiled in.
func (s *Schema) Core() *Core { return s.core }

// Digest is the compiled schema's digest: what every batch of its
// readings carries.
func (s *Schema) Digest() uint64 { return s.digest }

// Layout is the schema's kdlith-wire/1 index tables.
func (s *Schema) Layout() *Layout { return s.layout }

// Close frees the schema in the core; readers made from it keep it alive
// until they are closed.
func (s *Schema) Close() {
	s.cleanup.Stop()
	s.handle.free()
}

// Scalar is how a built-in or scalar-like value is written.
type Scalar uint8

// The scalars of the layout encoding.
const (
	ScalarText Scalar = iota
	ScalarBool
	ScalarU64
	ScalarInteger
	ScalarDecimal
	ScalarAny
	ScalarReference
	ScalarAsset
	ScalarRaw
)

// ShapeKind is what a Shape is.
type ShapeKind uint8

// The shapes of the layout encoding.
const (
	ShapeUnknown ShapeKind = iota
	ShapeScalar
	ShapeNamed
	ShapeList
	ShapeMap
	ShapeOptional
	ShapeNullable
)

// Shape is how one value is written: by the declared type it names, or
// generically.
type Shape struct {
	Kind   ShapeKind
	Scalar Scalar
	// Type is the catalog index a named shape names.
	Type uint32
	// Elem is a list's, an optional's or a nullable's inner shape, and a
	// map's value shape; Key is a map's key shape.
	Elem *Shape
	Key  *Shape
}

// TypeKind is what a type of the catalog is.
type TypeKind uint8

// The type kinds of the layout encoding.
const (
	KindScalar TypeKind = iota
	KindEnum
	KindObject
	KindUnion
	KindMap
	KindCodec
	KindTemplate
)

// Field is one field of an object type or a node-local item type; its
// index is its position.
type Field struct {
	Name  string
	Shape Shape
}

// Variant is one variant of a union type; its index is its position.
type Variant struct {
	Discriminator string
	Prefix        string
	HasPrefix     bool
	Shape         Shape
}

// TypeEntry is one type of the catalog, by its kdlith-wire/1 index.
type TypeEntry struct {
	Name     string
	Kind     TypeKind
	Scalar   Scalar
	Members  []string
	Fields   []Field
	Variants []Variant
	// Key and Value are a map type's shapes; Value is a codec's output.
	Key   Shape
	Value Shape
}

// NodeEntry is one node binding, by its kdlith-wire/1 index.
type NodeEntry struct {
	Name     string
	Type     uint32
	TypeName string
	// Local is the node-local item type's fields, for an item node
	// bound without type=; HasLocal says whether it has one.
	Local    []Field
	HasLocal bool
}

// Layout is a compiled schema's kdlith-wire/1 index tables: every type
// and node by its index, enough to restore the names a field block, an
// enum member or a union variant stands for.
type Layout struct {
	Digest uint64
	Types  []TypeEntry
	Nodes  []NodeEntry
}

// TypeName is the name of the type at index ty, "" when there is none.
func (l *Layout) TypeName(ty uint32) string {
	if int(ty) < len(l.Types) {
		return l.Types[ty].Name
	}
	return ""
}

// NodeName is the name of the node at index node, "" when there is none.
func (l *Layout) NodeName(node uint32) string {
	if int(node) < len(l.Nodes) {
		return l.Nodes[node].Name
	}
	return ""
}

// Object is the fields of the object type at ty, nil when it is none.
func (l *Layout) Object(ty uint32) []Field {
	if int(ty) < len(l.Types) && l.Types[ty].Kind == KindObject {
		return l.Types[ty].Fields
	}
	return nil
}

// discriminator is the discriminator of variant at of the union type at
// ty, "#at" when the layout has none.
func (l *Layout) discriminator(ty, at int) string {
	if ty < len(l.Types) && at < len(l.Types[ty].Variants) {
		return l.Types[ty].Variants[at].Discriminator
	}
	return "#" + strconv.Itoa(at)
}

// BlockFields is the fields a record's field block is written in: its
// type's, else its node's local type's.
func (l *Layout) BlockFields(node, ty uint32) []Field {
	if ty != 0 {
		if fields := l.Object(ty); fields != nil {
			return fields
		}
	}
	if int(node) < len(l.Nodes) {
		return l.Nodes[node].Local
	}
	return nil
}

// layoutMagic is the first four bytes of the layout encoding.
const layoutMagic = "KDLL"

// ParseLayout reads the layout bytes kdlith_schema_layout hands out.
func ParseLayout(b []byte) (*Layout, error) {
	if len(b) < 14 || string(b[:4]) != layoutMagic {
		return nil, fmt.Errorf("not a kdlith schema layout")
	}
	if version := uint16(b[4]) | uint16(b[5])<<8; version != 1 {
		return nil, fmt.Errorf("schema layout version %d is not 1", version)
	}
	c := Cursor{b: b, at: 6}
	layout := &Layout{Digest: c.fixed64()}
	types := c.count()
	layout.Types = make([]TypeEntry, 0, min(types, 4096))
	for range types {
		entry := TypeEntry{Name: c.str()}
		c.typeKind(&entry)
		layout.Types = append(layout.Types, entry)
	}
	nodes := c.count()
	layout.Nodes = make([]NodeEntry, 0, min(nodes, 4096))
	for range nodes {
		node := NodeEntry{Name: c.str(), Type: c.u32(), TypeName: c.str()}
		if c.byte() != 0 {
			node.HasLocal = true
			node.Local = c.fields()
		}
		layout.Nodes = append(layout.Nodes, node)
	}
	if c.err != nil {
		return nil, c.err
	}
	if !c.done() {
		return nil, fmt.Errorf("bytes follow the schema layout")
	}
	return layout, nil
}

func (c *Cursor) typeKind(entry *TypeEntry) {
	switch kind := c.byte(); kind {
	case 0:
		entry.Kind, entry.Scalar = KindScalar, Scalar(c.byte())
	case 1:
		entry.Kind = KindEnum
		n := c.count()
		entry.Members = make([]string, 0, min(n, 4096))
		for range n {
			entry.Members = append(entry.Members, c.str())
		}
	case 2:
		entry.Kind, entry.Fields = KindObject, c.fields()
	case 3:
		entry.Kind = KindUnion
		n := c.count()
		entry.Variants = make([]Variant, 0, min(n, 4096))
		for range n {
			v := Variant{Discriminator: c.str()}
			v.Prefix, v.HasPrefix = c.optStr()
			v.Shape = c.shape()
			entry.Variants = append(entry.Variants, v)
		}
	case 4:
		entry.Kind, entry.Key, entry.Value = KindMap, c.shape(), c.shape()
	case 5:
		entry.Kind, entry.Value = KindCodec, c.shape()
	case 6:
		entry.Kind = KindTemplate
	default:
		c.fail(fmt.Errorf("unknown type kind %d", kind))
	}
}

func (c *Cursor) fields() []Field {
	n := c.count()
	fields := make([]Field, 0, min(n, 4096))
	for range n {
		fields = append(fields, Field{Name: c.str(), Shape: c.shape()})
	}
	return fields
}

func (c *Cursor) shape() Shape {
	if c.err != nil {
		return Shape{}
	}
	switch kind := c.byte(); kind {
	case 0:
		return Shape{Kind: ShapeUnknown}
	case 1:
		return Shape{Kind: ShapeScalar, Scalar: Scalar(c.byte())}
	case 2:
		return Shape{Kind: ShapeNamed, Type: c.u32()}
	case 3, 5, 6:
		inner := c.shape()
		return Shape{Kind: ShapeKind(map[byte]ShapeKind{3: ShapeList, 5: ShapeOptional, 6: ShapeNullable}[kind]), Elem: &inner}
	case 4:
		key, value := c.shape(), c.shape()
		return Shape{Kind: ShapeMap, Key: &key, Elem: &value}
	default:
		c.fail(fmt.Errorf("unknown shape %d", kind))
		return Shape{}
	}
}

// DigestMismatch is the error of a schema whose digest is not the one a
// generated reader was generated against.
func DigestMismatch(schema, generated uint64) error {
	return &Error{Status: StatusDigest, Message: fmt.Sprintf(
		"the schema's digest is %016x, the reader was generated against %016x", schema, generated)}
}
