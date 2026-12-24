package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"

	"github.com/ludvigalden/kdlith/pkg/go/kdlith"
)

// outcome is one typed reading, as the scenarios compare it: a line per
// record, declaration and diagnostic, and each record's sites.
type outcome struct {
	lines       []string
	sites       [][]kdlith.Site
	failed      bool
	diagnostics []*kdlith.Diagnostic
}

// line is a record's or declaration's canonical line: its role, node,
// type and value as JSON, the form the Rust oracle prints for the same
// record read by the static reader.
func line[T any](record *kdlith.Record[T]) (string, error) {
	if record.Err != nil {
		return fmt.Sprintf("mismatch %s %s %v", record.NodeName, record.TypeName, record.Err), nil
	}
	value, err := kdlith.Marshal(record.Value)
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("%s %s %s %s", record.Role, record.NodeName, record.TypeName, value), nil
}

func readTyped[T any](typed *kdlith.TypedReader[T], r *run) (*outcome, error) {
	out := &outcome{}
	options := r.options
	host := kdlith.Host{}
	if r.host != nil {
		host = *r.host
	}
	switch r.form {
	case "host-os":
		options.HostFS = true
	case "host-fs":
		// The fs.FS is the scenario's directory: a named source under it
		// is named by its path in the FS.
		options.HostFS = true
		host.FS = os.DirFS(".")
		if r.wrapFS != nil {
			host.FS = r.wrapFS(host.FS)
		}
		cwd, err := os.Getwd()
		if err != nil {
			return nil, err
		}
		options.Sources = append([]kdlith.NamedSource(nil), options.Sources...)
		for i, named := range options.Sources {
			rel, err := filepath.Rel(cwd, named.Dir)
			if err != nil || strings.HasPrefix(rel, "..") {
				return nil, fmt.Errorf("the named source %s is outside the scenario's directory", named.Name)
			}
			options.Sources[i].Dir = "/" + filepath.ToSlash(rel)
		}
	}
	typed = typed.WithOptions(options).WithHost(&host)
	texts := 0
	each := func(item kdlith.Item[T]) error {
		switch {
		case item.Kind == kdlith.ItemDocument && r.Texts:
			want, err := os.ReadFile(item.Path)
			if err != nil {
				return err
			}
			if item.Text != string(want) {
				return fmt.Errorf("%s: the document item's text is not its file's", item.Path)
			}
			texts++
		case item.Record != nil:
			text, err := line(item.Record)
			if err != nil {
				return err
			}
			out.lines = append(out.lines, text)
			out.sites = append(out.sites, item.Record.Sites)
		case item.Diagnostic != nil:
			out.lines = append(out.lines, "diagnostic "+item.Diagnostic.Code)
			out.diagnostics = append(out.diagnostics, item.Diagnostic)
		}
		return nil
	}
	var err error
	if r.form == "memory" {
		var docs []kdlith.Document
		for _, entry := range r.Entries {
			text, readErr := os.ReadFile(entry)
			if readErr != nil {
				return nil, readErr
			}
			// Each entry placed as a file of its own directory, so an
			// import beside it resolves as it does from the disk.
			docs = append(docs, kdlith.Document{Name: entry, Text: string(text), Place: &kdlith.Place{Dir: filepath.Dir(entry)}})
		}
		out.failed, err = typed.ReadSources(docs, each)
	} else {
		out.failed, err = typed.Read(r.Entries, each)
	}
	if err == nil && r.Texts && texts == 0 {
		return nil, fmt.Errorf("%s: no document item carried a text", r.form)
	}
	return out, err
}

// copyFields is the copy-fields context handler, as the CLI's built-in
// makes it: a set of each field's slot to the field's value.
func copyFields(request kdlith.HandlerRequest) ([]kdlith.Effect, error) {
	effects := make([]kdlith.Effect, 0, len(request.Fields))
	for _, field := range request.Fields {
		effects = append(effects, kdlith.SetSlot(field.Key, field.Value))
	}
	return effects, nil
}

