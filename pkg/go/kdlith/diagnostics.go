package kdlith

import (
	"encoding/json"
)

// Severity is a diagnostic's severity.
type Severity string

// The severities.
const (
	SeverityError   Severity = "error"
	SeverityWarning Severity = "warning"
	SeverityInfo    Severity = "info"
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
