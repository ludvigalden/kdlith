package kdlith

import (
	"bytes"
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"slices"
	"strconv"
	"strings"
)

// Decimal is a finite number, kept as spelled.
type Decimal string

// Float is the decimal as the closest float64.
func (d Decimal) Float() (float64, error) { return strconv.ParseFloat(string(d), 64) }

// Nullable is a value of a nullable<T> type: null, or a value.
type Nullable[T any] struct {
	Valid bool
	Value T
}

// Null is the null of a nullable<T>.
func Null[T any]() Nullable[T] { return Nullable[T]{} }

// NonNull is a nullable<T> holding value.
func NonNull[T any](value T) Nullable[T] { return Nullable[T]{Valid: true, Value: value} }

// MarshalJSON writes null, or the value.
func (n Nullable[T]) MarshalJSON() ([]byte, error) {
	if !n.Valid {
		return []byte("null"), nil
	}
	return marshal(n.Value)
}

// withheldText is what a reading gives in place of a secret it
// withholds, and what a Secret writes itself as.
const withheldText = "[redacted]"

// Secret is a sensitivity=secret field: its value where the reading was
// asked for secrets (ReadOptions.Secrets), else withheld, as its zero
// value is. It prints and marshals as "[redacted]" either way, so a
// record written to a log shows no secret; a document's value spelled
// just so reads as withheld.
//
// It is not comparable with ==. fmt calls no method of a value in an
// unexported field and prints what it is made of, two pointers here, so
// no secret either.
type Secret[T any] struct {
	_    [0]func()
	held **T
}

// NewSecret is a secret holding value.
func NewSecret[T any](value T) Secret[T] {
	held := &value
	return Secret[T]{held: &held}
}

// Value is the secret's value; ok is false where it was withheld.
func (s Secret[T]) Value() (value T, ok bool) {
	if s.held == nil {
		return value, false
	}
	return **s.held, true
}

// Withheld says whether the reading withheld the value.
func (s Secret[T]) Withheld() bool { return s.held == nil }

func (s Secret[T]) String() string { return withheldText }

// Format writes "[redacted]" under every verb.
func (s Secret[T]) Format(f fmt.State, _ rune) { _, _ = io.WriteString(f, withheldText) }

// MarshalJSON writes "[redacted]".
func (s Secret[T]) MarshalJSON() ([]byte, error) { return []byte(`"` + withheldText + `"`), nil }

// Entry is one entry of an ordered map.
type Entry[K, V any] struct {
	Key   K
	Value V
}

// OrderedMap is an ordered-map<K, V>, or a map whose keys a Go map
// cannot hold: its entries in the order the document wrote them.
type OrderedMap[K, V any] []Entry[K, V]

// MarshalJSON writes the entries as one object, in order; each key must
// write as a JSON string.
func (m OrderedMap[K, V]) MarshalJSON() ([]byte, error) {
	var out bytes.Buffer
	out.WriteByte('{')
	for i, entry := range m {
		if i > 0 {
			out.WriteByte(',')
		}
		key, err := marshal(entry.Key)
		if err != nil {
			return nil, err
		}
		if len(key) == 0 || key[0] != '"' {
			return nil, errors.New("kdlith: an ordered map's key does not write as a string")
		}
		out.Write(key)
		out.WriteByte(':')
		value, err := marshal(entry.Value)
		if err != nil {
			return nil, err
		}
		out.Write(value)
	}
	out.WriteByte('}')
	return out.Bytes(), nil
}

// Qualifier is one qualifier of a reference, by name.
type Qualifier struct {
	Name  string
	Value string
}

// Ref is a reference to a declaration: the domain it looks up in, the
// name it names, as the document wrote it, and where. A reading resolves
// it against its declarations (see Reading.Resolve).
type Ref struct {
	Domain     string
	Name       []string
	Written    string
	Qualifiers []Qualifier
	Context    *string
	Site       Location
}

// MarshalJSON writes the reference as the document wrote it.
func (r Ref) MarshalJSON() ([]byte, error) { return marshal(r.Written) }

// ValueKind is what a ValueExpr holds.
type ValueKind uint8

// The kinds of ValueExpr.
const (
	ValueNull ValueKind = iota
	ValueBool
	ValueNumber
	ValueString
)

func (k ValueKind) String() string {
	switch k {
	case ValueBool:
		return "bool"
	case ValueNumber:
		return "number"
	case ValueString:
		return "string"
	default:
		return "null"
	}
}

// ValueExpr is any single scalar, kept as bound: a number keeps its
// spelling in Text.
type ValueExpr struct {
	Kind ValueKind
	Bool bool
	Text string
}

// MarshalJSON writes the scalar as {"kind": ..., "value": ...}.
func (v ValueExpr) MarshalJSON() ([]byte, error) {
	switch v.Kind {
	case ValueBool:
		return []byte(`{"kind":"bool","value":` + strconv.FormatBool(v.Bool) + `}`), nil
	case ValueNumber, ValueString:
		text, err := marshal(v.Text)
		if err != nil {
			return nil, err
		}
		return []byte(`{"kind":"` + v.Kind.String() + `","value":` + string(text) + `}`), nil
	default:
		return []byte(`{"kind":"null"}`), nil
	}
}