// secretsTyped reads the entries once as they are and once with
// ReadOptions.Secrets: a line per secret a record holds, its path and
// either that it is withheld or its value, and the record as it prints
// and marshals, which shows no secret either way.
func secretsTyped[T any](typed *kdlith.TypedReader[T], r *run) ([]string, error) {
	var lines []string
	for _, handed := range []bool{false, true} {
		options := r.options
		options.Secrets = handed
		how := "withheld"
		if handed {
			how = "handed"
		}
		_, err := typed.WithOptions(options).Read(r.Entries, func(item kdlith.Item[T]) error {
			if item.Kind == kdlith.ItemContribution {
				if bytes.Contains(item.Payload.Bytes(), []byte("sk-1")) != handed {
					return fmt.Errorf("a contribution's payload read %s", how)
				}
				marshaled, err := json.Marshal(item)
				if err != nil {
					return err
				}
				if text := string(marshaled); !strings.Contains(text, " bytes]") {
					return fmt.Errorf("a contribution marshals its payload: %s", text)
				}
				hidden := struct{ held any }{item}
				for _, verb := range []string{"%v", "%+v", "%#v", "%s", "%q", "%d", "%x"} {
					for _, value := range []any{item, item.Payload, hidden} {
						printed := fmt.Sprintf(verb, value)
						if strings.Contains(printed, "sk-1") || strings.Contains(printed, "736b2d31") || strings.Contains(printed, "115 107 45 49") {
							return fmt.Errorf("a contribution prints its secret under %s: %s", verb, printed)
						}
					}
				}
			}
			if item.Record == nil {
				if item.Diagnostic != nil {
					lines = append(lines, how+" diagnostic "+item.Diagnostic.Code+" "+*item.Diagnostic.Message)
				}
				return nil
			}
			if item.Record.Err != nil {
				var mismatch *kdlith.MismatchError
				if !errors.As(item.Record.Err, &mismatch) || mismatch.Mismatch == nil {
					return item.Record.Err
				}
				lines = append(lines, how+" mismatch "+mismatch.Mismatch.Error())
				return nil
			}
			text, err := line(item.Record)
			if err != nil {
				return err
			}
			lines = append(lines, how+" "+text)
			held, err := secretsOf(reflect.ValueOf(item.Record.Value), "")
			if err != nil {
				return err
			}
			for _, one := range held {
				lines = append(lines, how+" "+one)
			}
			// fmt calls no method of what an unexported field holds.
			hidden := struct{ held any }{item.Record.Value}
			for _, verb := range []string{"%v", "%+v", "%#v", "%s", "%q", "%d", "%x", "%p", "%w"} {
				for _, value := range []any{item.Record.Value, hidden} {
					if printed := fmt.Sprintf(verb, value); strings.Contains(printed, "sk-1") || strings.Contains(printed, "736b2d31") {
						return fmt.Errorf("a record prints its secret under %s: %s", verb, printed)
					}
				}
			}
			return nil
		})
		if err != nil {
			return nil, err
		}
	}
	return lines, nil
}

// secretsOf finds the secrets a record's value holds, in field order.
func secretsOf(v reflect.Value, path string) ([]string, error) {
	for v.Kind() == reflect.Pointer || v.Kind() == reflect.Interface {
		if v.IsNil() {
			return nil, nil
		}
		v = v.Elem()
	}
	if secret, ok := v.Interface().(interface{ Withheld() bool }); ok {
		if secret.Withheld() {
			return []string{path + " withheld"}, nil
		}
		text, err := kdlith.Marshal(v.MethodByName("Value").Call(nil)[0].Interface())
		if err != nil {
			return nil, err
		}
		return []string{fmt.Sprintf("%s holds %s", path, text)}, nil
	}
	var out []string
	add := func(v reflect.Value, name string) error {
		held, err := secretsOf(v, strings.TrimPrefix(path+"."+name, "."))
		out = append(out, held...)
		return err
	}
	switch v.Kind() {
	case reflect.Struct:
		for i := range v.NumField() {
			name, _, _ := strings.Cut(v.Type().Field(i).Tag.Get("json"), ",")
			if err := add(v.Field(i), name); err != nil {
				return nil, err
			}
		}
	case reflect.Slice:
		for i := range v.Len() {
			if err := add(v.Index(i), fmt.Sprint(i)); err != nil {
				return nil, err
			}
		}
	}
	return out, nil
}

