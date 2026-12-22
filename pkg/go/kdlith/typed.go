package kdlith

import (
	"fmt"
	"io"
	"strconv"
)

// Role is the role of an item node: what its items read as.
type Role uint8

// The item roles.
const (
	RoleRecord Role = iota + 1
	RoleDeclaration
)

func (r Role) String() string {
	if r == RoleDeclaration {
		return "declaration"
	}
	return "record"
}

// Handler reads the items of one type, of one role, into T: a generated
// reader's handler for one node (Node), or for every node of the type
// (Node empty).
type Handler[T any] struct {
	Role Role
	Node string
	Type string
	// Read reads the item's field block by position.
	Read func(*Fields) T
}

// Processor is a generated reader's handlers, and the name its
// mismatches give: "schema NAME".
type Processor[T any] struct {
	Name     string
	Handlers []Handler[T]
}

// handler is the handler of a role's items of typeName bound by node:
// the node's own, else the type's.
func (p *Processor[T]) handler(role Role, node, typeName string) *Handler[T] {
	var any *Handler[T]
	for i := range p.Handlers {
		h := &p.Handlers[i]
		if h.Role != role || h.Type != typeName {
			continue
		}
		if h.Node == node {
			return h
		}
		if h.Node == "" && any == nil {
			any = h
		}
	}
	return any
}

// MismatchError is a record a generated reader could not read as its
// type (KDLITH-GEN003): the processor disagrees with the definition the
// record was read under.
type MismatchError struct {
	Processor string
	Role      Role
	Type      string
	// Mismatch is where in the record and why; nil when the processor
	// has no handler for the record.
	Mismatch *Mismatch
}

// MismatchCode is the code of a MismatchError.
const MismatchCode = "KDLITH-GEN003"

func (e *MismatchError) Error() string {
	reason := "no handler"
	if e.Mismatch != nil {
		reason = e.Mismatch.Error()
	}
	return fmt.Sprintf("processor %s disagrees with its definition: %s items of type %s: %s",
		e.Processor, e.Role, e.Type, reason)
}

// Site is where one value of a record was written: the value's path from
// the record (a field's name, then a list position or a map key for each
// element below it, joined by dots) and its location.
type Site struct {
	Path string
	Location
}

// Record is one record or declaration, read as the processor's type for
// it.
type Record[T any] struct {
	Role     Role
	Node     NodeID
	NodeName string
	TypeName string
	// Identity is a declaration's: the domain it registers in and its
	// name's segments.
	Identity *Identity
	// Span is the byte span of the node; Site where the node was
	// written, when the reading carries it.
	Span Span
	Site *Location
	// Parent is the nearest enclosing node whose role yields an item;
	// nil at the document's root level.
	Parent *NodeID
	// Document is the path of the document the record was read from.
	Document string
	// Value is the record read as its type; Err a *MismatchError when it
	// does not fit, and Value is then a zero value.
	Value T
	Err   error
	// Sites are where its field values were written, and each element
	// of a list or map field, under ReadOptions.Sites.
	Sites []Site

	// The values Site, Parent and Identity point at: a record holds its
	// own, so reading one allocates once.
	site     Location
	parent   NodeID
	identity Identity
}

// SiteOf is the site of the value at path (field names, list positions
// and map keys from the record down), or of its nearest enclosing value
// that has one; nil when none does.
func (r *Record[T]) SiteOf(path ...string) *Site {
	for n := len(path); n > 0; n-- {
		want := joinPath(path[:n])
		for i := range r.Sites {
			if r.Sites[i].Path == want {
				return &r.Sites[i]
			}
		}
	}
	return nil
}

func joinPath(path []string) string {
	n := len(path) - 1
	for _, segment := range path {
		n += len(segment)
	}
	b := make([]byte, 0, max(n, 0))
	for i, segment := range path {
		if i > 0 {
			b = append(b, '.')
		}
		b = append(b, segment...)
	}
	return string(b)
}

