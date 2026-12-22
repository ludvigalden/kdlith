package kdlith

import (
	"fmt"
	"strconv"
	"strings"
)

// Mismatch is why a record does not fit the Go type generated for it:
// where in it (field names, list positions and map keys, outermost
// first) and what was wrong there.
type Mismatch struct {
	Path   []string
	Reason string
}

func (m *Mismatch) Error() string {
	if len(m.Path) == 0 {
		return m.Reason
	}
	return strings.Join(m.Path, ".") + ": " + m.Reason
}

// Decoder types the values of one record from its batch, for a
// generated reader that reads it by position. Its first failure is kept;
// every value read after it is a zero value, and each container the
// failure happened in places it under its field, position or key as it
// closes.
type Decoder struct {
	layout *Layout
	err    *Mismatch
}

// NewDecoder is a decoder of values written under layout.
func NewDecoder(layout *Layout) *Decoder { return &Decoder{layout: layout} }

// Err is the decoder's failure, nil when it has none.
func (d *Decoder) Err() error {
	if d.err == nil {
		return nil
	}
	return d.err
}

// Failed says whether the decoder has failed.
func (d *Decoder) Failed() bool { return d.err != nil }

// Reset forgets the decoder's failure, for the next record.
func (d *Decoder) Reset() { d.err = nil }

// Fail records a failure, unless one is recorded.
func (d *Decoder) Fail(format string, args ...any) {
	if d.err == nil {
		d.err = &Mismatch{Reason: fmt.Sprintf(format, args...)}
	}
}

// Clean says the decoder has not failed yet, for a later Within.
func (d *Decoder) Clean() bool { return d.err == nil }

// Within places a failure that happened since clean was taken (see
// Clean) under segment.
func (d *Decoder) Within(clean bool, segment string) {
	if clean && d.err != nil {
		d.err.Path = append(d.err.Path, "")
		copy(d.err.Path[1:], d.err.Path)
		d.err.Path[0] = segment
	}
}

// Try reads with read and reports whether it read without failing; a
// failure it made is dropped. An inline union reads its members so.
func (d *Decoder) Try(read func()) bool {
	if d.err != nil {
		return false
	}
	read()
	if d.err != nil {
		d.err = nil
		return false
	}
	return true
}

// Value is one value of a record, as written: its tag and its body,
// site wrappers removed. Its methods type it; one that does not fit
// fails the decoder and yields a zero value.
type Value struct {
	d    *Decoder
	tag  byte
	body []byte
}

// next reads the next value from c, site wrappers removed.
func (d *Decoder) next(c *Cursor) Value {
	tag, body := c.raw()
	for tag == tagSite && c.err == nil {
		inner := Cursor{b: body}
		inner.skipSite()
		tag, body = inner.raw()
		if inner.err != nil {
			c.fail(inner.err)
		}
	}
	if c.err != nil {
		d.Fail("the wire form is malformed: %v", c.err)
		return Value{d: d}
	}
	return Value{d: d, tag: tag, body: body}
}

func (v Value) live() bool { return v.d != nil && v.d.err == nil }

// IsNull says whether the value is null.
func (v Value) IsNull() bool { return v.tag == tagNull }

// ReadSecret types the value of a sensitivity=secret field with read,
// unless the reading withheld it. A failure read makes quotes neither
// the value nor a key of it.
func ReadSecret[T any](v Value, read func(Value) T) Secret[T] {
	if v.tag == tagString && v.text() == withheldText {
		return Secret[T]{}
	}
	clean := v.d.Clean()
	value := read(v)
	if clean && v.d.Failed() {
		v.d.err = &Mismatch{Reason: "a withheld sensitive value does not fit its type"}
		return Secret[T]{}
	}
	return NewSecret(value)
}

func (v Value) expected(what string) {
	if v.live() {
		v.d.Fail("expected %s, found %s", what, tagName(v.tag))
	}
}

func (v Value) malformed(c *Cursor) bool {
	if c.err != nil {
		v.d.Fail("the wire form is malformed: %v", c.err)
		return true
	}
	return false
}