// secretsCase reads the entries with their secrets withheld and handed
// over, and judges what each secret field then holds.
func (r *run) secretsCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	schema, err := p.open()
	if err != nil {
		return fmt.Errorf("open: %w", err)
	}
	defer schema.Close()
	lines, err := p.secrets(schema, r)
	if err != nil {
		return err
	}
	return r.golden("secrets", lines)
}

func (r *run) handlers() {
	if len(r.Handlers) == 0 {
		return
	}
	if r.host == nil {
		r.host = &kdlith.Host{}
	}
	r.host.Handlers = map[string]kdlith.HandlerFunc{}
	for _, name := range r.Handlers {
		if name == "copy-fields" {
			r.host.Handlers[name] = copyFields
		}
	}
}

// typedCase reads the entries in every form; each form's lines must be
// the golden, and with Sites each record's sites the CLI's.
func (r *run) typedCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	schema, err := p.open()
	if err != nil {
		return fmt.Errorf("open: %w", err)
	}
	defer schema.Close()
	if schema.Digest() != p.digest {
		return fmt.Errorf("the schema opened to %016x, the package was generated against %016x", schema.Digest(), p.digest)
	}
	r.handlers()
	forms := r.Forms
	if len(forms) == 0 {
		forms = []string{"disk", "host-os", "host-fs", "memory"}
	}
	var first *outcome
	for _, form := range forms {
		r.form = form
		out, err := p.typed(schema, r)
		if err != nil {
			return fmt.Errorf("%s: read: %w", form, err)
		}
		if err := r.golden(form, out.lines); err != nil {
			return err
		}
		if err := r.judgeRendered(form, out.diagnostics); err != nil {
			return err
		}
		if first == nil {
			first = out
		}
	}
	if r.Expect.Failed != nil && first.failed != *r.Expect.Failed {
		return fmt.Errorf("the reading failed=%v; the scenario expects %v", first.failed, *r.Expect.Failed)
	}
	if r.Sites || r.ValueSites {
		return r.judgeSites(first.sites)
	}
	return nil
}

func collectTyped[T any](typed *kdlith.TypedReader[T], r *run) ([]string, error) {
	reading, err := typed.WithOptions(r.options).Collect(r.Entries)
	if err != nil {
		return nil, err
	}
	var lines []string
	for _, record := range reading.Records() {
		for _, ref := range refsOf(reflect.ValueOf(record.Value)) {
			lines = append(lines, resolution(reading, record.NodeName, ref))
		}
	}
	for _, diagnostic := range reading.Diagnostics {
		lines = append(lines, "diagnostic "+diagnostic.Code)
	}
	if err := judgeLinks(r, reading.Links()); err != nil {
		return nil, err
	}
	return lines, nil
}

func resolution[T any](reading *kdlith.Reading[T], node string, ref kdlith.Ref) string {
	head := fmt.Sprintf("ref %s %s:%s", node, ref.Domain, ref.Written)
	target, err := reading.Resolve(ref)
	switch {
	case errors.Is(err, kdlith.ErrNotLinkedHere):
		return head + " not linked here"
	case err != nil:
		return head + " error " + err.Error()
	}
	value, err := kdlith.Marshal(target.Value)
	if err != nil {
		return head + " error " + err.Error()
	}
	return fmt.Sprintf("%s -> %s %s %s", head, target.NodeName, target.TypeName, value)
}

