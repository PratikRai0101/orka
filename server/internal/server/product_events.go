package server

import (
	_ "embed"
	"strconv"
	"strings"
)

//go:embed product-events.txt
var productEventContract string

type eventDefinition struct {
	origins    string
	dimensions []string
}

var catalogue = func() map[string]eventDefinition {
	events := make(map[string]eventDefinition)
	for _, line := range strings.Split(productEventContract, "\n") {
		fields := strings.Fields(line)
		if len(fields) < 2 || fields[0] == "#" {
			continue
		}
		if _, exists := events[fields[1]]; exists {
			panic("duplicate product analytics event: " + fields[1])
		}
		events[fields[1]] = eventDefinition{fields[0], fields[2:]}
	}
	return events
}()

// The wire format is a catalogue name followed by positional enum values.
func productSignal(origin analyticsSource, wire string) (usageSignal, bool) {
	fields := strings.Split(wire, ":")
	definition, ok := catalogue[fields[0]]
	if !ok || !includes(strings.Split(definition.origins, ","), string(origin)) || len(fields)-1 != len(definition.dimensions) {
		return usageSignal{}, false
	}
	signal := usageSignal{event: fields[0]}
	for i, dimension := range definition.dimensions {
		key, choices, _ := strings.Cut(dimension, "=")
		value := fields[i+1]
		if !includes(strings.Split(choices, ","), value) {
			return usageSignal{}, false
		}
		if signal.properties == nil {
			signal.properties = Object{}
		}
		switch key {
		case "enabled":
			signal.properties[key] = value == "true"
		case "from_minutes", "to_minutes":
			if value == "other" {
				signal.properties[key] = value
			} else {
				signal.properties[key], _ = strconv.Atoi(value)
			}
		default:
			signal.properties[key] = value
		}
	}
	return signal, true
}