// SourceSpan is a span of a document by both of its positions.
type SourceSpan struct {
	Start Position `json:"start"`
	End   Position `json:"end"`
}

// MarshalJSON writes each position as {"offset", "line", "column"}.
func (p Position) MarshalJSON() ([]byte, error) {
	return []byte(`{"offset":` + strconv.FormatUint(uint64(p.Offset), 10) +
		`,"line":` + strconv.FormatUint(uint64(p.Line), 10) +
		`,"column":` + strconv.FormatUint(uint64(p.Column), 10) + `}`), nil
}

// RawSchema is the used schema a validating reading read a raw subtree
// with.
type RawSchema struct {
	Namespace string  `json:"namespace"`
	Schema    string  `json:"schema"`
	Version   string  `json:"version"`
	Profile   *string `json:"profile,omitempty"`
	Digest    string  `json:"digest"`
}

// RawKDL is the verbatim KDL of a raw-bound node's children block,
// between its braces, with where it sits in the host document.
type RawKDL struct {
	Text   string     `json:"text"`
	Span   SourceSpan `json:"span"`
	Schema *RawSchema `json:"schema,omitempty"`
	// Source is the host document's source; Document its path as the
	// reading showed it.
	Source   uint32 `json:"-"`
	Document string `json:"-"`
}

// Asset is a resolved asset: its location in its source (empty for the
// local one), and its content digest when its type records one.
type Asset struct {
	Location string  `json:"location"`
	Source   string  `json:"source"`
	Digest   *string `json:"digest,omitempty"`
}

// marshal is json.Marshal without HTML escaping, as kdlith's own JSON
// writes strings.
func marshal(v any) ([]byte, error) {
	var out bytes.Buffer
	encoder := json.NewEncoder(&out)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(v); err != nil {
		return nil, err
	}
	return bytes.TrimSuffix(out.Bytes(), []byte("\n")), nil
}

// Marshal is v as JSON, strings written as kdlith writes them (no HTML
// escaping): the form a generated type's MarshalJSON writes.
func Marshal(v any) ([]byte, error) { return marshal(v) }

// MarshalVariant is a union's variant as JSON: {"discriminator": value}.
func MarshalVariant(discriminator string, value any) ([]byte, error) {
	key, err := marshal(discriminator)
	if err != nil {
		return nil, err
	}
	inner, err := marshal(value)
	if err != nil {
		return nil, err
	}
	out := make([]byte, 0, len(key)+len(inner)+3)
	out = append(out, '{')
	out = append(out, key...)
	out = append(out, ':')
	out = append(out, inner...)
	return append(out, '}'), nil
}

// Prefix is a union variant's prefix, for a generated variant table.
func Prefix(text string) *string { return &text }

// SortByKey sorts m's entries by key, as compare orders keys: a
// generated reader sorts a map<K, V> keyed by references so, the order
// the Rust reader's BTreeMap holds them in.
func SortByKey[K, V any](m OrderedMap[K, V], compare func(a, b K) int) {
	slices.SortStableFunc(m, func(a, b Entry[K, V]) int { return compare(a.Key, b.Key) })
}

// CompareRef orders references as the Rust reader does: by domain, the
// name's segments, the spelling, the qualifiers, the context, and the
// site.
func CompareRef(a, b Ref) int {
	if c := strings.Compare(a.Domain, b.Domain); c != 0 {
		return c
	}
	if c := slices.Compare(a.Name, b.Name); c != 0 {
		return c
	}
	if c := strings.Compare(a.Written, b.Written); c != 0 {
		return c
	}
	if c := slices.CompareFunc(a.Qualifiers, b.Qualifiers, func(x, y Qualifier) int {
		if c := strings.Compare(x.Name, y.Name); c != 0 {
			return c
		}
		return strings.Compare(x.Value, y.Value)
	}); c != 0 {
		return c
	}
	switch {
	case a.Context == nil && b.Context != nil:
		return -1
	case a.Context != nil && b.Context == nil:
		return 1
	case a.Context != nil:
		if c := strings.Compare(*a.Context, *b.Context); c != 0 {
			return c
		}
	}
	return compareLocation(a.Site, b.Site)
}

func compareLocation(a, b Location) int {
	if c := cmp.Compare(a.Source, b.Source); c != 0 {
		return c
	}
	if c := comparePosition(a.Start, b.Start); c != 0 {
		return c
	}
	return comparePosition(a.End, b.End)
}

func comparePosition(a, b Position) int {
	if c := cmp.Compare(a.Offset, b.Offset); c != 0 {
		return c
	}
	if c := cmp.Compare(a.Line, b.Line); c != 0 {
		return c
	}
	return cmp.Compare(a.Column, b.Column)
}
