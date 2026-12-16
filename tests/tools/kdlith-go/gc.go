package main

import (
	"fmt"
	"io/fs"
	"runtime"
	"sync"

	"github.com/ludvigalden/kdlith/pkg/go/kdlith"
)

// gcRounds is how often the gc case reads, each round from a new
// goroutine whose stack starts small and is driven gcFrame bytes deeper
// than the round before, so that over the rounds a call into the core
// meets every offset of the stack's growth boundaries.
const gcRounds = 384

// gcFrame is the stack one level of grow takes, roughly.
const gcFrame = 96

// gcCase reads as the typed case does, in every form and against the
// same golden, while the collector runs without pause and every call
// into the core is made at another depth of a fresh goroutine's stack:
// the stack grows by copying in the middle of the calls, and the
// collector shrinks it between them. Each host request (a file of the
// host-fs form, a context handler) is served after a collection and
// from deeper in the stack. A reading whose memory the core reached
// through a stack that moved under it reads wrong, fails or crashes.
func (r *run) gcCase() error {
	p, err := r.pkg()
	if err != nil {
		return err
	}
	r.handlers()
	if r.host != nil {
		for name, handler := range r.host.Handlers {
			r.host.Handlers[name] = func(request kdlith.HandlerRequest) ([]kdlith.Effect, error) {
				runtime.GC()
				var effects []kdlith.Effect
				var err error
				grow(len(request.Fields)*7+3, func() { effects, err = handler(request) })
				return effects, err
			}
		}
	}
	r.wrapFS = func(inner fs.FS) fs.FS { return collectingFS{inner} }
	forms := r.Forms
	if len(forms) == 0 {
		forms = []string{"disk", "host-os", "host-fs", "memory"}
	}
	stop := make(chan struct{})
	var collector sync.WaitGroup
	collector.Add(1)
	go func() {
		defer collector.Done()
		for {
			select {
			case <-stop:
				return
			default:
				runtime.GC()
			}
		}
	}()
	defer func() {
		close(stop)
		collector.Wait()
	}()
	for round := 0; round < gcRounds; round++ {
		form := forms[round%len(forms)]
		r.form = form
		var out *outcome
		done := make(chan error, 1)
		go func() {
			grow(round, func() {
				runtime.GC()
				schema, err := p.open()
				if err != nil {
					done <- fmt.Errorf("round %d: open: %w", round, err)
					return
				}
				defer schema.Close()
				if schema.Digest() != p.digest {
					done <- fmt.Errorf("round %d: the schema opened to %016x, the package was generated against %016x", round, schema.Digest(), p.digest)
					return
				}
				runtime.GC()
				grow(round%17, func() { out, err = p.typed(schema, r) })
				runtime.GC()
				if err != nil {
					err = fmt.Errorf("round %d: %s: read: %w", round, form, err)
				}
				done <- err
			})
		}()
		if err := <-done; err != nil {
			return err
		}
		if err := r.golden(fmt.Sprintf("round %d: %s", round, form), out.lines); err != nil {
			return err
		}
		if r.Expect.Failed != nil && out.failed != *r.Expect.Failed {
			return fmt.Errorf("round %d: the reading failed=%v; the scenario expects %v", round, out.failed, *r.Expect.Failed)
		}
	}
	return nil
}

// grow runs fn depth levels deeper in the stack, each level about
// gcFrame bytes.
//
//go:noinline
func grow(depth int, fn func()) {
	var pad [gcFrame - 32]byte
	pad[depth%len(pad)] = byte(depth)
	if depth <= 0 {
		fn()
		return
	}
	grow(depth-1, fn)
	runtime.KeepAlive(pad)
}

// collectingFS serves its files after a collection, from deeper in the
// stack.
type collectingFS struct{ inner fs.FS }

func (c collectingFS) Open(name string) (fs.File, error) {
	runtime.GC()
	var file fs.File
	var err error
	grow(len(name)*3, func() { file, err = c.inner.Open(name) })
	return file, err
}
