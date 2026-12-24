package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"

	"github.com/ludvigalden/kdlith/pkg/go/kdlith"
)

// cliItem is one item of `kdlith inspect wire`, the Rust decoding of
// the batches `vet data --format wire` writes: the oracle the Go
// reading's sites and links are judged against.
type cliItem struct {
	Item string          `json:"item"`
	Data json.RawMessage `json:"data"`
}

type cliSite struct {
	Path   string    `json:"path"`
	Source uint32    `json:"source"`
	Span   [2]uint32 `json:"span"`
	Line   uint32    `json:"line"`
	Column uint32    `json:"column"`
}

type cliLink struct {
	Reference struct {
		Domain  string `json:"domain"`
		Written string `json:"written"`
	} `json:"reference"`
	Node       *string `json:"node"`
	Field      *string `json:"field"`
	Outcome    string  `json:"outcome"`
	Candidates []struct {
		Node struct {
			Source uint32 `json:"source"`
			Index  uint32 `json:"index"`
		} `json:"node"`
	} `json:"candidates"`
}

// cli reads the scenario's entries with the kdlith under test, the
// batches carrying include, and decodes them with it.
func (r *run) cli(include string) ([]cliItem, error) {
	schema := filepath.Join(r.suite, r.Schema)
	var common []string
	for _, named := range r.Sources {
		name, dir, _ := strings.Cut(named, "=")
		common = append(common, "--source", name+"="+filepath.Join(r.suite, dir))
	}
	for _, handler := range r.Handlers {
		common = append(common, "--handler", handler)
	}
	args := append([]string{"vet", "data", "--schema", schema, "--format", "wire", "--include", include}, common...)
	args = append(args, r.Entries...)
	var batches, stderr bytes.Buffer
	vet := exec.Command(r.kdlith, args...)
	vet.Stdout, vet.Stderr = &batches, &stderr
	// A reading with error diagnostics exits 1 and still writes its
	// batches.
	if err := vet.Run(); err != nil && batches.Len() == 0 {
		return nil, fmt.Errorf("kdlith vet data: %v: %s", err, stderr.String())
	}
	inspect := exec.Command(r.kdlith, append([]string{"inspect", "wire", "--schema", schema}, common...)...)
	inspect.Stdin = &batches
	stderr.Reset()
	inspect.Stderr = &stderr
	out, err := inspect.Output()
	if err != nil {
		return nil, fmt.Errorf("kdlith inspect wire: %v: %s", err, stderr.String())
	}
	var items []cliItem
	scanner := bufio.NewScanner(bytes.NewReader(out))
	scanner.Buffer(nil, 1<<26)
	for scanner.Scan() {
		var item cliItem
		if err := json.Unmarshal(scanner.Bytes(), &item); err != nil {
			return nil, err
		}
		items = append(items, item)
	}
	return items, scanner.Err()
}

// judgeSites requires every record's sites, in order, to be the ones
// the CLI decodes for it.
func (r *run) judgeSites(sites [][]kdlith.Site) error {
	include := "sites"
	if r.ValueSites {
		include = "value-sites"
	}
	items, err := r.cli(include)
	if err != nil {
		return err
	}
	var want [][]cliSite
	for _, item := range items {
		if item.Item != "record" && item.Item != "declaration" {
			continue
		}
		var data struct {
			Sites []cliSite `json:"sites"`
		}
		if err := json.Unmarshal(item.Data, &data); err != nil {
			return err
		}
		want = append(want, data.Sites)
	}
	if len(want) != len(sites) {
		return fmt.Errorf("the CLI reads %d records, the Go reader %d", len(want), len(sites))
	}
	total := 0
	for i := range want {
		if len(want[i]) != len(sites[i]) {
			return fmt.Errorf("record %d: the CLI has %d sites, the Go reader %d: %v", i, len(want[i]), len(sites[i]), sites[i])
		}
		for j, w := range want[i] {
			g := sites[i][j]
			got := cliSite{Path: g.Path, Source: g.Source, Span: [2]uint32{g.Start.Offset, g.End.Offset}, Line: g.Start.Line, Column: g.Start.Column}
			if got != w {
				return fmt.Errorf("record %d site %d: the CLI has %+v, the Go reader %+v", i, j, w, got)
			}
			total++
		}
	}
	if total == 0 {
		return fmt.Errorf("no record has a site")
	}
	return nil
}