// Item is one item of a typed reading, in stream order: a document
// starting, a record or declaration, a diagnostic, a link, or another
// item kept as its kind and payload.
type Item[T any] struct {
	Kind uint64
	// Source and Path name the document a document item starts, and
	// Text is its text where the reading asked for it
	// (ReadOptions.Texts).
	Source uint32
	Path   string
	Text   string
	// Record is a record's or declaration's.
	Record *Record[T]
	// Diagnostic is a diagnostic item's.
	Diagnostic *Diagnostic
	// Link is a link item's.
	Link *Link
	// Payload is the item's bytes, for the kinds read no further.
	Payload Payload
}

// Payload is the bytes of an item read no further: a contribution's hold
// its secrets where the reading was asked for them (ReadOptions.Secrets).
// It prints and marshals as its length alone, so an item written to a log
// shows none; in an unexported field, where fmt calls no method, it prints
// as an address, as a Secret does.
type Payload struct {
	held **[]byte
}

func newPayload(b []byte) Payload {
	held := &b
	return Payload{held: &held}
}

// Bytes is the item as the wire carries it; nil for an item read further.
func (p Payload) Bytes() []byte {
	if p.held == nil {
		return nil
	}
	return **p.held
}

func (p Payload) String() string { return fmt.Sprintf("[%d bytes]", len(p.Bytes())) }

// Format writes the length under every verb.
func (p Payload) Format(f fmt.State, _ rune) { _, _ = io.WriteString(f, p.String()) }

// MarshalJSON writes the length, as String gives it.
func (p Payload) MarshalJSON() ([]byte, error) { return []byte(`"` + p.String() + `"`), nil }

// TypedReader reads documents under a schema into a generated reader's
// types.
type TypedReader[T any] struct {
	schema    *Schema
	processor *Processor[T]
	options   ReadOptions
	host      *Host
}

// NewTypedReader is a reader of documents under schema, with
// processor's handlers.
func NewTypedReader[T any](schema *Schema, processor *Processor[T]) *TypedReader[T] {
	return &TypedReader[T]{schema: schema, processor: processor}
}

// WithOptions reads with options.
func (r *TypedReader[T]) WithOptions(options ReadOptions) *TypedReader[T] {
	out := *r
	out.options = options
	return &out
}

// WithHost answers the reading's requests with host.
func (r *TypedReader[T]) WithHost(host *Host) *TypedReader[T] {
	out := *r
	out.host = host
	return &out
}

// Schema is the schema the reader reads under.
func (r *TypedReader[T]) Schema() *Schema { return r.schema }

// Read reads the documents at paths, giving each item to each in stream
// order. It reports whether an error diagnostic was among the items.
func (r *TypedReader[T]) Read(paths []string, each func(Item[T]) error) (bool, error) {
	return r.read(r.options, func(reader *Reader) error {
		for _, path := range paths {
			if err := reader.AddPath(path); err != nil {
				return err
			}
		}
		return nil
	}, each)
}

// ReadSources reads documents held in memory, each shown as its name
// and placed at its Place when it has one.
func (r *TypedReader[T]) ReadSources(sources []Document, each func(Item[T]) error) (bool, error) {
	return r.read(r.options, func(reader *Reader) error {
		for _, source := range sources {
			if err := reader.addDocument(source); err != nil {
				return err
			}
		}
		return nil
	}, each)
}

// Decode types batches a reading wrote earlier (one or more kdlith-wire/1
// batches back to back, as `kdlith vet data --format wire` writes them)
// under the reader's schema, giving each item to each in stream order.
// The items' strings share batches' memory, which must stay unchanged
// while they are in use.
func (r *TypedReader[T]) Decode(batches []byte, each func(Item[T]) error) error {
	s := stream[T]{schema: r.schema, processor: r.processor, each: each, decoder: NewDecoder(r.schema.layout)}
	return s.batch(batches)
}

func (r *TypedReader[T]) read(options ReadOptions, add func(*Reader) error, each func(Item[T]) error) (bool, error) {
	reader, err := r.schema.NewReader(options)
	if err != nil {
		return false, err
	}
	defer reader.Close()
	if err := add(reader); err != nil {
		return false, err
	}
	s := stream[T]{schema: r.schema, processor: r.processor, each: each, decoder: NewDecoder(r.schema.layout)}
	return reader.Read(r.host, s.batch)
}

