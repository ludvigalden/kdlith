package kdlith

import (
	"encoding/binary"
	"errors"
	"fmt"
	"unsafe"
)

// The kdlith-wire/1 item kinds.
const (
	ItemDocument       = 1
	ItemRecord         = 2
	ItemDeclaration    = 3
	ItemContribution   = 4
	ItemImport         = 5
	ItemPendingBinding = 6
	ItemExpansion      = 7
	ItemDiagnostic     = 8
	ItemScopeComplete  = 9
	ItemResolution     = 10
	ItemSources        = 11
	ItemLink           = 12
)

// The kdlith-wire/1 value tags.
const (
	tagAbsent    = 0
	tagNull      = 1
	tagBool      = 2
	tagNumber    = 3
	tagString    = 4
	tagList      = 5
	tagMap       = 6
	tagReference = 7
	tagAsset     = 8
	tagRaw       = 9
	tagObject    = 10
	tagEnum      = 11
	tagVariant   = 12
	tagSite      = 13
)

// The batch header's flags.
const (
	flagSites   = 1
	flagOrigins = 1 << 1
	flagTexts   = 1 << 3
)

// headerLen is a batch header's size.
const headerLen = 24

// errShort is the failure of reading past the end of the bytes.
var errShort = errors.New("the bytes end inside a value")

// Cursor reads kdlith-wire/1 primitives. Its errors are sticky: after
// the first, every read yields a zero value and Err reports it.
type Cursor struct {
	b   []byte
	at  int
	err error
}

func (c *Cursor) fail(err error) {
	if c.err == nil {
		c.err = err
	}
	c.at = len(c.b)
}

func (c *Cursor) done() bool { return c.at >= len(c.b) }

func (c *Cursor) rest() []byte { return c.b[min(c.at, len(c.b)):] }

func (c *Cursor) byte() byte {
	if c.at >= len(c.b) {
		c.fail(errShort)
		return 0
	}
	b := c.b[c.at]
	c.at++
	return b
}

// uvarint is an unsigned LEB128 integer of at most 64 bits.
func (c *Cursor) uvarint() uint64 {
	if c.at < len(c.b) && c.b[c.at] < 0x80 {
		v := uint64(c.b[c.at])
		c.at++
		return v
	}
	var v uint64
	for shift := uint(0); ; shift += 7 {
		if c.at >= len(c.b) {
			c.fail(errShort)
			return 0
		}
		b := c.b[c.at]
		c.at++
		if shift > 63 || (shift == 63 && b > 1) {
			c.fail(errors.New("an integer exceeds 64 bits"))
			return 0
		}
		v |= uint64(b&0x7f) << shift
		if b < 0x80 {
			return v
		}
	}
}

func (c *Cursor) u32() uint32 {
	v := c.uvarint()
	if v > 0xffffffff {
		c.fail(errors.New("an integer exceeds 32 bits"))
		return 0
	}
	return uint32(v)
}

// count is a length or count that must fit what is left of the bytes, so
// a malformed count never sizes an allocation.
func (c *Cursor) count() int {
	v := c.uvarint()
	if v > uint64(len(c.b)-min(c.at, len(c.b))) {
		c.fail(errShort)
		return 0
	}
	return int(v)
}

func (c *Cursor) take(n int) []byte {
	if n < 0 || n > len(c.b)-c.at {
		c.fail(errShort)
		return nil
	}
	b := c.b[c.at : c.at+n : c.at+n]
	c.at += n
	return b
}

// bytes is a length-prefixed byte string.
func (c *Cursor) bytes() []byte { return c.take(c.count()) }

// str is a length-prefixed string pointing into the cursor's bytes,
// which the collector owns and nothing writes again.
func (c *Cursor) str() string {
	b := c.bytes()
	if len(b) == 0 {
		return ""
	}
	return unsafe.String(&b[0], len(b))
}

func (c *Cursor) optStr() (string, bool) {
	switch c.byte() {
	case 0:
		return "", false
	case 1:
		return c.str(), true
	default:
		c.fail(errors.New("a presence byte is not 0 or 1"))
		return "", false
	}
}

func (c *Cursor) flag() bool {
	switch c.byte() {
	case 0:
		return false
	case 1:
		return true
	default:
		c.fail(errors.New("a presence byte is not 0 or 1"))
		return false
	}
}

func (c *Cursor) fixed64() uint64 {
	b := c.take(8)
	if len(b) < 8 {
		return 0
	}
	return binary.LittleEndian.Uint64(b)
}

func (c *Cursor) strings() []string {
	n := c.count()
	if n == 0 {
		return nil
	}
	out := make([]string, n)
	for i := range out {
		out[i] = c.str()
	}
	return out
}

// raw is one value as written: its tag and its body, sites kept.
func (c *Cursor) raw() (byte, []byte) {
	tag := c.byte()
	return tag, c.bytes()
}