func tagName(tag byte) string {
	switch tag {
	case tagAbsent:
		return "nothing"
	case tagNull:
		return "null"
	case tagBool:
		return "a bool"
	case tagNumber:
		return "a number"
	case tagString:
		return "a string"
	case tagList:
		return "a list"
	case tagMap:
		return "a map"
	case tagReference:
		return "a reference"
	case tagAsset:
		return "an asset"
	case tagRaw:
		return "raw KDL"
	case tagObject:
		return "an object"
	case tagEnum:
		return "an enum member"
	case tagVariant:
		return "a union variant"
	default:
		return "value tag " + strconv.Itoa(int(tag))
	}
}

// text is a string's or a number's spelling, sharing the batch's bytes.
func (v Value) text() string {
	c := Cursor{b: v.body}
	return c.whole()
}

// String is a string value's text; an enum member written where a
// string type is declared reads as its name.
func (v Value) String() string {
	if !v.live() {
		return ""
	}
	switch v.tag {
	case tagString:
		return v.text()
	case tagEnum:
		c := Cursor{b: v.body}
		ty, at := c.u32(), c.uvarint()
		if !v.malformed(&c) && v.d.layout != nil && int(ty) < len(v.d.layout.Types) {
			if members := v.d.layout.Types[ty].Members; at < uint64(len(members)) {
				return members[at]
			}
		}
	}
	v.expected("a string")
	return ""
}

// Bool is a bool value.
func (v Value) Bool() bool {
	if v.live() && v.tag == tagBool && len(v.body) == 1 {
		return v.body[0] != 0
	}
	v.expected("a bool")
	return false
}

// Int64 is an Integer value: a number in any radix that fits 64 bits.
func (v Value) Int64() int64 {
	if !v.live() {
		return 0
	}
	if v.tag == tagNumber {
		if n, ok := parseInt(v.text()); ok {
			return n
		}
		v.d.Fail("%s is not an Integer", v.text())
		return 0
	}
	v.expected("an Integer")
	return 0
}

// Uint64 is a U64 value.
func (v Value) Uint64() uint64 {
	if !v.live() {
		return 0
	}
	if v.tag == tagNumber {
		if n, ok := parseMagnitude(strings.TrimPrefix(v.text(), "+")); ok {
			return n
		}
		v.d.Fail("%s is not a U64", v.text())
		return 0
	}
	v.expected("a U64")
	return 0
}

// Decimal is a finite number, as spelled.
func (v Value) Decimal() Decimal {
	if !v.live() {
		return ""
	}
	if v.tag == tagNumber {
		switch text := v.text(); text {
		case "#inf", "#-inf", "#nan":
			v.d.Fail("%s is not a finite Decimal", text)
			return ""
		default:
			return Decimal(text)
		}
	}
	v.expected("a Decimal")
	return ""
}

// Member is an enum value's member among members (the enum's members in
// declaration order): by its index, or by its text when it was written
// as a string.
func (v Value) Member(members []string) string {
	if !v.live() {
		return ""
	}
	switch v.tag {
	case tagEnum:
		c := Cursor{b: v.body}
		c.u32()
		at := c.uvarint()
		if v.malformed(&c) {
			return ""
		}
		if at < uint64(len(members)) {
			return members[at]
		}
		v.d.Fail("member %d is out of range", at)
		return ""
	case tagString:
		text := v.text()
		for _, m := range members {
			if m == text {
				return m
			}
		}
		v.d.Fail("%q is not a member", text)
		return ""
	}
	v.expected("a string")
	return ""
}

// UnionVariant is one variant of a union, as a generated reader
// describes it for matching a union written generically.
type UnionVariant struct {
	Discriminator string
	Prefix        *string
	// Accepts reads a value as the variant's type, failing the decoder
	// when it does not fit.
	Accepts func(Value)
}