// judgeLinks requires the reading's links to be the CLI's, in order:
// each reference, its outcome and the nodes it resolves to.
func judgeLinks(r *run, links []*kdlith.Link) error {
	items, err := r.cli("links")
	if err != nil {
		return err
	}
	var want []string
	for _, item := range items {
		if item.Item != "link" {
			continue
		}
		var link cliLink
		if err := json.Unmarshal(item.Data, &link); err != nil {
			return err
		}
		text := fmt.Sprintf("%s:%s %s", link.Reference.Domain, link.Reference.Written, link.Outcome)
		for _, candidate := range link.Candidates {
			text += fmt.Sprintf(" %d/%d", candidate.Node.Source, candidate.Node.Index)
		}
		want = append(want, text)
	}
	var got []string
	for _, link := range links {
		text := fmt.Sprintf("%s:%s %s", link.Reference.Domain, link.Reference.Written, link.Outcome)
		for _, candidate := range link.Candidates {
			text += fmt.Sprintf(" %d/%d", candidate.Node.Source, candidate.Node.Index)
		}
		got = append(got, text)
	}
	if len(want) == 0 {
		return fmt.Errorf("the CLI reads no link")
	}
	if strings.Join(want, "\n") != strings.Join(got, "\n") {
		return fmt.Errorf("links differ from the CLI's\n  cli %q\n  go  %q", want, got)
	}
	return nil
}

// debugList spells a list of strings as Rust's Debug does.
func debugList(items []string) string {
	quoted := make([]string, len(items))
	for i, item := range items {
		quoted[i] = strconv.Quote(item)
	}
	return "[" + strings.Join(quoted, ", ") + "]"
}

// valuesCase answers each absent computed default from the scenario's
// key=value file, keyed by the incoming stage slot and the default's one
// dependency, as the Rust resolver exercise does; every call is logged
// in that exercise's form, then the records.
func (r *run) valuesCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	text, err := os.ReadFile(r.Values)
	if err != nil {
		return err
	}
	values := map[string]string{}
	for _, line := range strings.Split(string(text), "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		key, value, ok := strings.Cut(line, "=")
		if !ok {
			return fmt.Errorf("malformed line %q", line)
		}
		values[key] = value
	}
	var lines []string
	resolve := func(request kdlith.ValueRequest) (any, error) {
		stage := "-"
		for _, entry := range request.Context {
			if text, ok := entry.Value.(string); ok && entry.Key == "stage" {
				stage = text
			}
		}
		var providers []string
		for _, provider := range request.Providers {
			ttl := "-"
			if provider.TTL != nil {
				ttl = strconv.FormatUint(*provider.TTL, 10)
			}
			providers = append(providers, fmt.Sprintf("%s ttl=%s argc=%d argv=%s",
				provider.ID, ttl, len(provider.Command), debugList(provider.Command)))
		}
		lines = append(lines, fmt.Sprintf(
			"call source=%s site=%d:%d node=%s field=%s type=%s secret=%v stage=%s dependencies=%s providers=%s",
			request.Document, request.Site.Start.Line, request.Site.Start.Column, request.Node, request.Field,
			request.Type, request.Sensitivity == kdlith.SensitivitySecret, stage,
			debugList(request.Dependencies), debugList(providers)))
		if len(request.Dependencies) != 1 {
			return nil, fmt.Errorf("expected exactly one dependency")
		}
		key := stage + "/" + request.Dependencies[0]
		value, ok := values[key]
		if !ok {
			return nil, fmt.Errorf("no fixture value for %s", key)
		}
		return value, nil
	}
	schema, err := p.open()
	if err != nil {
		return err
	}
	defer schema.Close()
	r.host = &kdlith.Host{Value: resolve}
	r.options.HostValues = true
	r.form = "disk"
	out, err := p.typed(schema, r)
	if err != nil {
		return fmt.Errorf("read: %w", err)
	}
	for _, diagnostic := range out.diagnostics {
		lines = append(lines, fmt.Sprintf("message %s %s", diagnostic.Code, diagnostic.Text()))
	}
	lines = append(lines, out.lines...)
	if _, err := os.Stat("provider-executed"); err == nil {
		lines = append(lines, "provider command executed")
	}
	return r.golden("calls and records", lines)
}

var said = regexp.MustCompile(`(?m)^kdlith: .*\n`)

// judgeRendered requires the diagnostics to render as the CLI printed
// them, when the scenario names its golden.
func (r *run) judgeRendered(form string, diagnostics []*kdlith.Diagnostic) error {
	if r.Expect.Rendered == "" {
		return nil
	}
	printed, err := os.ReadFile(filepath.Join(r.suite, r.Expect.Rendered))
	if err != nil {
		return err
	}
	// What the command says of itself, a line that begins `kdlith:`, is no
	// diagnostic.
	want := said.ReplaceAllString(string(printed), "")
	var got strings.Builder
	for _, diagnostic := range diagnostics {
		got.WriteString(diagnostic.Render() + "\n")
	}
	if got.String() == want {
		return nil
	}
	return fmt.Errorf("%s: the diagnostics do not render as %s\n%s", form, r.Expect.Rendered, diff(want, got.String()))
}