// stream types the batches of one reading.
type stream[T any] struct {
	schema    *Schema
	processor *Processor[T]
	each      func(Item[T]) error
	decoder   *Decoder
	documents map[uint32]string
	// texts is whether the batch being read carries documents' texts.
	texts bool
	// handlers caches each node's handler for the type it last read.
	handlers []nodeHandler[T]
	// slab is where the next records are allocated from, a block at a
	// time.
	slab []Record[T]
}

// next is a fresh record from the slab.
func (s *stream[T]) next() *Record[T] {
	if len(s.slab) == 0 {
		s.slab = make([]Record[T], 64)
	}
	record := &s.slab[0]
	s.slab = s.slab[1:]
	return record
}

type nodeHandler[T any] struct {
	set     bool
	ty      uint32
	handler *Handler[T]
	fields  []Field
	names   []string
}

func (s *stream[T]) batch(bytes []byte) error {
	for len(bytes) > 0 {
		batch, rest, err := SplitBatch(bytes)
		if err != nil {
			return &Error{Status: StatusDecode, Message: err.Error()}
		}
		if batch.Digest != s.schema.digest {
			return &Error{Status: StatusDigest, Message: fmt.Sprintf(
				"a batch is for schema digest %016x, the reader's schema is %016x", batch.Digest, s.schema.digest)}
		}
		sites := batch.Flags&flagSites != 0
		s.texts = batch.Flags&flagTexts != 0
		if err := batch.Items(func(kind uint64, payload []byte) error {
			item, err := s.item(kind, payload, sites)
			if err != nil {
				return err
			}
			return s.each(item)
		}); err != nil {
			return err
		}
		bytes = rest
	}
	return nil
}

func malformed(err error) error {
	return &Error{Status: StatusDecode, Message: "an item is malformed: " + err.Error()}
}

func (s *stream[T]) item(kind uint64, payload []byte, sites bool) (Item[T], error) {
	item := Item[T]{Kind: kind}
	switch kind {
	case ItemDocument:
		c := Cursor{b: payload}
		item.Source, item.Path = c.u32(), c.str()
		if s.texts {
			c.optStr()
			if c.flag() {
				c.optStr()
				c.str()
			}
			item.Text = c.str()
		}
		if c.err != nil {
			return item, malformed(c.err)
		}
		if s.documents == nil {
			s.documents = map[uint32]string{}
		}
		s.documents[item.Source] = item.Path
	case ItemRecord, ItemDeclaration:
		record, err := s.record(kind, payload, sites)
		if err != nil {
			return item, err
		}
		item.Record = record
	case ItemDiagnostic:
		d, err := parseDiagnostic(payload)
		if err != nil {
			return item, malformed(err)
		}
		item.Diagnostic = d
	case ItemLink:
		link, err := parseLink(payload)
		if err != nil {
			return item, malformed(err)
		}
		item.Link = link
	default:
		item.Payload = newPayload(payload)
	}
	return item, nil
}

func (s *stream[T]) record(kind uint64, payload []byte, sites bool) (*Record[T], error) {
	c := Cursor{b: payload}
	record := s.next()
	var h head
	c.readHead(kind, &h)
	if c.err != nil {
		return nil, malformed(c.err)
	}
	layout := s.schema.layout
	role := RoleRecord
	if kind == ItemDeclaration {
		role = RoleDeclaration
		record.identity = h.identity
		record.Identity = &record.identity
	}
	nodeName := layout.NodeName(h.node)
	typeName := nodeName
	if h.ty != 0 {
		typeName = layout.TypeName(h.ty)
	}
	record.Role, record.Node, record.NodeName, record.TypeName = role, h.id, nodeName, typeName
	record.Span, record.Document = h.span, s.documents[h.id.Source]
	if h.hasSite {
		record.site = h.site
		record.Site = &record.site
	}
	if h.hasParent {
		record.parent = h.parent
		record.Parent = &record.parent
	}
	at := int(h.node)
	if at >= len(s.handlers) {
		s.handlers = append(s.handlers, make([]nodeHandler[T], at+1-len(s.handlers))...)
	}
	cached := &s.handlers[at]
	if !cached.set || cached.ty != h.ty {
		fields := layout.BlockFields(h.node, h.ty)
		*cached = nodeHandler[T]{
			set: true, ty: h.ty, handler: s.processor.handler(role, nodeName, typeName),
			fields: fields, names: fieldNames(fields),
		}
	}
	block := c.rest()
	fields := cached.fields
	if cached.handler == nil {
		record.Err = &MismatchError{Processor: s.processor.Name, Role: role, Type: typeName}
	} else {
		d := s.decoder
		d.Reset()
		f := d.Block(block, cached.names)
		value := cached.handler.Read(&f)
		f.End()
		if d.err != nil {
			record.Err = &MismatchError{Processor: s.processor.Name, Role: role, Type: typeName, Mismatch: d.err}
		} else {
			record.Value = value
		}
	}
	if sites {
		found, err := sitesOf(layout, block, fields)
		if err != nil {
			return nil, malformed(err)
		}
		record.Sites = found
	}
	return record, nil
}