// Variant is a union value's variant, by its index among variants (the
// union's, in declaration order), and the variant's own value. A union
// written generically is matched as binding matches it: a map of one
// entry by its key, a string's or reference's text by a variant's
// prefix, else the first variant without a prefix that accepts it.
func (v Value) Variant(variants []UnionVariant) (int, Value) {
	if !v.live() {
		return -1, Value{d: v.d}
	}
	text, scalar := "", false
	switch v.tag {
	case tagVariant:
		c := Cursor{b: v.body}
		c.u32()
		at := c.uvarint()
		c.byte()
		inner := v.d.next(&c)
		if v.malformed(&c) || v.d.err != nil {
			return -1, Value{d: v.d}
		}
		if at >= uint64(len(variants)) {
			v.d.Fail("variant %d is out of range", at)
			return -1, Value{d: v.d}
		}
		return int(at), inner
	case tagMap:
		c := Cursor{b: v.body}
		if c.uvarint() == 1 {
			key := v.d.next(&c)
			inner := v.d.next(&c)
			if key.tag == tagString && v.d.err == nil {
				name := key.text()
				for at, variant := range variants {
					if variant.Discriminator == name {
						return at, inner
					}
				}
				v.d.Fail("%s is not a variant", name)
				return -1, Value{d: v.d}
			}
		}
		v.expected("one union variant")
		return -1, Value{d: v.d}
	case tagString:
		text, scalar = v.text(), true
	case tagReference:
		c := Cursor{b: v.body}
		text, scalar = c.reference().Written, true
	case tagNumber, tagBool:
	default:
		v.expected("one union variant")
		return -1, Value{d: v.d}
	}
	if scalar {
		for at, variant := range variants {
			if variant.Prefix != nil && strings.HasPrefix(text, *variant.Prefix) {
				return at, v
			}
		}
	}
	for at, variant := range variants {
		if variant.Prefix == nil && variant.Accepts != nil && v.d.Try(func() { variant.Accepts(v) }) {
			return at, v
		}
	}
	v.expected("one union variant")
	return -1, Value{d: v.d}
}

// Fields is an object value's fields, read by position; one written as
// a map is read by its keys. names is the object's field names, in
// declaration order.
func (v Value) Fields(names []string) Fields {
	if !v.live() {
		return Fields{d: v.d, names: names, done: true}
	}
	switch v.tag {
	case tagObject:
		c := Cursor{b: v.body}
		c.u32()
		return v.d.Block(c.rest(), names)
	case tagMap:
		return v.d.named(v.body, names)
	}
	v.expected("an object")
	return Fields{d: v.d, names: names, done: true}
}

// List is a list value's elements.
func (v Value) List() List {
	if v.live() && v.tag == tagList {
		c := Cursor{b: v.body}
		n := c.count()
		if v.malformed(&c) {
			return List{d: v.d}
		}
		return List{d: v.d, c: c, n: n, clean: true}
	}
	v.expected("a list")
	return List{d: v.d}
}

// Entries is a map value's entries, in order.
func (v Value) Entries() Entries {
	if v.live() && v.tag == tagMap {
		c := Cursor{b: v.body}
		n := c.count()
		if v.malformed(&c) {
			return Entries{d: v.d}
		}
		return Entries{d: v.d, c: c, n: n, clean: true}
	}
	v.expected("a map")
	return Entries{d: v.d}
}

// Ref is a reference value looking up in domain.
func (v Value) Ref(domain string) Ref {
	if !v.live() {
		return Ref{}
	}
	if v.tag != tagReference {
		v.expected("a reference")
		return Ref{}
	}
	c := Cursor{b: v.body}
	r := c.reference()
	if v.malformed(&c) {
		return Ref{}
	}
	if r.Domain != domain {
		v.d.Fail("a reference into %s, not %s", r.Domain, domain)
		return Ref{}
	}
	return r
}

// ValueExpr is any single scalar, kept as bound.
func (v Value) ValueExpr() ValueExpr {
	if !v.live() {
		return ValueExpr{}
	}
	switch v.tag {
	case tagNull:
		return ValueExpr{Kind: ValueNull}
	case tagBool:
		return ValueExpr{Kind: ValueBool, Bool: v.Bool()}
	case tagNumber:
		return ValueExpr{Kind: ValueNumber, Text: v.text()}
	case tagString:
		return ValueExpr{Kind: ValueString, Text: v.text()}
	}
	v.expected("a single scalar")
	return ValueExpr{}
}

