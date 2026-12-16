// Command kdlith-go runs the Go lane: the scenarios under <suite>/go,
// each read through the Go packages kdlith generated (committed under
// gen/, kept current by the fixture suite's `gen schema --lang go
// --check` scenarios) and the Go runtime package, against the libkdlith
// the lane names.
//
//	kdlith-go --go-suite DIR --go-kdlith KDLITH [--go-fake-abi LIB] [--format json|pretty] [FILTER]
//
// Each scenario runs in a process of its own, this program run again
// with --go-scenario, so the core is loaded once per scenario under the
// environment the scenario asks for. The results are a libtest event
// stream, one test a scenario, named by its directory under the suite.
package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

func main() {
	args := os.Args[1:]
	if len(args) > 0 && args[0] == "--go-scenario" {
		os.Exit(child(args[1:]))
	}
	os.Exit(driver(args))
}

// lane is what the driver was asked to run.
type lane struct {
	suite   string
	kdlith  string
	fakeABI string
	json    bool
	filter  string
	exact   bool
}

func parse(args []string) (lane, error) {
	var l lane
	for i := 0; i < len(args); i++ {
		value := func() (string, error) {
			if i+1 >= len(args) {
				return "", fmt.Errorf("%s needs a value", args[i])
			}
			i++
			return args[i], nil
		}
		var err error
		switch args[i] {
		case "--go-suite":
			l.suite, err = value()
		case "--go-kdlith":
			l.kdlith, err = value()
		case "--go-fake-abi":
			l.fakeABI, err = value()
		case "--format":
			var format string
			format, err = value()
			l.json = format == "json"
		case "-Z":
			_, err = value()
		case "--exact":
			l.exact = true
		default:
			if strings.HasPrefix(args[i], "-") {
				return l, fmt.Errorf("unknown flag %s", args[i])
			}
			l.filter = args[i]
		}
		if err != nil {
			return l, err
		}
	}
	if l.suite == "" || l.kdlith == "" {
		return l, fmt.Errorf("usage: kdlith-go --go-suite DIR --go-kdlith KDLITH [--go-fake-abi LIB] [--format json] [FILTER]")
	}
	return l, nil
}

func driver(args []string) int {
	l, err := parse(args)
	if err != nil {
		fmt.Fprintln(os.Stderr, "kdlith-go:", err)
		return 2
	}
	suite, err := filepath.Abs(l.suite)
	if err != nil {
		fmt.Fprintln(os.Stderr, "kdlith-go:", err)
		return 2
	}
	manifests, err := filepath.Glob(filepath.Join(suite, "go", "*", "go.json"))
	if err != nil || len(manifests) == 0 {
		fmt.Fprintf(os.Stderr, "kdlith-go: no scenarios under %s\n", filepath.Join(suite, "go"))
		return 2
	}
	sort.Strings(manifests)
	var names []string
	filtered := 0
	for _, manifest := range manifests {
		name := "go/" + filepath.Base(filepath.Dir(manifest))
		if l.filter != "" && ((l.exact && name != l.filter) || (!l.exact && !strings.Contains(name, l.filter))) {
			filtered++
			continue
		}
		names = append(names, name)
	}
	self, err := os.Executable()
	if err != nil {
		fmt.Fprintln(os.Stderr, "kdlith-go:", err)
		return 2
	}
	start := time.Now()
	out := os.Stdout
	if l.json {
		emit(out, "{ \"type\": \"suite\", \"event\": \"started\", \"test_count\": %d }\n", len(names))
	} else {
		emit(out, "\nrunning %d tests\n", len(names))
	}
	passed, failed := 0, 0
	for _, name := range names {
		if l.json {
			emit(out, "{ \"type\": \"test\", \"event\": \"started\", \"name\": %s }\n", quote(name))
		}
		cmd := exec.Command(self, "--go-scenario", suite, name, l.kdlith, l.fakeABI)
		var report bytes.Buffer
		cmd.Stdout, cmd.Stderr = &report, &report
		runErr := cmd.Run()
		if runErr == nil {
			passed++
			if l.json {
				emit(out, "{ \"type\": \"test\", \"name\": %s, \"event\": \"ok\" }\n", quote(name))
			} else {
				emit(out, "test %s ... ok\n", name)
			}
			continue
		}
		failed++
		message := strings.TrimRight(report.String(), "\n")
		if message == "" {
			message = runErr.Error()
		}
		if l.json {
			emit(out, "{ \"type\": \"test\", \"name\": %s, \"event\": \"failed\", \"stdout\": %s }\n",
				quote(name), quote("Error: \""+message+"\"\n"))
		} else {
			emit(out, "test %s ... FAILED\n%s\n", name, message)
		}
	}
	event := "ok"
	if failed > 0 {
		event = "failed"
	}
	if l.json {
		emit(out, "{ \"type\": \"suite\", \"event\": \"%s\", \"passed\": %d, \"failed\": %d, \"ignored\": 0, \"measured\": 0, \"filtered_out\": %d, \"exec_time\": %f }\n",
			event, passed, failed, filtered, time.Since(start).Seconds())
	} else {
		emit(out, "\ntest result: %s. %d passed; %d failed; 0 ignored; 0 measured; %d filtered out; finished in %.2fs\n\n",
			event, passed, failed, filtered, time.Since(start).Seconds())
	}
	if failed > 0 {
		return 1
	}
	return 0
}

func quote(s string) string {
	b, _ := json.Marshal(s)
	return string(b)
}

// emit writes one line of the event stream; a write that fails has no
// one left to report it to.
func emit(out *os.File, format string, args ...any) {
	_, _ = fmt.Fprintf(out, format, args...)
}
