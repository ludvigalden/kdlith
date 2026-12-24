package kdlith

import (
	"encoding/json"
	"fmt"
	"strings"
)

// Severity is a diagnostic's severity.
type Severity string

// The severities.
const (
	SeverityError   Severity = "error"
	SeverityWarning Severity = "warning"
	SeverityNote    Severity = "note"
)

// ByteSpan is a byte span of a document.
type ByteSpan struct {
	Start uint32 `json:"start"`
	End   uint32 `json:"end"`
}

// Label is a secondary place a diagnostic points at.
type Label struct {
	SourcePath *string  `json:"source_path"`
	Span       ByteSpan `json:"span"`
	Line       *uint32  `json:"line,omitempty"`
	Column     *uint32  `json:"col,omitempty"`
	Message    string   `json:"message"`
}

// Diagnostic is one diagnostic record, as kdlith reports it: its
// registered code and severity, where (the document's path, the byte
// span, the 1-based line and column), and why.
type Diagnostic struct {
	Code       string                     `json:"code"`
	Severity   Severity                   `json:"severity"`
	SourcePath *string                    `json:"source_path"`
	Span       *ByteSpan                  `json:"span"`
	Line       *uint32                    `json:"line"`
	Column     *uint32                    `json:"col"`
	Origin     *string                    `json:"origin"`
	Labels     []Label                    `json:"labels"`
	Related    []string                   `json:"related"`
	Correction string                     `json:"correction"`
	Message    *string                    `json:"message"`
	Facts      map[string]json.RawMessage `json:"facts,omitempty"`
}

// Text is the diagnostic's message, else its code.
func (d *Diagnostic) Text() string {
	if d.Message != nil {
		return *d.Message
	}
	return d.Code
}

func (d *Diagnostic) Error() string { return d.Code + ": " + d.Text() }

// Render is the diagnostic as the command line prints it, without a line
// break at its end: the severity, code and message, its place, a note for
// each label, and the correction as help.
func (d *Diagnostic) Render() string {
	var b strings.Builder
	severity := d.Severity
	if severity != SeverityWarning && severity != SeverityNote {
		severity = SeverityError
	}
	fmt.Fprintf(&b, "%s[%s]", severity, d.Code)
	if d.Message != nil {
		b.WriteString(": " + *d.Message)
	}
	place := func(path string, line, column *uint32) string {
		if line == nil || column == nil {
			return path
		}
		return fmt.Sprintf("%s:%d:%d", path, *line, *column)
	}
	if d.SourcePath != nil {
		b.WriteString("\n  --> " + place(*d.SourcePath, d.Line, d.Column))
	}
	for _, label := range d.Labels {
		b.WriteString("\n  note: " + label.Message)
		if label.SourcePath != nil {
			b.WriteString(" (" + place(*label.SourcePath, label.Line, label.Column) + ")")
		}
	}
	if d.Correction != "" {
		b.WriteString("\n  help: " + d.Correction)
	}
	return b.String()
}

// parseDiagnostic reads a diagnostic item's payload: its JSON text.
func parseDiagnostic(payload []byte) (*Diagnostic, error) {
	c := Cursor{b: payload}
	text := c.bytes()
	if c.err != nil {
		return nil, c.err
	}
	var d Diagnostic
	if err := json.Unmarshal(text, &d); err != nil {
		return nil, err
	}
	return &d, nil
}

// diagnosticsOf reads the diagnostic items of a batch the core handed
// out with a failure.
func diagnosticsOf(b []byte) []Diagnostic {
	var out []Diagnostic
	for len(b) > 0 {
		batch, rest, err := SplitBatch(b)
		if err != nil {
			return out
		}
		_ = batch.Items(func(kind uint64, payload []byte) error {
			if kind == ItemDiagnostic {
				if d, err := parseDiagnostic(payload); err == nil {
					out = append(out, *d)
				}
			}
			return nil
		})
		b = rest
	}
	return out
}
