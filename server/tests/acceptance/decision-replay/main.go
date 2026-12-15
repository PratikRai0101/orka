// Command decision-replay scores the real memory planner and JEV resolver on labeled JSONL.
// It emits aggregates only. Inputs are sent to the configured production JEV provider.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"sort"
	"strings"
	"time"

	"github.com/whysosaket/orka-api/internal/server"
)

type example struct {
	Base, Current, Incoming *string
	// Empty means the editor must choose. A missing label is an input error.
	Acceptable *[]*string
}

type counts struct {
	Cases, CorrectAutomatic, WrongAutomatic, Deferred, Failures int
	ProviderBatches, ProviderHunks, Deterministic               int
	WrongOnMustAsk, RequiredHuman                               int
	ProviderP50Millis, ProviderP95Millis                        int64
}

var errAsk = errors.New("decision needs clarification")

type recorder struct {
	inner     server.MemoryResolver
	durations []int64
	hunks     int
}

func (r *recorder) Resolve(ctx context.Context, state server.Object) ([]server.Object, error) {
	start := time.Now()
	answers, err := r.inner.Resolve(ctx, state)
	r.durations = append(r.durations, time.Since(start).Milliseconds())
	r.hunks += len(state["conflicts"].([]any))
	if err != nil {
		if strings.Contains(err.Error(), "jev_uncertain") {
			return nil, errAsk
		}
		return nil, err
	}
	return answers, nil
}

func score(in io.Reader, resolver server.MemoryResolver, ownerPolicy bool) (counts, error) {
	consolidate := server.ConsolidateMemory
	if ownerPolicy {
		consolidate = server.ConsolidateLearnedMemory
	}
	var result counts
	r := &recorder{inner: resolver}
	dec := json.NewDecoder(in)
	for {
		var e example
		if err := dec.Decode(&e); err != nil {
			if errors.Is(err, io.EOF) {
				break
			}
			return counts{}, errors.New("invalid replay input")
		}
		if e.Base == nil || e.Current == nil || e.Incoming == nil || e.Acceptable == nil {
			return counts{}, errors.New("every example needs base, current and incoming strings and an acceptable-output array")
		}
		for _, ref := range *e.Acceptable {
			if ref == nil {
				return counts{}, errors.New("acceptable outputs must be strings")
			}
		}
		result.Cases++
		if len(*e.Acceptable) == 0 {
			result.RequiredHuman++
		}
		batches := len(r.durations)
		out, _, err := consolidate(context.Background(), *e.Base, *e.Current, *e.Incoming, server.Object{}, r)
		var ownerDecision *server.MemoryOwnerDecision
		switch {
		case errors.As(err, &ownerDecision), errors.Is(err, errAsk):
			result.Deferred++
		case err != nil:
			result.Failures++
		default:
			if len(r.durations) == batches {
				result.Deterministic++
			}
			matches := false
			for _, allowed := range *e.Acceptable {
				matches = matches || out == *allowed
			}
			if matches {
				result.CorrectAutomatic++
			} else {
				result.WrongAutomatic++
				if len(*e.Acceptable) == 0 {
					result.WrongOnMustAsk++
				}
			}
		}
	}
	result.ProviderHunks, result.ProviderBatches = r.hunks, len(r.durations)
	if n := len(r.durations); n > 0 {
		sort.Slice(r.durations, func(i, j int) bool { return r.durations[i] < r.durations[j] })
		result.ProviderP50Millis = r.durations[(n-1)/2]
		result.ProviderP95Millis = r.durations[(95*n+99)/100-1]
	}
	return result, nil
}

func main() {
	var policy string
	flag.StringVar(&policy, "policy", "", "live JEV policy: owner, current (previous), or shadow")
	flag.Parse()
	key := strings.TrimSpace(os.Getenv("JEV_API_KEY"))
	if key == "" {
		key = strings.TrimSpace(os.Getenv("TYPESAFE_API_KEY"))
	}
	if key == "" || (policy != "owner" && policy != "current" && policy != "shadow") || flag.NArg() != 0 {
		fmt.Fprintln(os.Stderr, "Supply a JEV credential and select -policy owner, current, or shadow.")
		os.Exit(2)
	}
	j := &server.JevResolver{Enabled: true, APIKey: key}
	var resolver server.MemoryResolver = j
	switch policy {
	case "owner":
		resolver = j.OwnerDecisions()
	case "shadow":
		resolver = j.Shadow()
	}
	result, err := score(os.Stdin, resolver, policy == "owner")
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if err := json.NewEncoder(os.Stdout).Encode(result); err != nil {
		os.Exit(1)
	}
	if result.Failures > 0 {
		os.Exit(1)
	}
}
