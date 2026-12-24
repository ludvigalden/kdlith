package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"strings"

	"github.com/ludvigalden/kdlith/pkg/go/kdlith"
)

// scenario is a go.json manifest: one reading, or one refusal, through
// a generated package.
type scenario struct {
	Description string `json:"description"`
	// Case is typed (records compared with a golden in every form),
	// gc (the typed case read again and again while the collector runs
	// and the stack moves around every call into the core), collect
	// (references resolved across the reading), secrets (what each secret
	// field holds, withheld and handed over), values (absent computed
	// defaults answered by the host), digest, core, host-error,
	// handler-error, link-escape (an import through a link out of the
	// tree, refused alike in every form) or stale-use (a package whose
	// extern package was generated from another version of the used
	// schema, refused by its reader).
	Case    string `json:"case"`
	Package string `json:"package"`
	// Dir is the directory, under the suite, the entries are named from
	// and the scenario runs in.
	Dir     string   `json:"dir"`
	Entries []string `json:"entries"`
	// Links are links planted in a scratch copy of Dir, which the
	// scenario then runs in: each name in the copy points to the
	// absolute path of a file under the suite (the corpus holds no
	// links).
	Links map[string]string `json:"links"`
	// Sources are NAME=DIR named sources, DIR under the suite.
	Sources []string `json:"sources"`
	// Schema is the schema's entry document under the suite, and
	// SchemaEntries its other entries, for the CLI the sites and links
	// are judged against.
	Schema        string   `json:"schema"`
	SchemaEntries []string `json:"schema-entries"`
	Handlers      []string `json:"handlers"`
	// Sites judges every record's sites against the CLI's.
	Sites bool `json:"sites"`
	// ValueSites judges them, those of the values within a value among
	// them, read with ReadOptions.ValueSites.
	ValueSites bool `json:"value-sites"`
	// Texts reads with ReadOptions.Texts and requires every document
	// item's text to be its file's.
	Texts bool `json:"texts"`
	// Local reads with ReadOptions.Local: no reference is linked across
	// the reading.
	Local bool `json:"local"`
	// Forms are the ways the typed case reads: disk (the core's own
	// files), host-os (every file through the host, from the operating
	// system), host-fs (through the host, from an fs.FS of the scenario
	// directory) and memory (the entries held in memory, each placed as a
	// file of its own directory). All four when
	// empty.
	Forms []string `json:"forms"`
	// Golden is the file, under the suite, the case's lines must equal.
	Golden string `json:"golden"`
	// Values is the key=value file, in Dir, the values case answers from.
	Values string `json:"values"`
	// Core is what the core case loads: path (KDLITH_CORE unset, the
	// kdlith on PATH asked), missing (neither), absent (KDLITH_CORE
	// naming no file) or abi (a library of another kdlith-abi version).
	Core   string `json:"core"`
	Expect expect `json:"expect"`
}

type expect struct {
	Status             *int   `json:"status"`
	MessageContains    string `json:"message-contains"`
	Failed             *bool  `json:"failed"`
	DiagnosticContains string `json:"diagnostic-contains"`
	// Rendered is a CLI scenario's golden of standard error, under the
	// suite, the reading's diagnostics must render as in every form.
	Rendered string `json:"rendered"`
}

// run is one scenario's run in its own process.
type run struct {
	scenario
	suite   string
	kdlith  string
	fakeABI string
	options kdlith.ReadOptions
	host    *kdlith.Host
	form    string
	// wrapFS wraps the host-fs form's fs.FS, when set.
	wrapFS func(fs.FS) fs.FS
	// scratch is the copy of Dir the links are planted in, when any.
	scratch string
	// blessed is set once the golden is written, so the forms after the
	// first are judged against it.
	blessed bool
}

func load(suite, name string) (scenario, error) {
	var s scenario
	text, err := os.ReadFile(filepath.Join(suite, name, "go.json"))
	if err != nil {
		return s, err
	}
	decoder := json.NewDecoder(bytes.NewReader(text))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&s); err != nil {
		return s, fmt.Errorf("%s/go.json: %w", name, err)
	}
	return s, nil
}

// child runs one scenario: suite, name, kdlith, fake ABI library.
func child(args []string) int {
	if len(args) != 4 {
		fmt.Println("kdlith-go: --go-scenario SUITE NAME KDLITH FAKE-ABI")
		return 2
	}
	r := &run{suite: args[0], kdlith: args[2], fakeABI: args[3]}
	s, err := load(r.suite, args[1])
	if err != nil {
		fmt.Println(err)
		return 1
	}
	r.scenario = s
	defer func() {
		if r.scratch != "" {
			_ = os.RemoveAll(r.scratch)
		}
	}()
	if err := r.prepare(); err != nil {
		fmt.Println(err)
		return 1
	}
	if err := r.dispatch(); err != nil {
		fmt.Println(err)
		return 1
	}
	return 0
}