// fieldNames is the names of fields.
func fieldNames(fields []Field) []string {
	names := make([]string, len(fields))
	for i, f := range fields {
		names[i] = f.Name
	}
	return names
}

// sitesOf is the sites a field block's values, their list and map
// elements, and under ReadOptions.ValueSites the values within them,
// carry.
func sitesOf(layout *Layout, block []byte, fields []Field) ([]Site, error) {
	c := Cursor{b: block}
	n := c.count()
	var out []Site
	for at := range n {
		tag, body := c.raw()
		if c.err != nil {
			return nil, c.err
		}
		if tag == tagAbsent {
			continue
		}
		name := "#" + strconv.Itoa(at)
		if at < len(fields) {
			name = fields[at].Name
		}
		if err := sited(layout, tag, body, name, &out); err != nil {
			return nil, err
		}
	}
	extras := c.count()
	for range extras {
		name := c.str()
		tag, body := c.raw()
		if c.err != nil {
			return nil, c.err
		}
		if err := sited(layout, tag, body, name, &out); err != nil {
			return nil, err
		}
	}
	return out, c.err
}

func sited(layout *Layout, tag byte, body []byte, path string, out *[]Site) error {
	if tag == tagSite {
		c := Cursor{b: body}
		at := c.location()
		tag, body = c.raw()
		if c.err != nil {
			return c.err
		}
		*out = append(*out, Site{Path: path, Location: at})
	}
	c := Cursor{b: body}
	switch tag {
	case tagList:
		n := c.count()
		for at := range n {
			tag, body := c.raw()
			if c.err != nil {
				return c.err
			}
			if err := sited(layout, tag, body, path+"."+strconv.Itoa(at), out); err != nil {
				return err
			}
		}
	case tagMap:
		n := c.count()
		for range n {
			ktag, kbody := c.raw()
			for ktag == tagSite && c.err == nil {
				k := Cursor{b: kbody}
				k.skipSite()
				ktag, kbody = k.raw()
			}
			tag, body := c.raw()
			if c.err != nil {
				return c.err
			}
			key := keyLabel(Value{tag: ktag, body: kbody})
			if err := sited(layout, tag, body, path+"."+key, out); err != nil {
				return err
			}
		}
	case tagObject:
		fields := layout.Object(c.u32())
		n := c.count()
		for at := range n {
			tag, body := c.raw()
			if c.err != nil {
				return c.err
			}
			if tag == tagAbsent {
				continue
			}
			name := "#" + strconv.Itoa(at)
			if at < len(fields) {
				name = fields[at].Name
			}
			if err := sited(layout, tag, body, path+"."+name, out); err != nil {
				return err
			}
		}
		extras := c.count()
		for range extras {
			name := c.str()
			tag, body := c.raw()
			if c.err != nil {
				return c.err
			}
			if err := sited(layout, tag, body, path+"."+name, out); err != nil {
				return err
			}
		}
	case tagVariant:
		ty, variant, form := c.u32(), c.count(), c.byte()
		tag, body := c.raw()
		if c.err != nil {
			return c.err
		}
		// A node form spells its discriminator; a scalar is the value.
		if form == 0 {
			path += "." + layout.discriminator(int(ty), variant)
		}
		return sited(layout, tag, body, path, out)
	}
	return c.err
}
