package kdlith

import (
	"errors"
	"fmt"
)

// LinkOutcome is how a reference linked.
type LinkOutcome uint8

// The link outcomes.
const (
	LinkResolved LinkOutcome = iota
	LinkExternal
	LinkUnresolved
	LinkAmbiguous
	LinkUnmetQualifier
	LinkUnknown LinkOutcome = 255
)

func (o LinkOutcome) String() string {
	switch o {
	case LinkResolved:
		return "resolved"
	case LinkExternal:
		return "external"
	case LinkUnresolved:
		return "unresolved"
	case LinkAmbiguous:
		return "ambiguous"
	case LinkUnmetQualifier:
		return "unmet-qualifier"
	default:
		return "unknown"
	}
}

// UnmetQualifier is a qualifier a reference's candidate did not meet.
type UnmetQualifier struct {
	Qualifier string
	Spelled   *string
	Declared  *string
}

// Candidate is a declaration a reference may name.
type Candidate struct {
	Node     NodeID
	Identity Identity
}

// Link is what the link stage made of one reference.
type Link struct {
	// ReferenceType is the reference type's position among the
	// definition's reference types.
	ReferenceType uint32
	Reference     Ref
	Node          *string
	Field         *string
	Key           bool
	Attempt       *string
	Outcome       LinkOutcome
	Unmet         []UnmetQualifier
	Candidates    []Candidate
	Gated         []string
	Mistyped      []string
}

func optString(c *Cursor) *string {
	if s, ok := c.optStr(); ok {
		return &s
	}
	return nil
}

func parseLink(payload []byte) (*Link, error) {
	c := Cursor{b: payload}
	l := &Link{ReferenceType: c.u32(), Reference: c.reference()}
	l.Node, l.Field = optString(&c), optString(&c)
	l.Key = c.flag()
	l.Attempt = optString(&c)
	l.Outcome = LinkOutcome(c.byte())
	if l.Outcome == LinkUnmetQualifier {
		n := c.count()
		l.Unmet = make([]UnmetQualifier, n)
		for i := range l.Unmet {
			l.Unmet[i] = UnmetQualifier{Qualifier: c.str(), Spelled: optString(&c), Declared: optString(&c)}
		}
	}
	if n := c.count(); n > 0 {
		l.Candidates = make([]Candidate, n)
		for i := range l.Candidates {
			l.Candidates[i] = Candidate{Node: c.nodeID(), Identity: c.identity()}
		}
	}
	l.Gated, l.Mistyped = c.strings(), c.strings()
	if c.err != nil {
		return nil, c.err
	}
	return l, nil
}

// Reading is a typed reading collected whole and linked: its items in
// stream order, and the link each of its references made, so a reference
// a record holds resolves to the declaration it names.
type Reading[T any] struct {
	Items []Item[T]
	// Documents is each document's path, by its source.
	Documents map[uint32]string
	// Diagnostics is the reading's diagnostics, in stream order.
	Diagnostics []Diagnostic
	// Failed says whether an error diagnostic was among the items.
	Failed bool
	links  []*Link
	// sites is each link by the site its reference was bound at.
	sites        map[Location][]*Link
	declarations map[NodeID]*Record[T]
}

// Collect reads the documents at paths whole, linked: the reader's
// options with Links on.
func (r *TypedReader[T]) Collect(paths []string) (*Reading[T], error) {
	reading := newReading[T]()
	options := r.options
	options.Links = true
	failed, err := r.read(options, func(reader *Reader) error {
		for _, path := range paths {
			if err := reader.AddPath(path); err != nil {
				return err
			}
		}
		return nil
	}, reading.add)
	reading.Failed = failed
	return reading, err
}

// CollectSources reads documents held in memory whole, linked.
func (r *TypedReader[T]) CollectSources(sources []Document) (*Reading[T], error) {
	reading := newReading[T]()
	options := r.options
	options.Links = true
	failed, err := r.read(options, func(reader *Reader) error {
		for _, source := range sources {
			if err := reader.AddSource(source.Name, source.Text); err != nil {
				return err
			}
		}
		return nil
	}, reading.add)
	reading.Failed = failed
	return reading, err
}

