//go:build darwin || linux

package kdlith

import "github.com/ebitengine/purego"

// dlopen loads the shared library at path, resolving its symbols now
// and keeping them to itself.
func dlopen(path string) (uintptr, error) {
	return purego.Dlopen(path, purego.RTLD_NOW|purego.RTLD_LOCAL)
}

// dlsym is the address of the library's symbol name.
func dlsym(handle uintptr, name string) (uintptr, error) {
	return purego.Dlsym(handle, name)
}