// RawKDL is a raw KDL value: the verbatim text of a raw-bound node's
// children block.
func (v Value) RawKDL() RawKDL {
	if !v.live() {
		return RawKDL{}
	}
	if v.tag != tagRaw {
		v.expected("raw KDL")
		return RawKDL{}
	}
	c := Cursor{b: v.body}
	raw := RawKDL{Text: c.str(), Source: c.u32()}
	raw.Span = SourceSpan{Start: c.position(), End: c.position()}
	namespace, _ := c.optStr()
	profile, hasProfile := c.optStr()
	if c.flag() {
		raw.Schema = &RawSchema{Namespace: namespace, Schema: c.str(), Version: c.str(), Digest: c.str()}
		if hasProfile {
			raw.Schema.Profile = &profile
		}
	}
	raw.Document = c.str()
	v.malformed(&c)
	return raw
}

// Asset is a resolved asset value.
func (v Value) Asset() Asset {
	if !v.live() {
		return Asset{}
	}
	if v.tag != tagAsset {
		v.expected("an asset")
		return Asset{}
	}
	c := Cursor{b: v.body}
	a := Asset{Location: c.str(), Source: c.str()}
	if digest, ok := c.optStr(); ok {
		a.Digest = &digest
	}
	state := c.byte()
	if v.malformed(&c) {
		return Asset{}
	}
	if state == 1 {
		v.d.Fail("the asset %s is not resolved", a.Location)
		return Asset{}
	}
	return a
}

// Fields reads a field block: Next yields the declared fields in
// declaration order; End fails on a present field the type does not
// declare.
type Fields struct {
	d     *Decoder
	c     Cursor
	names []string
	n     int
	at    int
	done  bool
	clean bool
	// named holds a block written as a map: each declared field's value
	// by its key.
	named []Value
}

// Block is a record's field block, read under its type's field names.
func (d *Decoder) Block(b []byte, names []string) Fields {
	c := Cursor{b: b}
	n := c.count()
	if c.err != nil {
		d.Fail("the wire form is malformed: %v", c.err)
		return Fields{d: d, names: names, done: true}
	}
	return Fields{d: d, c: c, names: names, n: n, clean: d.err == nil}
}

func (d *Decoder) named(body []byte, names []string) Fields {
	c := Cursor{b: body}
	n := c.count()
	named := make([]Value, len(names))
	for range n {
		key := d.next(&c)
		value := d.next(&c)
		if d.err != nil {
			break
		}
		if key.tag != tagString {
			d.Fail("expected a string, found %s", tagName(key.tag))
			break
		}
		name, found := key.text(), false
		for at, field := range names {
			if field == name && named[at].d == nil {
				named[at], found = value, true
				break
			}
		}
		if !found {
			d.Fail("%s is not a field of the type", name)
			break
		}
	}
	return Fields{d: d, names: names, n: len(names), named: named, clean: d.err == nil}
}

// Next is the next declared field's value; ok is false when the field
// is absent, or the decoder has failed.
func (f *Fields) Next() (Value, bool) {
	if f.d.err != nil {
		return Value{d: f.d}, false
	}
	at := f.at
	f.at++
	if f.named != nil {
		if at < len(f.named) && f.named[at].d != nil {
			return f.named[at], true
		}
		return Value{d: f.d}, false
	}
	if at >= f.n || f.done {
		return Value{d: f.d}, false
	}
	v := f.d.next(&f.c)
	return v, v.tag != tagAbsent
}

// Absent fails the decoder: the field just read is required.
func (f *Fields) Absent() {
	f.d.Fail("required field is absent")
}

// End closes the block: a failure inside it is placed under the field
// it happened in, and a present field the type does not declare fails.
func (f *Fields) End() {
	if f.d.err != nil {
		if f.clean && f.at > 0 && f.at-1 < len(f.names) {
			f.d.Within(true, f.names[f.at-1])
		}
		f.clean = false
		return
	}
	if f.named != nil || f.done {
		return
	}
	for at := f.at; at < f.n; at++ {
		if v := f.d.next(&f.c); v.tag != tagAbsent && f.d.err == nil {
			name := "#" + strconv.Itoa(at)
			if at < len(f.names) {
				name = f.names[at]
			}
			f.d.Fail("%s is not a field of the type", name)
			return
		}
	}
	if extras := f.c.uvarint(); extras > 0 {
		f.d.Fail("%s is not a field of the type", f.c.str())
	}
	if f.c.err != nil {
		f.d.Fail("the wire form is malformed: %v", f.c.err)
	}
}

