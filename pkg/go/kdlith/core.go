package kdlith

import (
	"bytes"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"sync"
	"unsafe"
)

// CoreEnv is the environment variable naming the library to load before
// any other place is looked in.
const CoreEnv = "KDLITH_CORE"

// Status is a kdlith.h status, or one of this package's own below zero.
type Status int32

// The statuses of kdlith.h, and this package's own.
const (
	StatusOK          Status = 0
	StatusABI         Status = 1
	StatusArgument    Status = 2
	StatusSchema      Status = 3
	StatusDigest      Status = 4
	StatusRead        Status = 5
	StatusHost        Status = 6
	StatusState       Status = 7
	StatusCallback    Status = 8
	StatusCancelled   Status = 9
	StatusInternal    Status = 10
	StatusUnsupported Status = 11
	// StatusLoad: the library could not be found or loaded, or lacks a
	// function of kdlith.h.
	StatusLoad Status = -1
	// StatusDecode: a batch or a layout the core gave could not be read.
	StatusDecode Status = -2
)

var statusNames = map[Status]string{
	StatusOK: "ok", StatusABI: "abi", StatusArgument: "argument", StatusSchema: "schema",
	StatusDigest: "digest", StatusRead: "read", StatusHost: "host", StatusState: "state",
	StatusCallback: "callback", StatusCancelled: "cancelled", StatusInternal: "internal",
	StatusUnsupported: "unsupported", StatusLoad: "load", StatusDecode: "decode",
}

func (s Status) String() string {
	if name, ok := statusNames[s]; ok {
		return name
	}
	return fmt.Sprintf("status %d", int32(s))
}

// Error is why a call into the core failed: its status, its message and,
// for a schema that did not compile, its diagnostics.
type Error struct {
	Status      Status
	Message     string
	Diagnostics []Diagnostic
}

func (e *Error) Error() string { return "kdlith: " + e.Message }

// StatusOf is the Status of err when it is (or wraps) an *Error, else
// StatusOK.
func StatusOf(err error) Status {
	var e *Error
	if errors.As(err, &e) {
		return e.Status
	}
	return StatusOK
}

// Core is libkdlith, loaded, its ABI version checked. A library once
// loaded stays loaded for the life of the process: a reading freed
// midway may still be running out on the core's own thread.
type Core struct {
	api  api
	path string
}

var (
	loadOnce sync.Once
	loaded   *Core
	loadErr  error
)

// Load is the core this process reads through, loaded once: the library
// KDLITH_CORE names, else the one `kdlith core path` prints for the
// kdlith on PATH. It fails with StatusLoad, saying how to get one, when
// there is neither, and with StatusABI when the library speaks another
// kdlith-abi version.
func Load() (*Core, error) {
	loadOnce.Do(func() { loaded, loadErr = load() })
	return loaded, loadErr
}

func load() (*Core, error) {
	if path := os.Getenv(CoreEnv); path != "" {
		return Open(path)
	}
	path, err := corePath()
	if err != nil {
		return nil, err
	}
	return Open(path)
}

// notFound is the message of a core that is nowhere to be found.
const notFound = "libkdlith was not found: set " + CoreEnv + " to the library's path, " +
	"or put kdlith on PATH, whose release archive carries the library beside it " +
	"(`kdlith core path` prints it); in a relmap repository, pin kdlith with " +
	"`configure kdl.kdlith { pin \"X.Y.Z\" }` and relmap installs both"

// corePath asks the kdlith on PATH where its library is.
func corePath() (string, error) {
	kdlith, err := exec.LookPath("kdlith")
	if err != nil {
		return "", &Error{Status: StatusLoad, Message: notFound}
	}
	var stdout, stderr bytes.Buffer
	cmd := exec.Command(kdlith, "core", "path")
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	if err := cmd.Run(); err != nil {
		reason := strings.TrimSpace(stderr.String())
		if reason == "" {
			reason = err.Error()
		}
		return "", &Error{Status: StatusLoad, Message: fmt.Sprintf(
			"%s core path failed (%s); set %s to the library's path", kdlith, reason, CoreEnv)}
	}
	path := strings.TrimSpace(stdout.String())
	if path == "" {
		return "", &Error{Status: StatusLoad, Message: notFound}
	}
	return path, nil
}

// Open loads the core in the library file at path and checks that it
// speaks kdlith-abi/1.
func Open(path string) (*Core, error) {
	if _, err := os.Stat(path); err != nil {
		return nil, &Error{Status: StatusLoad, Message: fmt.Sprintf("%s: %v (%s names the library)", path, err, CoreEnv)}
	}
	handle, err := dlopen(path)
	if err != nil {
		return nil, &Error{Status: StatusLoad, Message: path + ": " + err.Error()}
	}
	// The version is checked before anything else is looked up, so a
	// core of another ABI is refused as that, whatever it exports.
	abi, err := dlsym(handle, "kdlith_abi_version")
	if err != nil {
		return nil, &Error{Status: StatusLoad, Message: path + ": the library exports no kdlith_abi_version: " + err.Error()}
	}
	if version := uint32(call(abi)); version != ABIVersion {
		return nil, &Error{Status: StatusABI, Message: fmt.Sprintf(
			"%s speaks kdlith-abi/%d, this package kdlith-abi/%d", path, version, ABIVersion)}
	}
	a, err := resolve(handle)
	if err != nil {
		var e *Error
		if errors.As(err, &e) {
			e.Message = path + ": " + e.Message
		}
		return nil, err
	}
	return &Core{api: a, path: path}, nil
}

// Path is the file the core was loaded from.
func (c *Core) Path() string { return c.path }

// ABIVersion is the kdlith-abi version the library implements.
func (c *Core) ABIVersion() uint32 { return uint32(call(c.api.abiVersion)) }

// Version is the library's kdlith version.
func (c *Core) Version() string {
	ptr := pointer(call(c.api.version))
	if ptr == nil {
		return ""
	}
	n := 0
	for *(*byte)(unsafe.Add(ptr, n)) != 0 {
		n++
	}
	return string(unsafe.Slice((*byte)(ptr), n))
}

// pointer is an address the core returned, as a pointer: memory the
// core owns, never the Go collector's.
func pointer(address uintptr) unsafe.Pointer {
	return *(*unsafe.Pointer)(unsafe.Pointer(&address))
}