// refsOf finds the references a record's value holds, in field order.
func refsOf(v reflect.Value) []kdlith.Ref {
	var out []kdlith.Ref
	var walk func(reflect.Value)
	walk = func(v reflect.Value) {
		switch v.Kind() {
		case reflect.Interface, reflect.Pointer:
			if !v.IsNil() {
				walk(v.Elem())
			}
		case reflect.Struct:
			if ref, ok := v.Interface().(kdlith.Ref); ok {
				out = append(out, ref)
				return
			}
			for i := range v.NumField() {
				if v.Type().Field(i).IsExported() {
					walk(v.Field(i))
				}
			}
		case reflect.Slice, reflect.Array:
			for i := range v.Len() {
				walk(v.Index(i))
			}
		case reflect.Map:
			for _, key := range v.MapKeys() {
				walk(v.MapIndex(key))
			}
		}
	}
	walk(v)
	return out
}

// collectCase reads the entries whole and resolves every reference
// the records hold against the reading's links.
func (r *run) collectCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	schema, err := p.open()
	if err != nil {
		return fmt.Errorf("open: %w", err)
	}
	defer schema.Close()
	lines, err := p.collect(schema, r)
	if err != nil {
		return err
	}
	return r.golden("resolutions", lines)
}

// digestCase: a schema compiled to another digest than the host expects
// is refused when it opens, and a package's reader refuses a schema of
// another digest than its types were generated against.
func (r *run) digestCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	core, err := kdlith.Load()
	if err != nil {
		return err
	}
	source := p.source()
	source.Digest = p.digest ^ 1
	source.CheckDigest = true
	if _, err := core.OpenSchema(source); err == nil || kdlith.StatusOf(err) != kdlith.StatusDigest {
		return fmt.Errorf("another digest opened: %v", err)
	} else if !strings.Contains(err.Error(), fmt.Sprintf("%016x", p.digest)) {
		return fmt.Errorf("the refusal does not name the compiled digest: %v", err)
	}
	// Any other package's schema, under this package's reader.
	for name, other := range packages {
		if name == r.Package || other.digest == p.digest {
			continue
		}
		schema, err := other.open()
		if err != nil {
			return fmt.Errorf("open %s: %w", name, err)
		}
		_, err = p.typed(schema, r)
		schema.Close()
		return r.expectError(err)
	}
	return fmt.Errorf("no other package to refuse")
}

// coreCase loads the core the way the scenario says and judges the
// load against the expectation.
func (r *run) coreCase() error {
	empty, err := os.MkdirTemp("", "kdlith-go-path")
	if err != nil {
		return err
	}
	defer func() { _ = os.RemoveAll(empty) }()
	switch r.Core {
	case "path":
		// The kdlith under test, alone on PATH.
		if err := os.Symlink(r.kdlith, empty+"/kdlith"); err != nil {
			return err
		}
		must(os.Unsetenv(kdlith.CoreEnv))
		must(os.Setenv("PATH", empty))
		core, err := kdlith.Load()
		if err != nil {
			return err
		}
		want, err := corePath(r.kdlith)
		if err != nil {
			return err
		}
		if core.Path() != want || core.ABIVersion() != kdlith.ABIVersion {
			return fmt.Errorf("loaded %s (ABI %d); kdlith core path names %s", core.Path(), core.ABIVersion(), want)
		}
		p, err := r.pkg()
		if err != nil {
			return err
		}
		schema, err := p.open()
		if err != nil {
			return err
		}
		schema.Close()
		return nil
	case "missing":
		must(os.Unsetenv(kdlith.CoreEnv))
		must(os.Setenv("PATH", empty))
	case "absent":
		must(os.Setenv(kdlith.CoreEnv, empty+"/libkdlith.so"))
	case "abi":
		if r.fakeABI == "" {
			return fmt.Errorf("the lane built no library of another ABI version (--go-fake-abi)")
		}
		must(os.Setenv(kdlith.CoreEnv, r.fakeABI))
	default:
		return fmt.Errorf("unknown core %q", r.Core)
	}
	_, err = kdlith.Load()
	if err := r.expectError(err); err != nil {
		return err
	}
	// A generated package's opening says the same.
	p, perr := r.pkg()
	if perr != nil {
		return perr
	}
	_, err = p.open()
	return r.expectError(err)
}

