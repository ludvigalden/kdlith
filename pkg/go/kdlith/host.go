package kdlith

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"sort"
	"strings"
)

// The kdlith-callbacks/1 request kinds.
const (
	RequestLocate        = 1
	RequestRead          = 2
	RequestStat          = 3
	RequestList          = 4
	RequestHandler       = 5
	RequestValue         = 6
	RequestContributions = 7
)

// The kdlith-callbacks/1 answer statuses.
const (
	answerOK       = 0
	answerNotFound = 1
	answerError    = 2
	answerOutside  = 3
)

// Host answers what a reading asks of its host: the files it reads,
// under ReadOptions.HostFS, from FS, or from the operating system when
// FS is nil; the context handlers its schema names, from Handlers; and
// computed defaults, under ReadOptions.HostValues, from Value. A
// request it has no answer for is answered as the core answers one no
// host serves: LOCATE keeps the path as given, anything else fails.
// CONTRIBUTIONS requests (a host's own contribution resolver) are not
// served yet.
type Host struct {
	// FS is where file requests are answered from. Paths are slash
	// separated; a leading slash is the root of FS. Nil: the operating
	// system's files. Where FS implements fs.ReadLinkFS (os.DirFS
	// does), its links are resolved as the operating system's are, and
	// an import through a link out of FS is refused (KDLITH-LOC002).
	FS fs.FS
	// Handlers are the context handlers the host answers, by name; a
	// schema opened for the host names them in SchemaSource.Handlers.
	Handlers map[string]HandlerFunc
	// Value answers an absent computed default.
	Value ValueFunc
}

// HandlerFunc answers a HANDLER request: the effects on the context the
// handler's control node passes on.
type HandlerFunc func(HandlerRequest) ([]Effect, error)

// HandlerRequest is a context control's call of a host handler.
type HandlerRequest struct {
	Handler string
	Node    string
	// Children is the effects' target: the node's children, else its
	// following siblings.
	Children bool
	Fields   OrderedMap[string, any]
	Context  OrderedMap[string, any]
}

// Effect is one effect of a handler on its target's context: set a slot
// to a value, remove a slot, or clear a namespace.
type Effect struct {
	op    byte
	name  string
	value any
}

// SetSlot sets slot to value (a value as Any reads one: nil, bool,
// Number, string, []any or OrderedMap[string, any]).
func SetSlot(slot string, value any) Effect { return Effect{op: 0, name: slot, value: value} }

// RemoveSlot removes slot.
func RemoveSlot(slot string) Effect { return Effect{op: 1, name: slot} }

// ClearNamespace clears every slot of namespace.
func ClearNamespace(namespace string) Effect { return Effect{op: 2, name: namespace} }

// ValueFunc answers a VALUE request: the computed default's value.
type ValueFunc func(ValueRequest) (any, error)

// Sensitivity is how sensitive a computed field's value is.
type Sensitivity uint8

// The sensitivities.
const (
	SensitivityNone Sensitivity = iota
	SensitivitySecret
	SensitivityReference
)

// Provider is a provider a computed default's dependencies name.
type Provider struct {
	ID      string
	TTL     *uint64
	Command []string
}

// ValueRequest is an absent computed default asked of the host.
type ValueRequest struct {
	Document     string
	Site         Location
	Node         string
	Field        string
	Type         string
	Sensitivity  Sensitivity
	Dependencies []string
	Providers    []Provider
	Context      OrderedMap[string, any]
}

// Number is a number as a generic value holds it: its spelling.
type Number string

// answer is one answer to a request.
type answer struct {
	status int32
	body   []byte
}

func failed(err error) answer { return answer{status: answerError, body: []byte(err.Error())} }

func missing(err error) answer {
	if errors.Is(err, fs.ErrNotExist) {
		return answer{status: answerNotFound}
	}
	return failed(err)
}