func newReading[T any]() *Reading[T] {
	return &Reading[T]{
		Documents:    map[uint32]string{},
		sites:        map[Location][]*Link{},
		declarations: map[NodeID]*Record[T]{},
	}
}

func (r *Reading[T]) add(item Item[T]) error {
	switch {
	case item.Kind == ItemDocument:
		r.Documents[item.Source] = item.Path
	case item.Diagnostic != nil:
		r.Diagnostics = append(r.Diagnostics, *item.Diagnostic)
	case item.Link != nil:
		r.links = append(r.links, item.Link)
		site := item.Link.Reference.Site
		r.sites[site] = append(r.sites[site], item.Link)
		return nil
	case item.Record != nil && item.Record.Role == RoleDeclaration:
		r.declarations[item.Record.Node] = item.Record
	}
	r.Items = append(r.Items, item)
	return nil
}

// Links is every link the reading made, in the order made.
func (r *Reading[T]) Links() []*Link { return r.links }

// Records is every record and declaration of the reading, in stream
// order.
func (r *Reading[T]) Records() []*Record[T] {
	var out []*Record[T]
	for _, item := range r.Items {
		if item.Record != nil {
			out = append(out, item.Record)
		}
	}
	return out
}

// LinkOf is the link the reading made for ref: found by the site it was
// bound at and what it names.
func (r *Reading[T]) LinkOf(ref Ref) *Link {
	for _, link := range r.sites[ref.Site] {
		if link.Reference.Domain == ref.Domain && equalStrings(link.Reference.Name, ref.Name) &&
			equalQualifiers(link.Reference.Qualifiers, ref.Qualifiers) {
			return link
		}
	}
	return nil
}

func equalStrings(a, b []string) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

func equalQualifiers(a, b []Qualifier) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

// Why a reference does not resolve to a declaration.
var (
	// ErrNotLinkedHere: the reading made no link for the reference.
	ErrNotLinkedHere = errors.New("kdlith: the reading made no link for the reference")
	// ErrExternal: the reference linked as external; the reading holds
	// no declaration for it.
	ErrExternal = errors.New("kdlith: the reference resolved external")
	// ErrNotOfType: the declaration is not read as the type asked for.
	ErrNotOfType = errors.New("kdlith: the declaration is not of the type asked for")
)

// LinkError is a reference that did not resolve: its link's outcome and
// the namespaces that hid a match.
type LinkError struct {
	Outcome LinkOutcome
	Gated   []string
}

func (e *LinkError) Error() string {
	return fmt.Sprintf("kdlith: the reference is %s", e.Outcome)
}

// Resolve is the declaration ref resolved to.
func (r *Reading[T]) Resolve(ref Ref) (*Record[T], error) {
	link := r.LinkOf(ref)
	if link == nil {
		return nil, ErrNotLinkedHere
	}
	switch {
	case link.Outcome == LinkResolved && len(link.Candidates) == 1:
	case link.Outcome == LinkExternal:
		return nil, ErrExternal
	default:
		return nil, &LinkError{Outcome: link.Outcome, Gated: link.Gated}
	}
	record, ok := r.declarations[link.Candidates[0].Node]
	if !ok {
		return nil, ErrNotOfType
	}
	return record, nil
}

// ResolveAs is the declaration ref resolved to, read as D: one of the
// types the generated reader's items read as.
func ResolveAs[D any, T any](r *Reading[T], ref Ref) (D, error) {
	var zero D
	record, err := r.Resolve(ref)
	if err != nil {
		return zero, err
	}
	if record.Err != nil {
		return zero, record.Err
	}
	value, ok := any(record.Value).(D)
	if !ok {
		return zero, ErrNotOfType
	}
	return value, nil
}
