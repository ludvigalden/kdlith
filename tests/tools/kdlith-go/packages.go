package main

import (
	"github.com/ludvigalden/kdlith/pkg/go/kdlith"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/bind"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/catalog"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/constructs"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/entries"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/expressions"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/handler"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/host"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/hoststale"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/jobs"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/notes"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/probe"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/probes"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/secrets"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/shelfasset"
	"github.com/ludvigalden/kdlith/tests/tools/kdlith-go/gen/vault"
)

// pkg is one generated package, as the scenarios drive it: its schema
// and a run of each case over its typed reader.
type pkg struct {
	digest uint64
	source func() kdlith.SchemaSource
	open   func() (*kdlith.Schema, error)
	// typed reads with the package's reader over schema, whatever
	// schema it was opened from.
	typed func(schema *kdlith.Schema, run *run) (*outcome, error)
	// collect reads the scenario whole and resolves each reference
	// its records hold.
	collect func(schema *kdlith.Schema, run *run) ([]string, error)
	// secrets reads the scenario and prints what each secret holds.
	secrets func(schema *kdlith.Schema, run *run) ([]string, error)
}

func entry[T any](
	digest uint64,
	source func() kdlith.SchemaSource,
	open func() (*kdlith.Schema, error),
	reader func(*kdlith.Schema) (*kdlith.TypedReader[T], error),
) pkg {
	return pkg{
		digest: digest,
		source: source,
		open:   open,
		typed: func(schema *kdlith.Schema, r *run) (*outcome, error) {
			typed, err := reader(schema)
			if err != nil {
				return nil, err
			}
			return readTyped(typed, r)
		},
		collect: func(schema *kdlith.Schema, r *run) ([]string, error) {
			typed, err := reader(schema)
			if err != nil {
				return nil, err
			}
			return collectTyped(typed, r)
		},
		secrets: func(schema *kdlith.Schema, r *run) ([]string, error) {
			typed, err := reader(schema)
			if err != nil {
				return nil, err
			}
			return secretsTyped(typed, r)
		},
	}
}

// packages are the generated packages under gen/, by name.
var packages = map[string]pkg{
	"bind":        entry(bind.SchemaDigest, bind.SchemaSource, bind.OpenSchema, bind.NewReader),
	"catalog":     entry(catalog.SchemaDigest, catalog.SchemaSource, catalog.OpenSchema, catalog.NewReader),
	"constructs":  entry(constructs.SchemaDigest, constructs.SchemaSource, constructs.OpenSchema, constructs.NewReader),
	"entries":     entry(entries.SchemaDigest, entries.SchemaSource, entries.OpenSchema, entries.NewReader),
	"expressions": entry(expressions.SchemaDigest, expressions.SchemaSource, expressions.OpenSchema, expressions.NewReader),
	"handler":     entry(handler.SchemaDigest, handler.SchemaSource, handler.OpenSchema, handler.NewReader),
	"host":        entry(host.SchemaDigest, host.SchemaSource, host.OpenSchema, host.NewReader),
	"hoststale":   entry(hoststale.SchemaDigest, hoststale.SchemaSource, hoststale.OpenSchema, hoststale.NewReader),
	"jobs":        entry(jobs.SchemaDigest, jobs.SchemaSource, jobs.OpenSchema, jobs.NewReader),
	"notes":       entry(notes.SchemaDigest, notes.SchemaSource, notes.OpenSchema, notes.NewReader),
	"probe":       entry(probe.SchemaDigest, probe.SchemaSource, probe.OpenSchema, probe.NewReader),
	"probes":      entry(probes.SchemaDigest, probes.SchemaSource, probes.OpenSchema, probes.NewReader),
	"secrets":     entry(secrets.SchemaDigest, secrets.SchemaSource, secrets.OpenSchema, secrets.NewReader),
	"shelfasset":  entry(shelfasset.SchemaDigest, shelfasset.SchemaSource, shelfasset.OpenSchema, shelfasset.NewReader),
	"vault":       entry(vault.SchemaDigest, vault.SchemaSource, vault.OpenSchema, vault.NewReader),
}