// prepare points the process at the core the case wants, and moves to
// the scenario's directory.
func (r *run) prepare() error {
	if len(r.Links) > 0 {
		if err := r.plant(); err != nil {
			return err
		}
	} else if r.Dir != "" {
		if err := os.Chdir(filepath.Join(r.suite, r.Dir)); err != nil {
			return err
		}
	}
	for _, named := range r.Sources {
		name, dir, ok := strings.Cut(named, "=")
		if !ok {
			return fmt.Errorf("source %q is not NAME=DIR", named)
		}
		r.options.Sources = append(r.options.Sources, kdlith.NamedSource{Name: name, Dir: filepath.Join(r.suite, dir)})
	}
	r.options.Sites = r.Sites
	r.options.ValueSites = r.ValueSites
	r.options.Texts = r.Texts
	r.options.Local = r.Local
	if r.Case == "core" {
		return nil
	}
	lib, err := corePath(r.kdlith)
	if err != nil {
		return err
	}
	return os.Setenv(kdlith.CoreEnv, lib)
}

// plant copies Dir to a scratch directory, plants the scenario's links
// in it and moves there.
func (r *run) plant() error {
	scratch, err := os.MkdirTemp("", "kdlith-go-links-")
	if err != nil {
		return err
	}
	r.scratch = scratch
	root := filepath.Join(scratch, "tree")
	if err := os.CopyFS(root, os.DirFS(filepath.Join(r.suite, r.Dir))); err != nil {
		return err
	}
	for name, target := range r.Links {
		target, err := filepath.Abs(filepath.Join(r.suite, target))
		if err != nil {
			return err
		}
		if err := os.Symlink(target, filepath.Join(root, name)); err != nil {
			return err
		}
	}
	return os.Chdir(root)
}

func corePath(kdlithBin string) (string, error) {
	var stderr bytes.Buffer
	cmd := exec.Command(kdlithBin, "core", "path")
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		return "", fmt.Errorf("%s core path: %v: %s", kdlithBin, err, stderr.String())
	}
	return strings.TrimSpace(string(out)), nil
}

func (r *run) pkg() (pkg, error) {
	p, ok := packages[r.Package]
	if !ok {
		return p, fmt.Errorf("no generated package %q", r.Package)
	}
	return p, nil
}

func (r *run) dispatch() error {
	switch r.Case {
	case "typed":
		return r.typedCase()
	case "gc":
		return r.gcCase()
	case "collect":
		return r.collectCase()
	case "secrets":
		return r.secretsCase()
	case "values":
		return r.valuesCase()
	case "digest":
		return r.digestCase()
	case "core":
		return r.coreCase()
	case "host-error":
		return r.hostErrorCase()
	case "handler-error":
		return r.handlerErrorCase()
	case "link-escape":
		return r.linkEscapeCase()
	case "stale-use":
		return r.staleUseCase()
	}
	return fmt.Errorf("unknown case %q", r.Case)
}

// golden compares lines with the scenario's golden; KDLITH_GO_BLESS=1
// writes the golden instead.
func (r *run) golden(what string, lines []string) error {
	text := strings.Join(lines, "\n") + "\n"
	path := filepath.Join(r.suite, r.Golden)
	if os.Getenv("KDLITH_GO_BLESS") == "1" && !r.blessed {
		r.blessed = true
		return os.WriteFile(path, []byte(text), 0o644)
	}
	want, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	if string(want) == text {
		return nil
	}
	return fmt.Errorf("%s differs from %s\n%s", what, r.Golden, diff(string(want), text))
}

// diff names the first line that differs.
func diff(want, got string) string {
	w, g := strings.Split(want, "\n"), strings.Split(got, "\n")
	for i := 0; i < len(w) || i < len(g); i++ {
		var a, b string
		if i < len(w) {
			a = w[i]
		}
		if i < len(g) {
			b = g[i]
		}
		if a != b {
			return fmt.Sprintf("line %d:\n  golden %s\n  read   %s", i+1, a, b)
		}
	}
	return ""
}

// expectError judges a refusal against the scenario's expect.
func (r *run) expectError(err error) error {
	if err == nil {
		return fmt.Errorf("no error; the scenario expects one")
	}
	if r.Expect.Status != nil && int(kdlith.StatusOf(err)) != *r.Expect.Status {
		return fmt.Errorf("status %d (%v); the scenario expects %d", kdlith.StatusOf(err), err, *r.Expect.Status)
	}
	if r.Expect.MessageContains != "" && !strings.Contains(err.Error(), r.Expect.MessageContains) {
		return fmt.Errorf("error %q does not contain %q", err.Error(), r.Expect.MessageContains)
	}
	return nil
}