// List is a list's elements, read in order.
type List struct {
	d     *Decoder
	c     Cursor
	n     int
	at    int
	clean bool
}

// Len is how many elements the list holds.
func (l *List) Len() int { return l.n }

// Next is the next element.
func (l *List) Next() Value {
	if l.d.err != nil || l.at >= l.n {
		return Value{d: l.d}
	}
	l.at++
	return l.d.next(&l.c)
}

// End closes the list: a failure inside it is placed under the
// position it happened at.
func (l *List) End() {
	if l.clean && l.d.err != nil && l.at > 0 {
		l.d.Within(true, strconv.Itoa(l.at-1))
	}
	l.clean = false
}

// Entries is a map's entries, read in order.
type Entries struct {
	d     *Decoder
	c     Cursor
	n     int
	at    int
	key   string
	clean bool
}

// Len is how many entries the map holds.
func (e *Entries) Len() int { return e.n }

// Next is the next entry's key and value.
func (e *Entries) Next() (Value, Value) {
	if e.d.err != nil || e.at >= e.n {
		return Value{d: e.d}, Value{d: e.d}
	}
	e.at++
	key := e.d.next(&e.c)
	e.key = keyLabel(key)
	return key, e.d.next(&e.c)
}

// End closes the map: a failure inside it is placed under the key it
// happened at.
func (e *Entries) End() {
	if e.clean && e.d.err != nil && e.at > 0 {
		e.d.Within(true, e.key)
	}
	e.clean = false
}

func keyLabel(key Value) string {
	switch key.tag {
	case tagString:
		return key.text()
	case tagReference:
		c := Cursor{b: key.body}
		return c.reference().Written
	}
	return ""
}

func (c *Cursor) reference() Ref {
	r := Ref{Domain: c.str(), Name: c.strings(), Written: c.str()}
	if n := c.count(); n > 0 {
		r.Qualifiers = make([]Qualifier, n)
		for i := range r.Qualifiers {
			r.Qualifiers[i] = Qualifier{Name: c.str(), Value: c.str()}
		}
	}
	if context, ok := c.optStr(); ok {
		r.Context = &context
	}
	r.Site = c.location()
	return r
}

// parseInt reads a KDL integer spelling in any radix: an optional sign,
// a 0x, 0o or 0b prefix, digits with underscores between them.
func parseInt(text string) (int64, bool) {
	if n, err := strconv.ParseInt(text, 10, 64); err == nil {
		return n, true
	}
	neg, body := false, text
	if strings.HasPrefix(body, "-") {
		neg, body = true, body[1:]
	} else if strings.HasPrefix(body, "+") {
		body = body[1:]
	}
	magnitude, ok := parseMagnitude(body)
	if !ok {
		return 0, false
	}
	if neg {
		if magnitude > 1<<63 {
			return 0, false
		}
		return -int64(magnitude-1) - 1, true
	}
	if magnitude > 1<<63-1 {
		return 0, false
	}
	return int64(magnitude), true
}

func parseMagnitude(body string) (uint64, bool) {
	base := 10
	switch {
	case strings.HasPrefix(body, "0x"):
		base, body = 16, body[2:]
	case strings.HasPrefix(body, "0o"):
		base, body = 8, body[2:]
	case strings.HasPrefix(body, "0b"):
		base, body = 2, body[2:]
	}
	if body == "" || body[0] == '_' {
		return 0, false
	}
	if strings.IndexByte(body, '_') >= 0 {
		body = strings.ReplaceAll(body, "_", "")
	}
	n, err := strconv.ParseUint(body, base, 64)
	if err != nil {
		return 0, false
	}
	return n, true
}

// Clean says the value's decoder has not failed yet, for a later
// Within.
func (v Value) Clean() bool { return v.live() }

// Within places a failure that happened since clean was taken under
// segment: a union's variant, as its discriminator.
func (v Value) Within(clean bool, segment string) {
	if v.d != nil {
		v.d.Within(clean, segment)
	}
}

// Try reads the value with read and reports whether it fit; a failure
// it made is dropped. An inline union reads its members so.
func (v Value) Try(read func()) bool { return v.d != nil && v.d.Try(read) }

// Expected fails the decoder: the value is not what was expected.
func (v Value) Expected(what string) { v.expected(what) }