// Batch is one kdlith-wire/1 batch: its header and its items' bytes.
type Batch struct {
	Flags  uint16
	Digest uint64
	Count  uint32
	Body   []byte
}

// SplitBatch reads the batch at the start of b and returns the bytes
// after it.
func SplitBatch(b []byte) (Batch, []byte, error) {
	if len(b) < headerLen {
		return Batch{}, nil, errors.New("the bytes end inside a batch header")
	}
	if string(b[:4]) != "KDLW" {
		return Batch{}, nil, errors.New("a batch does not begin with KDLW")
	}
	if version := binary.LittleEndian.Uint16(b[4:]); version != 1 {
		return Batch{}, nil, fmt.Errorf("batch version %d is not kdlith-wire/1", version)
	}
	n := int(binary.LittleEndian.Uint32(b[12:]))
	if n > len(b)-headerLen {
		return Batch{}, nil, errors.New("the bytes end inside a batch")
	}
	batch := Batch{
		Flags:  binary.LittleEndian.Uint16(b[6:]),
		Count:  binary.LittleEndian.Uint32(b[8:]),
		Digest: binary.LittleEndian.Uint64(b[16:]),
		Body:   b[headerLen : headerLen+n],
	}
	return batch, b[headerLen+n:], nil
}

// Items calls each with every item's kind and payload, in order; an item
// of a kind the caller does not know is passed over by its length.
func (b Batch) Items(each func(kind uint64, payload []byte) error) error {
	c := Cursor{b: b.Body}
	for i := uint32(0); i < b.Count; i++ {
		kind := c.uvarint()
		payload := c.bytes()
		if c.err != nil {
			return c.err
		}
		if err := each(kind, payload); err != nil {
			return err
		}
	}
	if !c.done() {
		return errors.New("a batch holds more bytes than its items")
	}
	return nil
}

// NodeID is a node of a document: its source and its index in it.
type NodeID struct {
	Source uint32
	Index  uint32
}

// Position is a place in a document: its byte offset, line and column.
type Position struct {
	Offset uint32
	Line   uint32
	Column uint32
}

// Location is a span of a document.
type Location struct {
	Source uint32
	Start  Position
	End    Position
}

// Span is a byte span: its start and end offsets.
type Span struct {
	Start uint32
	End   uint32
}

// Identity is what a declaration registers: its domain and its name's
// segments.
type Identity struct {
	Domain string
	Name   []string
}

func (c *Cursor) nodeID() NodeID { return NodeID{Source: c.u32(), Index: c.u32()} }

func (c *Cursor) position() Position {
	return Position{Offset: c.u32(), Line: c.u32(), Column: c.u32()}
}

func (c *Cursor) location() Location {
	return Location{Source: c.u32(), Start: c.position(), End: c.position()}
}

func (c *Cursor) identity() Identity {
	return Identity{Domain: c.str(), Name: c.strings()}
}

// place is an item node's span and site.
func (c *Cursor) place(source uint32) (Span, Location, bool) {
	start := c.u32()
	span := Span{Start: start, End: start + c.u32()}
	switch form := c.byte(); form {
	case 0:
		return span, Location{}, false
	case 1:
		return span, c.location(), true
	case 2:
		line, column := c.u32(), c.u32()
		endLine := line + c.u32()
		endColumn := c.u32()
		return span, Location{
			Source: source,
			Start:  Position{Offset: span.Start, Line: line, Column: column},
			End:    Position{Offset: span.End, Line: endLine, Column: endColumn},
		}, true
	default:
		c.fail(fmt.Errorf("unknown site form %d", form))
		return span, Location{}, false
	}
}

// head is what a record or declaration item holds before its fields,
// held by value so a record can point into its own copy.
type head struct {
	node       uint32
	ty         uint32
	id         NodeID
	origin     uint32
	validation uint8
	span       Span
	site       Location
	hasSite    bool
	parent     NodeID
	hasParent  bool
	identity   Identity
}

// readHead reads a record's or declaration's head into h; the cursor is
// left at its field block.
func (c *Cursor) readHead(kind uint64, h *head) {
	h.node, h.ty, h.id, h.origin, h.validation = c.u32(), c.u32(), c.nodeID(), c.u32(), c.byte()
	h.span, h.site, h.hasSite = c.place(h.id.Source)
	if c.flag() {
		h.parent, h.hasParent = c.nodeID(), true
	}
	if kind == ItemDeclaration {
		h.identity = c.identity()
	}
}

// skipSite steps over the location a site wrapper begins with.
func (c *Cursor) skipSite() {
	for range 7 {
		c.uvarint()
	}
}

// whole is the cursor's bytes as a string sharing them.
func (c *Cursor) whole() string {
	if len(c.b) == 0 {
		return ""
	}
	return unsafe.String(&c.b[0], len(c.b))
}
