//go:build !(darwin || linux)

package kdlith

import (
	"errors"
	"runtime"
)

// errPlatform is why no core loads here: the runtime loads libkdlith
// through the platform's dynamic loader, which only the platforms it
// builds for (Linux and macOS) give it without cgo.
var errPlatform = errors.New("the kdlith Go runtime loads no core on " + runtime.GOOS)

func dlopen(string) (uintptr, error) { return 0, errPlatform }

func dlsym(uintptr, string) (uintptr, error) { return 0, errPlatform }