// serve answers the request of kind with payload.
func (h *Host) serve(kind uint64, payload []byte, files bool) answer {
	switch kind {
	case RequestLocate, RequestRead, RequestStat, RequestList:
		if !files {
			break
		}
		if h != nil && h.FS != nil {
			return fsAnswer(h.FS, kind, payload)
		}
		return osAnswer(kind, payload)
	case RequestHandler:
		if h != nil && h.Handlers != nil {
			return h.handler(payload)
		}
	case RequestValue:
		if h != nil && h.Value != nil {
			return h.value(payload)
		}
	}
	if kind == RequestLocate {
		return answer{status: answerOK, body: payload}
	}
	return answer{status: answerError, body: fmt.Appendf(nil, "the host answers no request %d", kind)}
}

func putUvarint(b []byte, v uint64) []byte {
	for v >= 0x80 {
		b = append(b, byte(v)|0x80)
		v >>= 7
	}
	return append(b, byte(v))
}

func putStr(b []byte, s string) []byte {
	return append(putUvarint(b, uint64(len(s))), s...)
}

// osAnswer answers a file request from the operating system's files.
func osAnswer(kind uint64, payload []byte) answer {
	c := Cursor{b: payload}
	name := c.str()
	switch kind {
	case RequestLocate:
		if c.err != nil {
			return failed(c.err)
		}
		abs, err := filepath.Abs(name)
		if err != nil {
			return failed(err)
		}
		real, err := filepath.EvalSymlinks(abs)
		if err != nil {
			return missing(err)
		}
		return answer{body: putStr(nil, real)}
	case RequestRead:
		limit := c.uvarint()
		if c.err != nil {
			return failed(c.err)
		}
		file, err := os.Open(name)
		if err != nil {
			return missing(err)
		}
		defer func() { _ = file.Close() }()
		return readAnswer(file, limit)
	case RequestStat:
		if c.err != nil {
			return failed(c.err)
		}
		info, err := os.Stat(name)
		if err != nil {
			return missing(err)
		}
		return statAnswer(info)
	default:
		if c.err != nil {
			return failed(c.err)
		}
		entries, err := os.ReadDir(name)
		if err != nil {
			return missing(err)
		}
		return listAnswer(entries)
	}
}

func readAnswer(r io.Reader, limit uint64) answer {
	if limit > 0 {
		r = io.LimitReader(r, int64(min(limit, 1<<62)))
	}
	body, err := io.ReadAll(r)
	if err != nil {
		return failed(err)
	}
	return answer{body: body}
}

func statAnswer(info fs.FileInfo) answer {
	kind := byte(3)
	switch {
	case info.Mode().IsRegular():
		kind = 1
	case info.IsDir():
		kind = 2
	}
	return answer{body: putUvarint([]byte{kind}, uint64(info.Size())+1)}
}

func listAnswer(entries []fs.DirEntry) answer {
	sort.Slice(entries, func(i, j int) bool { return entries[i].Name() < entries[j].Name() })
	body := putUvarint(nil, uint64(len(entries)))
	for _, entry := range entries {
		kind := byte(4)
		switch mode := entry.Type(); {
		case mode&fs.ModeSymlink != 0:
			kind = 3
		case mode.IsRegular():
			kind = 1
		case mode.IsDir():
			kind = 2
		}
		body = putStr(body, entry.Name())
		body = append(body, kind)
	}
	return answer{body: body}
}

// fsName is a request's path as an fs.FS names it: cleaned, without its
// leading slash; the root is ".".
func fsName(name string) (string, bool) {
	name = path.Clean("/" + filepath.ToSlash(name))
	name = strings.TrimPrefix(name, "/")
	if name == "" {
		name = "."
	}
	return name, fs.ValidPath(name)
}

// errOutside is a link of an fs.FS leading out of it.
var errOutside = errors.New("a link leads out of the file system")