// failingFS refuses every file.
type failingFS struct{}

func (failingFS) Open(name string) (fs.File, error) {
	return nil, &fs.PathError{Op: "open", Path: name, Err: errors.New("the host refuses to read")}
}

// hostErrorCase reads through a host whose files all fail: the entry
// cannot be read, and the reading reports it as an error diagnostic.
func (r *run) hostErrorCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	schema, err := p.open()
	if err != nil {
		return err
	}
	defer schema.Close()
	r.host = &kdlith.Host{FS: failingFS{}}
	r.form = "host-fs-failing"
	r.options.HostFS = true
	out, err := p.typed(schema, r)
	if err != nil {
		return fmt.Errorf("read: %w", err)
	}
	if r.Expect.Failed != nil && out.failed != *r.Expect.Failed {
		return fmt.Errorf("the reading failed=%v; the scenario expects %v", out.failed, *r.Expect.Failed)
	}
	for _, diagnostic := range out.diagnostics {
		if strings.Contains(diagnostic.Text(), r.Expect.DiagnosticContains) {
			return nil
		}
	}
	return fmt.Errorf("no diagnostic contains %q: %v", r.Expect.DiagnosticContains, out.lines)
}

// linkEscapeCase reads entries that import through a link leaving the
// scenario's tree, from the core's own files and through the host's,
// from the operating system and from an fs.FS: every form reads what
// the core's own files read, the import refused with the diagnostic the
// scenario names and the reading failed.
func (r *run) linkEscapeCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	schema, err := p.open()
	if err != nil {
		return err
	}
	defer schema.Close()
	forms := r.Forms
	if len(forms) == 0 {
		forms = []string{"disk", "host-os", "host-fs"}
	}
	var first *outcome
	for _, form := range forms {
		r.form = form
		out, err := p.typed(schema, r)
		if err != nil {
			return fmt.Errorf("%s: read: %w", form, err)
		}
		if !out.failed {
			return fmt.Errorf("%s: the reading did not fail: %v", form, out.lines)
		}
		if !slices.Contains(out.lines, "diagnostic "+r.Expect.DiagnosticContains) {
			return fmt.Errorf("%s: no diagnostic %s: %v", form, r.Expect.DiagnosticContains, out.lines)
		}
		if first == nil {
			first = out
		} else if !slices.Equal(out.lines, first.lines) {
			return fmt.Errorf("%s read %v, %s read %v", form, out.lines, forms[0], first.lines)
		}
	}
	return nil
}

// handlerErrorCase answers a HANDLER request with an error: the reading
// ends with the host's status and reason.
func (r *run) handlerErrorCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	schema, err := p.open()
	if err != nil {
		return err
	}
	defer schema.Close()
	r.host = &kdlith.Host{Handlers: map[string]kdlith.HandlerFunc{}}
	for _, name := range r.Handlers {
		r.host.Handlers[name] = func(kdlith.HandlerRequest) ([]kdlith.Effect, error) {
			return nil, errors.New("the host refuses to handle " + name)
		}
	}
	r.form = "disk"
	_, err = p.typed(schema, r)
	return r.expectError(err)
}

// must stops the scenario on an environment the process cannot set.
func must(err error) {
	if err != nil {
		panic(err)
	}
}

// staleUseCase: a package generated against one version of a used
// schema, whose extern package was generated from another, opens its
// schema, and its reader refuses it, naming the use.
func (r *run) staleUseCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	schema, err := p.open()
	if err != nil {
		return fmt.Errorf("open: %w", err)
	}
	defer schema.Close()
	r.form = "disk"
	_, err = p.typed(schema, r)
	return r.expectError(err)
}