// realFS is name with every link of fsys resolved, as LOCATE answers
// the operating system's real path: a link whose target is absolute
// or climbs above the root of fsys leads out of it (errOutside), so a
// reading confines its imports to an fs.FS as it does to a directory.
func realFS(fsys fs.ReadLinkFS, name string) (string, error) {
	var real []string
	pending := strings.Split(name, "/")
	for hops := 0; len(pending) > 0; {
		segment := pending[0]
		pending = pending[1:]
		switch segment {
		case "", ".":
			continue
		case "..":
			if len(real) == 0 {
				return "", fmt.Errorf("%s: %w", name, errOutside)
			}
			real = real[:len(real)-1]
			continue
		}
		candidate := path.Join(append(real, segment)...)
		info, err := fsys.Lstat(candidate)
		if err != nil {
			return "", err
		}
		if info.Mode()&fs.ModeSymlink == 0 {
			real = append(real, segment)
			continue
		}
		if hops++; hops > 40 {
			return "", fmt.Errorf("%s: too many links", name)
		}
		target, err := fsys.ReadLink(candidate)
		if err != nil {
			return "", err
		}
		target = filepath.ToSlash(target)
		if path.IsAbs(target) {
			return "", fmt.Errorf("%s: %w", name, errOutside)
		}
		pending = append(strings.Split(target, "/"), pending...)
	}
	if len(real) == 0 {
		return ".", nil
	}
	return path.Join(real...), nil
}

// fsAnswer answers a file request from fsys: a path is relative to its
// root, and LOCATE answers the path cleaned, from the root.
func fsAnswer(fsys fs.FS, kind uint64, payload []byte) answer {
	c := Cursor{b: payload}
	given := c.str()
	limit := uint64(0)
	if kind == RequestRead {
		limit = c.uvarint()
	}
	if c.err != nil {
		return failed(c.err)
	}
	name, ok := fsName(given)
	if !ok {
		return answer{status: answerNotFound}
	}
	switch kind {
	case RequestLocate:
		if links, ok := fsys.(fs.ReadLinkFS); ok {
			real, err := realFS(links, name)
			if err != nil {
				if errors.Is(err, errOutside) {
					return answer{status: answerOutside, body: []byte(err.Error())}
				}
				return missing(err)
			}
			name = real
		}
		if _, err := fs.Stat(fsys, name); err != nil {
			return missing(err)
		}
		if name == "." {
			return answer{body: putStr(nil, "/")}
		}
		return answer{body: putStr(nil, "/"+name)}
	case RequestRead:
		file, err := fsys.Open(name)
		if err != nil {
			return missing(err)
		}
		defer func() { _ = file.Close() }()
		return readAnswer(file, limit)
	case RequestStat:
		info, err := fs.Stat(fsys, name)
		if err != nil {
			return missing(err)
		}
		return statAnswer(info)
	default:
		entries, err := fs.ReadDir(fsys, name)
		if err != nil {
			return missing(err)
		}
		return listAnswer(entries)
	}
}

func (h *Host) handler(payload []byte) answer {
	c := Cursor{b: payload}
	req := HandlerRequest{Handler: c.str(), Node: c.str(), Children: c.byte() != 0}
	var err error
	if req.Fields, err = c.anyMap(); err != nil {
		return failed(err)
	}
	if req.Context, err = c.anyMap(); err != nil {
		return failed(err)
	}
	if c.err != nil {
		return failed(c.err)
	}
	fn, ok := h.Handlers[req.Handler]
	if !ok {
		return failed(fmt.Errorf("the host has no handler %s", req.Handler))
	}
	effects, err := fn(req)
	if err != nil {
		return failed(err)
	}
	body := putUvarint(nil, uint64(len(effects)))
	for _, effect := range effects {
		body = append(body, effect.op)
		body = putStr(body, effect.name)
		if effect.op == 0 {
			if body, err = putAny(body, effect.value); err != nil {
				return failed(err)
			}
		}
	}
	return answer{body: body}
}

func (h *Host) value(payload []byte) answer {
	c := Cursor{b: payload}
	req := ValueRequest{Document: c.str(), Site: c.location(), Node: c.str(), Field: c.str(), Type: c.str()}
	req.Sensitivity = Sensitivity(c.byte())
	req.Dependencies = c.strings()
	if n := c.count(); n > 0 {
		req.Providers = make([]Provider, n)
		for i := range req.Providers {
			p := Provider{ID: c.str()}
			if c.flag() {
				ttl := c.uvarint()
				p.TTL = &ttl
			}
			p.Command = c.strings()
			req.Providers[i] = p
		}
	}
	var err error
	if req.Context, err = c.anyMap(); err != nil {
		return failed(err)
	}
	if c.err != nil {
		return failed(c.err)
	}
	value, err := h.Value(req)
	if err != nil {
		return failed(err)
	}
	body, err := putAny(nil, value)
	if err != nil {
		return failed(err)
	}
	return answer{body: body}
}

func (c *Cursor) anyMap() (OrderedMap[string, any], error) {
	n := c.count()
	if n == 0 {
		return nil, c.err
	}
	out := make(OrderedMap[string, any], 0, n)
	for range n {
		name := c.str()
		tag, body := c.raw()
		if c.err != nil {
			return nil, c.err
		}
		value, err := anyOf(tag, body)
		if err != nil {
			return nil, err
		}
		out = append(out, Entry[string, any]{Key: name, Value: value})
	}
	return out, c.err
}

// anyOf is a generic value: nil, bool, Number, string, []any,
// OrderedMap[string, any], Ref, Asset or RawKDL.
func anyOf(tag byte, body []byte) (any, error) {
	c := Cursor{b: body}
	var out any
	switch tag {
	case tagNull:
		return nil, nil
	case tagBool:
		out = c.byte() != 0
	case tagNumber:
		out = Number(c.whole())
	case tagString:
		out = c.whole()
	case tagList:
		n := c.count()
		items := make([]any, 0, n)
		for range n {
			tag, body := c.raw()
			if c.err != nil {
				return nil, c.err
			}
			item, err := anyOf(tag, body)
			if err != nil {
				return nil, err
			}
			items = append(items, item)
		}
		out = items
	case tagMap:
		n := c.count()
		entries := make(OrderedMap[string, any], 0, n)
		for range n {
			ktag, kbody := c.raw()
			vtag, vbody := c.raw()
			if c.err != nil {
				return nil, c.err
			}
			key, err := anyOf(ktag, kbody)
			if err != nil {
				return nil, err
			}
			var name string
			switch k := key.(type) {
			case string:
				name = k
			case Ref:
				name = k.Written
			default:
				return nil, errors.New("a map key is not a string")
			}
			value, err := anyOf(vtag, vbody)
			if err != nil {
				return nil, err
			}
			entries = append(entries, Entry[string, any]{Key: name, Value: value})
		}
		out = entries
	case tagReference:
		out = c.reference()
	case tagSite:
		c.skipSite()
		tag, body := c.raw()
		if c.err != nil {
			return nil, c.err
		}
		return anyOf(tag, body)
	case tagAsset, tagRaw:
		d := &Decoder{}
		v := Value{d: d, tag: tag, body: body}
		if tag == tagAsset {
			out = v.Asset()
		} else {
			out = v.RawKDL()
		}
		return out, d.Err()
	default:
		return nil, fmt.Errorf("a generic value has %s", tagName(tag))
	}
	return out, c.err
}

// putAny writes a generic value: nil, bool, Number, string, a []any or
// an OrderedMap[string, any] of such values.
func putAny(b []byte, value any) ([]byte, error) {
	var tag byte
	var body []byte
	switch v := value.(type) {
	case nil:
		tag = tagNull
	case bool:
		tag = tagBool
		if v {
			body = []byte{1}
		} else {
			body = []byte{0}
		}
	case Number:
		tag, body = tagNumber, []byte(v)
	case string:
		tag, body = tagString, []byte(v)
	case []any:
		tag = tagList
		body = putUvarint(nil, uint64(len(v)))
		for _, item := range v {
			var err error
			if body, err = putAny(body, item); err != nil {
				return nil, err
			}
		}
	case OrderedMap[string, any]:
		tag = tagMap
		body = putUvarint(nil, uint64(len(v)))
		for _, entry := range v {
			body = append(body, tagString)
			body = putStr(body, entry.Key)
			var err error
			if body, err = putAny(body, entry.Value); err != nil {
				return nil, err
			}
		}
	default:
		return nil, fmt.Errorf("kdlith: a host cannot answer a value of type %T", value)
	}
	b = append(b, tag)
	b = putUvarint(b, uint64(len(body)))
	return append(b, body...), nil
}
